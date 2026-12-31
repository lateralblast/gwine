//! Eco-mode groups and schedules. Port of `EcoModeV1`, `Schedule`, `EcoModeV2` and
//! `PeakShavingMode` from goodwe/sensor.py, plus the day and month decoders.
//!
//! The 8-byte form (`version1`) is an eco-mode group with a power and on/off switch. The 12-byte
//! form is a schedule with a type (eco mode, peak shaving, dry contact, ...), months, and a state of
//! charge.

use std::fmt;

use crate::modes::ScheduleType;

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Days named by a day bitmap (bit 0 is Sunday). `-1` means every day (Python `decode_day_of_week`).
pub fn decode_day_of_week(data: i64) -> String {
    if data == -1 {
        return "Mon-Sun".to_string();
    }
    let bits = (data as u8) as u32;
    DAY_NAMES
        .iter()
        .enumerate()
        .filter(|(i, _)| bits & (1 << i) != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(",")
}

/// Months named by a month bitmap (bit 0 is January). `None` when empty or all twelve
/// (`0x0fff`), as Python `decode_months`.
pub fn decode_months(data: i64) -> Option<String> {
    if data <= 0 || data == 0x0fff {
        return None;
    }
    let bits = data as u32;
    let names = MONTH_NAMES
        .iter()
        .enumerate()
        .filter(|(i, _)| bits & (1 << i) != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>();
    Some(names.join(","))
}

/// One eco-mode group or schedule, as read from the inverter.
#[derive(Debug, Clone, PartialEq)]
pub struct EcoGroup {
    /// `true` for the 8-byte eco-mode group, `false` for the 12-byte schedule.
    pub version1: bool,
    pub start_h: i64,
    pub start_m: i64,
    pub end_h: i64,
    pub end_m: i64,
    /// Register power: negative charges the battery, positive discharges it.
    pub power: i64,
    /// On/off value. For schedules it also encodes the type (see [`ScheduleType::detect`]).
    pub on_off: i64,
    pub day_bits: i64,
    /// State of charge limit. Always 100 for the 8-byte form.
    pub soc: i64,
    /// Month bitmap. Always 0 for the 8-byte form.
    pub month_bits: i64,
    /// Schedule type. Always `EcoMode` for the 8-byte form.
    pub schedule_type: ScheduleType,
}

impl EcoGroup {
    /// Parse the raw bytes of a group (Python `read_value`). Values outside the ranges the
    /// inverter allows are an error.
    pub fn parse(version1: bool, bytes: &[u8]) -> std::result::Result<Self, String> {
        if version1 {
            parse_v1(bytes)
        } else {
            parse_schedule(bytes)
        }
    }

    /// The raw bytes of this group, ready to write (Python `encode_value` input).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![
            self.start_h as i8 as u8,
            self.start_m as i8 as u8,
            self.end_h as i8 as u8,
            self.end_m as i8 as u8,
        ];
        if self.version1 {
            out.extend_from_slice(&(self.power as i16).to_be_bytes());
            out.push(self.on_off as i8 as u8);
            out.push(self.day_bits as i8 as u8);
        } else {
            out.push(self.on_off as i8 as u8);
            out.push(self.day_bits as i8 as u8);
            out.extend_from_slice(&(self.power as i16).to_be_bytes());
            out.extend_from_slice(&(self.soc as i16).to_be_bytes());
            out.extend_from_slice(&(self.month_bits as i16).to_be_bytes());
        }
        out
    }

    /// A group with no values read, as Python's unread eco-mode sensor. Only the form and schedule
    /// type matter for encoding it.
    pub fn blank(version1: bool) -> Self {
        Self {
            version1,
            start_h: 0,
            start_m: 0,
            end_h: 0,
            end_m: 0,
            power: 0,
            on_off: 0,
            day_bits: 0,
            soc: 100,
            month_bits: 0,
            schedule_type: ScheduleType::EcoMode,
        }
    }

    /// Set the schedule type (Python `set_schedule_type`). Asking for eco mode keeps an existing
    /// eco-mode type, and uses the 745 type on a 745 platform. The 8-byte form has no type.
    pub fn set_schedule_type(&mut self, schedule_type: ScheduleType, is745: bool) {
        if self.version1 {
            return;
        }
        if schedule_type == ScheduleType::EcoMode {
            if !matches!(self.schedule_type, ScheduleType::EcoMode | ScheduleType::EcoMode745) {
                self.schedule_type = if is745 { ScheduleType::EcoMode745 } else { ScheduleType::EcoMode };
            }
        } else {
            self.schedule_type = schedule_type;
        }
    }

    /// The power value in human units (Python `get_power`).
    pub fn get_power(&self) -> i64 {
        if self.version1 {
            self.power
        } else {
            self.schedule_type.decode_power(self.power)
        }
    }

    /// Unit of [`EcoGroup::get_power`]: `%`, or `W` for peak shaving.
    pub fn power_unit(&self) -> &'static str {
        if self.version1 {
            "%"
        } else {
            self.schedule_type.power_unit()
        }
    }

    /// Whether this is the emulated all-day charge group (Python `is_eco_charge_mode`).
    pub fn is_eco_charge_mode(&self) -> bool {
        self.is_all_day() && self.power < 0
    }

    /// Whether this is the emulated all-day discharge group (Python `is_eco_discharge_mode`).
    pub fn is_eco_discharge_mode(&self) -> bool {
        self.is_all_day() && self.power > 0
    }

    fn is_all_day(&self) -> bool {
        let on = if self.version1 {
            self.on_off != 0
        } else {
            self.on_off == -1 - self.schedule_type as i64
        };
        let months_ok = self.version1 || self.month_bits == 0 || self.month_bits == 0x0fff;
        self.start_h == 0
            && self.start_m == 0
            && self.end_h == 23
            && self.end_m == 59
            && on
            && self.day_bits == 127
            && months_ok
    }

    /// Bytes for an all-day charge group at `power` and SoC limit `soc` (Python `encode_charge`).
    /// The 8-byte form has no SoC field, so `soc` is ignored there.
    pub fn encode_charge(&self, power: i64, soc: i64) -> Vec<u8> {
        if self.version1 {
            let p = (-(power.abs())) as i16;
            return bytes_from_hex(&format!("0000173b{:04x}ff7f", p as u16));
        }
        let p = (-(self.schedule_type.encode_power(power).abs())) as i16;
        let zero_or_full = if self.schedule_type == ScheduleType::EcoMode745 { 0x0fff } else { 0 };
        bytes_from_hex(&format!(
            "0000173b{:02x}7f{:04x}{:04x}{:04x}",
            255 - (self.schedule_type as i64),
            p as u16,
            soc as u16,
            zero_or_full
        ))
    }

    /// Bytes for an all-day discharge group at `power` (Python `encode_discharge`).
    pub fn encode_discharge(&self, power: i64) -> Vec<u8> {
        if self.version1 {
            return bytes_from_hex(&format!("0000173b{:04x}ff7f", power.abs() as u16));
        }
        let zero_or_full = if self.schedule_type == ScheduleType::EcoMode745 { 0x0fff } else { 0 };
        bytes_from_hex(&format!(
            "0000173b{:02x}7f{:04x}0064{:04x}",
            255 - (self.schedule_type as i64),
            self.schedule_type.encode_power(power).abs() as u16,
            zero_or_full
        ))
    }

    /// Bytes for an empty, disabled group (Python `encode_off`).
    pub fn encode_off(&self) -> Vec<u8> {
        if self.version1 {
            return bytes_from_hex("3000300000640000");
        }
        bytes_from_hex(&format!(
            "30003000{:02x}00{:04x}00640000",
            (self.schedule_type as i64),
            self.schedule_type.encode_power(100) as u16
        ))
    }
}

impl fmt::Display for EcoGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let days = decode_day_of_week(self.day_bits);
        if self.version1 {
            write!(
                f,
                "{}:{}-{}:{} {} {}% {}",
                self.start_h,
                self.start_m,
                self.end_h,
                self.end_m,
                days,
                self.power,
                if self.on_off != 0 { "On" } else { "Off" }
            )
        } else {
            let months = decode_months(self.month_bits).map(|m| format!("{m} ")).unwrap_or_default();
            let state = if -10 < self.on_off && self.on_off < 0 {
                "On"
            } else if (0..10).contains(&self.on_off) {
                "Off"
            } else {
                "Unset"
            };
            write!(
                f,
                "{}:{}-{}:{} {} {}{}{} (SoC {}%) {}",
                self.start_h,
                self.start_m,
                self.end_h,
                self.end_m,
                days,
                months,
                self.get_power(),
                self.power_unit(),
                self.soc,
                state
            )
        }
    }
}

fn parse_v1(bytes: &[u8]) -> std::result::Result<EcoGroup, String> {
    if bytes.len() < 8 {
        return Err("eco-mode group needs 8 bytes".into());
    }
    let start_h = bytes[0] as i8 as i64;
    let start_m = bytes[1] as i8 as i64;
    let end_h = bytes[2] as i8 as i64;
    let end_m = bytes[3] as i8 as i64;
    let power = i16::from_be_bytes([bytes[4], bytes[5]]) as i64;
    let on_off = bytes[6] as i8 as i64;
    let day_bits = bytes[7] as i8 as i64;
    if !((0..=23).contains(&start_h) || start_h == 48) {
        return Err(format!("start_h value {start_h} out of range"));
    }
    if !(0..=59).contains(&start_m) {
        return Err(format!("start_m value {start_m} out of range"));
    }
    if !((0..=23).contains(&end_h) || end_h == 48) {
        return Err(format!("end_h value {end_h} out of range"));
    }
    if !(0..=59).contains(&end_m) {
        return Err(format!("end_m value {end_m} out of range"));
    }
    if !(-100..=100).contains(&power) {
        return Err(format!("power value {power} out of range"));
    }
    if on_off != 0 && on_off != -1 {
        return Err(format!("on_off value {on_off} out of range"));
    }
    Ok(EcoGroup {
        version1: true,
        start_h,
        start_m,
        end_h,
        end_m,
        power,
        on_off,
        day_bits,
        soc: 100,
        month_bits: 0,
        schedule_type: ScheduleType::EcoMode,
    })
}

fn parse_schedule(bytes: &[u8]) -> std::result::Result<EcoGroup, String> {
    if bytes.len() < 12 {
        return Err("schedule needs 12 bytes".into());
    }
    let start_h = bytes[0] as i8 as i64;
    let start_m = bytes[1] as i8 as i64;
    let end_h = bytes[2] as i8 as i64;
    let end_m = bytes[3] as i8 as i64;
    let on_off = bytes[4] as i8 as i64;
    let day_bits = bytes[5] as i8 as i64;
    let power = i16::from_be_bytes([bytes[6], bytes[7]]) as i64;
    let soc = i16::from_be_bytes([bytes[8], bytes[9]]) as i64;
    let month_bits = i16::from_be_bytes([bytes[10], bytes[11]]) as i64;
    if !((0..=23).contains(&start_h) || start_h == 48 || start_h == -1) {
        return Err(format!("start_h value {start_h} out of range"));
    }
    if !((0..=59).contains(&start_m) || start_m == -1) {
        return Err(format!("start_m value {start_m} out of range"));
    }
    if !((0..=23).contains(&end_h) || end_h == 48 || end_h == -1) {
        return Err(format!("end_h value {end_h} out of range"));
    }
    if !((0..=59).contains(&end_m) || end_m == -1) {
        return Err(format!("end_m value {end_m} out of range"));
    }
    let schedule_type = ScheduleType::detect(on_off).ok_or_else(|| format!("on_off value {on_off} out of range"))?;
    if !schedule_type.is_in_range(power) {
        return Err(format!("power value {power} out of range"));
    }
    if !(0..=100).contains(&soc) {
        return Err(format!("SoC value {soc} out of range"));
    }
    Ok(EcoGroup {
        version1: false,
        start_h,
        start_m,
        end_h,
        end_m,
        power,
        on_off,
        day_bits,
        soc,
        month_bits,
        schedule_type,
    })
}

/// Bytes from a string of hex digit pairs (the Python `bytes.fromhex` the encoders use).
fn bytes_from_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("encoder writes hex"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v1(start: (u8, u8), end: (u8, u8), power: i16, on_off: i8, days: u8) -> Vec<u8> {
        let mut b = vec![start.0, start.1, end.0, end.1];
        b.extend_from_slice(&power.to_be_bytes());
        b.push(on_off as u8);
        b.push(days);
        b
    }

    #[test]
    fn day_and_month_names_match_python() {
        assert_eq!(decode_day_of_week(-1), "Mon-Sun");
        assert_eq!(decode_day_of_week(0), "");
        assert_eq!(decode_day_of_week(127), "Sun,Mon,Tue,Wed,Thu,Fri,Sat");
        assert_eq!(decode_day_of_week(0b0100_0010), "Mon,Sat");
        assert_eq!(decode_months(0), None);
        assert_eq!(decode_months(0x0fff), None);
        assert_eq!(decode_months(0b101), Some("Jan,Mar".into()));
    }

    #[test]
    fn parses_an_eco_mode_group() {
        let g = EcoGroup::parse(true, &v1((7, 0), (18, 30), -50, -1, 0b0111_1110)).unwrap();
        assert_eq!((g.start_h, g.start_m, g.end_h, g.end_m), (7, 0, 18, 30));
        assert_eq!(g.power, -50);
        assert_eq!(g.get_power(), -50);
        assert_eq!(g.power_unit(), "%");
        assert_eq!(g.soc, 100);
        assert_eq!(g.to_string(), "7:0-18:30 Mon,Tue,Wed,Thu,Fri,Sat -50% On");
    }

    #[test]
    fn rejects_out_of_range_eco_fields() {
        assert!(EcoGroup::parse(true, &v1((24, 0), (18, 30), 0, 0, 0)).is_err());
        assert!(EcoGroup::parse(true, &v1((7, 60), (18, 30), 0, 0, 0)).is_err());
        assert!(EcoGroup::parse(true, &v1((7, 0), (18, 30), 101, 0, 0)).is_err());
        assert!(EcoGroup::parse(true, &v1((7, 0), (18, 30), 0, 5, 0)).is_err());
        // 48 is an accepted hour (the inverter's "not set" value).
        assert!(EcoGroup::parse(true, &v1((48, 0), (48, 0), 0, 0, 0)).is_ok());
    }

    #[test]
    fn charge_and_discharge_bytes_match_python() {
        let g = EcoGroup::parse(true, &v1((0, 0), (23, 59), 0, -1, 127)).unwrap();
        // encode_charge(-50): 0000173b, power -50 as 16 bits (0xFFCE), ff7f
        assert_eq!(g.encode_charge(50, 100), vec![0x00, 0x00, 0x17, 0x3b, 0xff, 0xce, 0xff, 0x7f]);
        assert_eq!(g.encode_discharge(30), vec![0x00, 0x00, 0x17, 0x3b, 0x00, 0x1e, 0xff, 0x7f]);
        assert_eq!(g.encode_off(), vec![0x30, 0x00, 0x30, 0x00, 0x00, 0x64, 0x00, 0x00]);
    }

    #[test]
    fn schedule_round_trips_and_detects_its_type() {
        // Peak shaving (on/off 3), Mon-Fri, 2000 W stored as 200, SoC 100 %, all months.
        let mut raw = vec![8, 0, 17, 0, 3, 0b0011_1110];
        raw.extend_from_slice(&200i16.to_be_bytes());
        raw.extend_from_slice(&100i16.to_be_bytes());
        raw.extend_from_slice(&0x0fffi16.to_be_bytes());
        let g = EcoGroup::parse(false, &raw).unwrap();
        assert_eq!(g.schedule_type, ScheduleType::PeakShaving);
        assert_eq!(g.get_power(), 2000);
        assert_eq!(g.power_unit(), "W");
        assert_eq!(g.to_bytes(), raw);
        // A positive on/off value is the "off" form, as in Python.
        assert_eq!(g.to_string(), "8:0-17:0 Mon,Tue,Wed,Thu,Fri 2000W (SoC 100%) Off");
        let mut on = raw.clone();
        on[4] = (-4i8) as u8;
        let g = EcoGroup::parse(false, &on).unwrap();
        assert_eq!(g.schedule_type, ScheduleType::PeakShaving);
        assert!(g.to_string().ends_with("(SoC 100%) On"));
    }

    #[test]
    fn schedule_rejects_bad_type_power_and_soc() {
        let mut raw = vec![0, 0, 0, 0, 42, 0];
        raw.extend_from_slice(&[0; 6]);
        assert!(EcoGroup::parse(false, &raw).is_err());
        let mut raw = vec![0, 0, 0, 0, 0, 0];
        raw.extend_from_slice(&500i16.to_be_bytes()); // eco mode power is limited to +-100
        raw.extend_from_slice(&50i16.to_be_bytes());
        raw.extend_from_slice(&0i16.to_be_bytes());
        assert!(EcoGroup::parse(false, &raw).is_err());
        let mut raw = vec![0, 0, 0, 0, 0, 0];
        raw.extend_from_slice(&50i16.to_be_bytes());
        raw.extend_from_slice(&101i16.to_be_bytes());
        raw.extend_from_slice(&0i16.to_be_bytes());
        assert!(EcoGroup::parse(false, &raw).is_err());
    }

    #[test]
    fn all_day_groups_are_detected() {
        let charge = EcoGroup::parse(true, &v1((0, 0), (23, 59), -20, -1, 127)).unwrap();
        assert!(charge.is_eco_charge_mode());
        assert!(!charge.is_eco_discharge_mode());
        let mut raw = vec![0, 0, 23, 59, -1i8 as u8, 127];
        raw.extend_from_slice(&20i16.to_be_bytes());
        raw.extend_from_slice(&100i16.to_be_bytes());
        raw.extend_from_slice(&0i16.to_be_bytes());
        let schedule = EcoGroup::parse(false, &raw).unwrap();
        assert!(schedule.is_eco_discharge_mode());
    }
}
