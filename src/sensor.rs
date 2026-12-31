//! Sensor definitions and value decoding. Port of goodwe/sensor.py and the `Sensor`
//! class in goodwe/inverter.py.
//!
//! A [`Sensor`] names a register (or several) in an inverter response, plus a [`Codec`]
//! that says how to turn the bytes into a [`Value`].

use std::fmt;

use crate::eco::EcoGroup;
use crate::exceptions::{InverterError, Result};
use crate::protocol::{be_signed, be_unsigned, ProtocolResponse};
use crate::tables::Labels;

/// Sensor group, as in the Python `SensorKind` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Photovoltaic input (DC side).
    Pv,
    /// Grid output (AC side).
    Ac,
    /// Back-up / EPS output.
    Ups,
    /// Battery.
    Bat,
    /// Grid or smart meter.
    Grid,
    /// Direct BMS data.
    Bms,
}

/// A calendar date and time reported by the inverter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// A decoded sensor value. `Null` is used where Python returns `None`
/// (undefined register, unknown label, invalid timestamp).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Timestamp(Timestamp),
    /// An eco-mode group or schedule (see [`EcoGroup`]).
    Eco(EcoGroup),
}

impl Value {
    /// The value as a float, for numeric variants.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            _ => None,
        }
    }

    /// The value as an integer, for integer variants.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Int(v) => write!(f, "{v}"),
            Value::Float(v) => write!(f, "{v:?}"),
            Value::Text(v) => write!(f, "{v}"),
            Value::Timestamp(v) => write!(f, "{v}"),
            Value::Eco(g) => write!(f, "{g}"),
        }
    }
}

/// Function that computes a value from several registers.
pub type Getter = fn(&mut ProtocolResponse) -> Value;

/// How a sensor's bytes are decoded.
#[derive(Debug, Clone, Copy)]
pub enum Codec {
    /// Unsigned 2 bytes / 10, `0xFFFF` means 0.
    Voltage,
    /// Unsigned 2 bytes / 10, `0xFFFF` means 0.
    Current,
    /// Signed 2 bytes / 10.
    CurrentS,
    /// Signed 2 bytes / 10 (milliamps).
    CurrentSmA,
    /// Signed 2 bytes / 100.
    Frequency,
    /// Unsigned 2 bytes, `0xFFFF` is null.
    Power,
    /// Signed 2 bytes.
    PowerS,
    /// Unsigned 4 bytes, `0xFFFFFFFF` is null.
    Power4,
    /// Signed 4 bytes.
    Power4S,
    /// Unsigned 2 bytes / 10, `0xFFFF` is null.
    Energy,
    /// Unsigned 4 bytes / 10, `0xFFFFFFFF` is null.
    Energy4,
    /// Unsigned 4 bytes / 1000, `0xFFFFFFFF` is null.
    Energy4W,
    /// Unsigned 8 bytes / 100.
    Energy8,
    /// Signed 2 bytes divided by the scale (for example 1000 for a power factor).
    Decimal(u32),
    /// Signed 2 bytes (volt-amperes).
    Apparent,
    /// Signed 4 bytes (volt-amperes).
    Apparent4,
    /// Signed 2 bytes (var).
    Reactive,
    /// Signed 4 bytes (var).
    Reactive4,
    /// IEEE 754 float in 4 bytes, divided by the scale and rounded to 3 places.
    Float4(u32),
    /// Signed 2 bytes / 10; `-1` and `32767` are null.
    Temp,
    /// Unsigned 2 bytes / 1000 (battery cell voltage).
    CellVoltage,
    /// Signed 1 byte.
    Byte,
    /// High byte of a 16-bit register, signed.
    ByteH,
    /// Low byte of a 16-bit register, signed.
    ByteL,
    /// Unsigned 2 bytes, `0xFFFF` is 0.
    Integer,
    /// Signed 2 bytes.
    IntegerS,
    /// Unsigned 4 bytes, `0xFFFFFFFF` is 0.
    Long,
    /// Signed 4 bytes.
    LongS,
    /// 6 bytes: year-2000, month, day, hour, minute, second.
    Timestamp,
    /// Eco-mode group, 8 bytes (Python `EcoModeV1`).
    EcoV1,
    /// Schedule, 12 bytes (Python `Schedule`, `EcoModeV2`, `PeakShavingMode`).
    Schedule,
    /// Label for a signed 1-byte value.
    Enum(Labels),
    /// Label for the high byte of a 16-bit register.
    EnumH(Labels),
    /// Label for the low byte of a 16-bit register.
    EnumL(Labels),
    /// Label for an unsigned 2-byte value.
    Enum2(Labels),
    /// Bit labels for a 4-byte register (signed read, `-1` treated as 0).
    EnumBitmap4(Labels),
    /// Bit labels for two 2-byte registers: high word at the sensor offset, low word at `offset_l`.
    EnumBitmap22 { offset_l: u16, labels: Labels },
    /// Value computed from other registers.
    Calc(Getter),
    /// Label for a value computed from other registers.
    EnumCalc(Getter, Labels),
}

/// Definition of one inverter sensor.
#[derive(Debug, Clone)]
pub struct Sensor {
    pub id: &'static str,
    pub offset: u16,
    pub name: &'static str,
    pub unit: &'static str,
    pub kind: Option<Kind>,
    pub codec: Codec,
    /// Bytes the sensor reads (Python `size_`). 0 for calculated sensors, which are read by getter.
    pub size: u8,
}

impl Sensor {
    /// Encode a value into the raw bytes stored for this sensor (Python `encode_value`).
    ///
    /// `register` is the current 2-byte register, needed by the high and low byte codecs, which
    /// change one byte and keep the other. Codecs with no encoder (enums, cell voltage, power and
    /// so on) return `Unsupported`, as the Python `NotImplementedError` does.
    pub fn encode(&self, value: &Value, register: Option<&[u8]>) -> Result<Vec<u8>> {
        let number = || {
            value
                .as_f64()
                .ok_or_else(|| InverterError::InvalidValue(format!("\"{value}\" is not a number for {}", self.id)))
        };
        match self.codec {
            Codec::Voltage | Codec::Current => scaled(self.id, number()?, 10.0, false, 2),
            Codec::CurrentS | Codec::CurrentSmA => scaled(self.id, number()?, 10.0, true, 2),
            Codec::Integer => scaled(self.id, number()?, 1.0, false, 2),
            Codec::IntegerS => scaled(self.id, number()?, 1.0, true, 2),
            Codec::Long => scaled(self.id, number()?, 1.0, false, 4),
            Codec::LongS => scaled(self.id, number()?, 1.0, true, 4),
            Codec::Decimal(scale) => scaled(self.id, number()?, scale as f64, true, 2),
            Codec::Timestamp => encode_timestamp(self.id, value),
            Codec::EcoV1 | Codec::Schedule => encode_eco(self.id, self.codec, value),
            Codec::ByteH | Codec::ByteL => {
                let word = register.filter(|r| r.len() >= 2).ok_or_else(|| {
                    InverterError::RequestFailed(format!("no register to update for {}", self.id))
                })?;
                let mut word = word[..2].to_vec();
                let byte = scaled(self.id, number()?, 1.0, true, 1)?[0];
                let index = if matches!(self.codec, Codec::ByteH) { 0 } else { 1 };
                word[index] = byte;
                Ok(word)
            }
            _ => Err(InverterError::Unsupported(format!("sensor \"{}\" is not writable", self.id))),
        }
    }
}

/// Truncate `value * scale` toward zero (Python `int(...)`) and check it fits `bytes` bytes.
fn scaled(id: &str, value: f64, scale: f64, signed: bool, bytes: u32) -> Result<Vec<u8>> {
    let v = (value * scale).trunc();
    let bits = bytes * 8;
    let (min, max) = if signed {
        (-(2f64.powi(bits as i32 - 1)), 2f64.powi(bits as i32 - 1) - 1.0)
    } else {
        (0.0, 2f64.powi(bits as i32) - 1.0)
    };
    if !v.is_finite() || v < min || v > max {
        return Err(InverterError::InvalidValue(format!("{value} is out of range for {id}")));
    }
    let raw = v as i64;
    Ok(raw.to_be_bytes()[8 - bytes as usize..].to_vec())
}

/// Six bytes: year - 2000, month, day, hour, minute, second.
fn encode_timestamp(id: &str, value: &Value) -> Result<Vec<u8>> {
    let ts = match value {
        Value::Timestamp(ts) => ts.clone(),
        Value::Text(text) => parse_timestamp(text).ok_or_else(|| {
            InverterError::InvalidValue(format!("\"{text}\" is not a date and time for {id}"))
        })?,
        other => {
            return Err(InverterError::InvalidValue(format!("{other} is not a date and time for {id}")))
        }
    };
    if !(2000..=2255).contains(&ts.year) {
        return Err(InverterError::InvalidValue(format!("year {} is out of range for {id}", ts.year)));
    }
    Ok(vec![
        (ts.year - 2000) as u8,
        ts.month,
        ts.day,
        ts.hour,
        ts.minute,
        ts.second,
    ])
}

/// Parse `YYYY-MM-DD HH:MM[:SS]` or the same with `T` between date and time (Python `fromisoformat`).
pub(crate) fn parse_timestamp(text: &str) -> Option<Timestamp> {
    let (date, time) = text.split_once(|c| c == ' ' || c == 'T')?;
    let mut d = date.split('-').map(|p| p.parse::<u16>().ok());
    let (year, month, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':').map(|p| p.parse::<u8>().ok());
    let (hour, minute) = (t.next()??, t.next()??);
    let second = t.next().unwrap_or(Some(0))?;
    if d.next().is_some() || t.next().is_some() {
        return None;
    }
    let month = u8::try_from(month).ok()?;
    let day = u8::try_from(day).ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(Timestamp { year, month, day, hour, minute, second })
}

impl Sensor {
    /// Read this sensor's value from a response.
    pub fn read(&self, data: &mut ProtocolResponse) -> Value {
        match self.codec {
            Codec::Calc(getter) => getter(data),
            Codec::EnumCalc(getter, labels) => match getter(data) {
                Value::Int(key) => label(labels, key),
                _ => Value::Null,
            },
            Codec::EnumBitmap4(labels) => {
                data.seek(self.offset);
                let bits = read_i(data, 4) as i32;
                let bits = if bits == -1 { 0 } else { bits as u32 };
                Value::Text(decode_bitmap(bits, labels))
            }
            Codec::EnumBitmap22 { offset_l, labels } => {
                data.seek(self.offset);
                let high = read_u(data, 2);
                let high = if high == 0xFFFF { 0 } else { high };
                data.seek(offset_l);
                let low = read_u(data, 2);
                let low = if low == 0xFFFF { 0 } else { low };
                let bits = ((high << 16) | low) as u32;
                Value::Text(decode_bitmap(bits, labels))
            }
            _ => {
                data.seek(self.offset);
                self.decode(data)
            }
        }
    }

    /// Decode the value at the current cursor position.
    fn decode(&self, data: &mut ProtocolResponse) -> Value {
        match self.codec {
            Codec::Voltage | Codec::Current => {
                let v = read_u(data, 2);
                Value::Float(if v == 0xFFFF { 0.0 } else { v as f64 / 10.0 })
            }
            Codec::CurrentS | Codec::CurrentSmA => Value::Float(read_i(data, 2) as f64 / 10.0),
            Codec::Frequency => Value::Float(read_i(data, 2) as f64 / 100.0),
            Codec::Decimal(scale) => Value::Float(read_i(data, 2) as f64 / scale as f64),
            Codec::Power => null_if_undef(read_u(data, 2), 0xFFFF, |v| Value::Int(v as i64)),
            Codec::PowerS => Value::Int(read_i(data, 2)),
            Codec::Power4 => null_if_undef(read_u(data, 4), 0xFFFF_FFFF, |v| Value::Int(v as i64)),
            Codec::Power4S => Value::Int(read_i(data, 4)),
            Codec::Energy => null_if_undef(read_u(data, 2), 0xFFFF, |v| Value::Float(v as f64 / 10.0)),
            Codec::Energy4 => {
                null_if_undef(read_u(data, 4), 0xFFFF_FFFF, |v| Value::Float(v as f64 / 10.0))
            }
            Codec::Energy4W => {
                null_if_undef(read_u(data, 4), 0xFFFF_FFFF, |v| Value::Float(v as f64 / 1000.0))
            }
            Codec::Energy8 => {
                null_if_undef(read_u(data, 8), u64::MAX, |v| Value::Float(v as f64 / 100.0))
            }
            Codec::Apparent | Codec::Reactive => Value::Int(read_i(data, 2)),
            Codec::Apparent4 | Codec::Reactive4 => Value::Int(read_i(data, 4)),
            Codec::Float4(scale) => {
                let v = f32::from_bits(read_u(data, 4) as u32) as f64 / scale as f64;
                Value::Float((v * 1000.0).round_ties_even() / 1000.0)
            }
            Codec::Temp => {
                let v = read_i(data, 2);
                if v == -1 || v == 32767 {
                    Value::Null
                } else {
                    Value::Float(v as f64 / 10.0)
                }
            }
            Codec::CellVoltage => {
                let v = read_u(data, 2);
                Value::Float(if v == 0xFFFF { 0.0 } else { v as f64 / 1000.0 })
            }
            Codec::Byte | Codec::ByteH => Value::Int(read_i(data, 1)),
            Codec::Enum(labels) | Codec::EnumH(labels) => label(labels, read_i(data, 1)),
            Codec::ByteL => {
                read_i(data, 1);
                Value::Int(read_i(data, 1))
            }
            Codec::EnumL(labels) => {
                read_i(data, 1);
                label(labels, read_i(data, 1))
            }
            Codec::Integer => {
                let v = read_u(data, 2);
                Value::Int(if v == 0xFFFF { 0 } else { v as i64 })
            }
            Codec::IntegerS => Value::Int(read_i(data, 2)),
            Codec::Long => {
                let v = read_u(data, 4);
                Value::Int(if v == 0xFFFF_FFFF { 0 } else { v as i64 })
            }
            Codec::LongS => Value::Int(read_i(data, 4)),
            Codec::Timestamp => decode_timestamp(data),
            Codec::EcoV1 => decode_eco(data, true),
            Codec::Schedule => decode_eco(data, false),
            Codec::Enum2(labels) => {
                let v = read_u(data, 2);
                label(labels, if v == 0xFFFF { 0 } else { v as i64 })
            }
            // Handled in `read`.
            Codec::EnumBitmap4(_) | Codec::EnumBitmap22 { .. } | Codec::Calc(_) | Codec::EnumCalc(..) => {
                Value::Null
            }
        }
    }
}

/// Read `size` bytes at the cursor as an unsigned big-endian integer.
pub fn read_u(data: &mut ProtocolResponse, size: usize) -> u64 {
    be_unsigned(data.read(size))
}

/// Read `size` bytes at the cursor as a signed big-endian integer.
pub fn read_i(data: &mut ProtocolResponse, size: usize) -> i64 {
    be_signed(data.read(size))
}

/// Unsigned register at `address` (seeks first), with the undefined marker mapped to `undef`.
pub fn read_u_at(data: &mut ProtocolResponse, address: u16, size: usize, undef: u64) -> u64 {
    data.seek(address);
    let v = read_u(data, size);
    if v == undef {
        0
    } else {
        v
    }
}

/// Signed register at `address` (seeks first).
pub fn read_i_at(data: &mut ProtocolResponse, address: u16, size: usize) -> i64 {
    data.seek(address);
    read_i(data, size)
}

/// Grid direction from a signed power register: `2` below -90, `1` at or above 90, else `0`.
pub fn read_grid_mode(data: &mut ProtocolResponse, address: u16) -> i64 {
    let value = read_i_at(data, address, 2);
    if value < -90 {
        2
    } else if value >= 90 {
        1
    } else {
        0
    }
}

/// Look up `key` in a label table; `Null` when absent.
pub fn label(labels: Labels, key: i64) -> Value {
    labels
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, text)| Value::Text((*text).to_string()))
        .unwrap_or(Value::Null)
}

/// Render set bits as comma separated labels. Bits with no label are shown as `errN`,
/// and bits whose label is empty are skipped (as in `decode_bitmap`).
pub fn decode_bitmap(bits: u32, labels: Labels) -> String {
    let mut parts = Vec::new();
    for i in 0..32i64 {
        if bits & (1u32 << i) == 0 {
            continue;
        }
        match labels.iter().find(|(k, _)| *k == i) {
            Some((_, text)) if !text.is_empty() => parts.push((*text).to_string()),
            Some(_) => {}
            None => parts.push(format!("err{i}")),
        }
    }
    parts.join(", ")
}

fn null_if_undef(value: u64, undef: u64, convert: impl FnOnce(u64) -> Value) -> Value {
    if value == undef {
        Value::Null
    } else {
        convert(value)
    }
}

/// Read an eco-mode group. A group the inverter sends out of range reads as `Null`.
fn decode_eco(data: &mut ProtocolResponse, version1: bool) -> Value {
    let len = if version1 { 8 } else { 12 };
    let b = data.read(len).to_vec();
    if b.len() < len {
        return Value::Null;
    }
    EcoGroup::parse(version1, &b).map(Value::Eco).unwrap_or(Value::Null)
}

/// Bytes for an eco-mode group. The group must be the same form as the codec and pass the same
/// range checks as a read (Python `EcoModeV1.encode_value`, `Schedule.encode_value`).
fn encode_eco(id: &str, codec: Codec, value: &Value) -> Result<Vec<u8>> {
    let version1 = matches!(codec, Codec::EcoV1);
    let Value::Eco(group) = value else {
        return Err(InverterError::InvalidValue(format!("\"{value}\" is not an eco-mode group for {id}")));
    };
    if group.version1 != version1 {
        return Err(InverterError::InvalidValue(format!("wrong eco-mode form for {id}")));
    }
    let bytes = group.to_bytes();
    EcoGroup::parse(version1, &bytes)
        .map(|_| bytes)
        .map_err(|e| InverterError::InvalidValue(format!("{id}: {e}")))
}

fn decode_timestamp(data: &mut ProtocolResponse) -> Value {
    let b = data.read(6).to_vec();
    if b.len() < 6 {
        return Value::Null;
    }
    let ts = Timestamp {
        year: 2000 + b[0] as u16,
        month: b[1],
        day: b[2],
        hour: b[3],
        minute: b[4],
        second: b[5],
    };
    if is_valid_timestamp(&ts) {
        Value::Timestamp(ts)
    } else {
        Value::Null
    }
}

fn is_valid_timestamp(ts: &Timestamp) -> bool {
    let leap = (ts.year % 4 == 0 && ts.year % 100 != 0) || ts.year % 400 == 0;
    let days_in_month = match ts.month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days_in_month).contains(&ts.day) && ts.hour < 24 && ts.minute < 60 && ts.second < 60
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exceptions::InverterError;
    use crate::tables::PV_MODES;

    /// A sensor whose value lives at byte `offset` of an unframed response.
    fn sensor(codec: Codec, offset: u16) -> Sensor {
        Sensor {
            id: "test",
            offset,
            name: "Test",
            unit: "",
            kind: None,
            codec,
            size: 2,
        }
    }

    fn read(codec: Codec, raw: &[u8]) -> Value {
        let mut response = ProtocolResponse::unframed(raw.to_vec());
        sensor(codec, 0).read(&mut response)
    }

    fn float(v: &Value) -> f64 {
        v.as_f64().expect("numeric value")
    }

    #[test]
    fn voltage_and_current_scale_by_ten_and_treat_ffff_as_zero() {
        assert!((float(&read(Codec::Voltage, &[0x09, 0x2A])) - 234.6).abs() < 1e-9);
        assert_eq!(read(Codec::Voltage, &[0xFF, 0xFF]), Value::Float(0.0));
        assert!((float(&read(Codec::CurrentS, &[0xFF, 0xF6])) + 1.0).abs() < 1e-9);
    }

    #[test]
    fn cell_voltage_scales_by_one_thousand_exactly() {
        // 3354 mV is 3.354 V; dividing by 10 and then 100 gave 3.3539999999999996.
        assert_eq!(read(Codec::CellVoltage, &[0x0D, 0x1A]), Value::Float(3.354));
        assert_eq!(read(Codec::CellVoltage, &[0xFF, 0xFF]), Value::Float(0.0));
    }

    #[test]
    fn frequency_scales_by_one_hundred() {
        assert!((float(&read(Codec::Frequency, &[0x13, 0x88])) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn undefined_power_and_energy_registers_are_null() {
        assert_eq!(read(Codec::Power, &[0xFF, 0xFF]), Value::Null);
        assert_eq!(read(Codec::Power4, &[0xFF; 4]), Value::Null);
        assert_eq!(read(Codec::Energy, &[0xFF, 0xFF]), Value::Null);
        assert_eq!(read(Codec::Energy, &[0x00, 0x64]), Value::Float(10.0));
        assert_eq!(read(Codec::Energy4W, &[0x00, 0x00, 0x03, 0xE8]), Value::Float(1.0));
    }

    #[test]
    fn signed_power_reads_negative_values() {
        assert_eq!(read(Codec::PowerS, &[0xFF, 0x9C]), Value::Int(-100));
        assert_eq!(read(Codec::Power4S, &[0xFF, 0xFF, 0xFF, 0x9C]), Value::Int(-100));
    }

    #[test]
    fn temperature_null_markers() {
        assert_eq!(read(Codec::Temp, &[0xFF, 0xFF]), Value::Null);
        assert_eq!(read(Codec::Temp, &[0x7F, 0xFF]), Value::Null);
        assert_eq!(read(Codec::Temp, &[0x00, 0xC8]), Value::Float(20.0));
    }

    #[test]
    fn integer_undefined_markers_become_zero() {
        assert_eq!(read(Codec::Integer, &[0xFF, 0xFF]), Value::Int(0));
        assert_eq!(read(Codec::Long, &[0xFF; 4]), Value::Int(0));
        assert_eq!(read(Codec::Integer, &[0x00, 0x2A]), Value::Int(42));
    }

    #[test]
    fn timestamp_decodes_and_rejects_impossible_dates() {
        let ts = read(Codec::Timestamp, &[24, 12, 31, 23, 59, 58]);
        assert_eq!(ts.to_string(), "2024-12-31 23:59:58");
        assert_eq!(read(Codec::Timestamp, &[24, 13, 1, 0, 0, 0]), Value::Null);
        // 2023 is not a leap year
        assert_eq!(read(Codec::Timestamp, &[23, 2, 29, 0, 0, 0]), Value::Null);
        // 2024 is
        assert!(matches!(read(Codec::Timestamp, &[24, 2, 29, 0, 0, 0]), Value::Timestamp(_)));
    }

    #[test]
    fn enum_labels_look_up_the_byte() {
        assert_eq!(
            read(Codec::Enum2(PV_MODES), &[0x00, 0x02]),
            Value::Text("PV panels connected, producing power".into())
        );
        assert_eq!(read(Codec::Enum(PV_MODES), &[0x09]), Value::Null);
        // EnumL reads the second byte of the register.
        assert_eq!(read(Codec::EnumL(PV_MODES), &[0x00, 0x01]), Value::Text("PV panels connected, no power".into()));
        // EnumH reads the first byte of the register (0 here, which is a label).
        assert_eq!(read(Codec::EnumH(PV_MODES), &[0x00, 0x09]), Value::Text("PV panels not connected".into()));
    }

    #[test]
    fn byte_low_and_high_halves() {
        assert_eq!(read(Codec::ByteH, &[0xFE, 0x01]), Value::Int(-2));
        assert_eq!(read(Codec::ByteL, &[0xFE, 0x01]), Value::Int(1));
    }

    #[test]
    fn bitmap_labels_set_bits_and_marks_unknown_ones() {
        const LABELS: Labels = &[(0, "A"), (2, "C"), (3, "")];
        // bits 0, 1, 2 and 3 set: bit 1 has no label (shown as err1), bit 3 has an empty label (skipped)
        assert_eq!(decode_bitmap(0b1111, LABELS), "A, err1, C");
        assert_eq!(decode_bitmap(0, LABELS), "");
    }

    #[test]
    fn enum_bitmap4_treats_minus_one_as_no_bits() {
        const LABELS: Labels = &[(0, "A")];
        assert_eq!(read(Codec::EnumBitmap4(LABELS), &[0xFF; 4]), Value::Text(String::new()));
        assert_eq!(read(Codec::EnumBitmap4(LABELS), &[0, 0, 0, 1]), Value::Text("A".into()));
    }

    #[test]
    fn enum_bitmap22_combines_high_and_low_words() {
        const LABELS: Labels = &[(1, "one"), (16, "sixteen")];
        // high word (offset 0) = 0x0001 -> bit 16; low word (offset 2) = 0x0002 -> bit 1
        let mut response = ProtocolResponse::unframed(vec![0x00, 0x01, 0x00, 0x02]);
        let s = Sensor {
            id: "bits",
            offset: 0,
            name: "Bits",
            unit: "",
            kind: None,
            codec: Codec::EnumBitmap22 { offset_l: 2, labels: LABELS },
            size: 2,
        };
        assert_eq!(s.read(&mut response), Value::Text("one, sixteen".into()));
    }

    #[test]
    fn grid_mode_thresholds() {
        let grid = |raw: [u8; 2]| {
            let mut response = ProtocolResponse::unframed(raw.to_vec());
            read_grid_mode(&mut response, 0)
        };
        assert_eq!(grid([0xFF, 0x9C]), 2); // -100 W: importing
        assert_eq!(grid([0x00, 0x64]), 1); // 100 W: exporting
        assert_eq!(grid([0x00, 0x00]), 0); // idle
    }

    #[test]
    fn calculated_sensor_uses_its_getter() {
        fn answer(_: &mut ProtocolResponse) -> Value {
            Value::Int(42)
        }
        assert_eq!(read(Codec::Calc(answer), &[]), Value::Int(42));
    }

    #[test]
    fn be_helpers_handle_short_input() {
        assert_eq!(be_signed(&[0x80]), -128);
        assert_eq!(be_unsigned(&[0x01, 0x00]), 256);
    }

    #[test]
    fn encode_voltage_and_current_scale_by_ten_and_truncate() {
        let v = sensor(Codec::Voltage, 0);
        assert_eq!(v.encode(&Value::Float(230.5), None).unwrap(), vec![0x09, 0x01]);
        // int(float(value) * 10) truncates toward zero: 230.59 becomes 2305, not 2306.
        assert_eq!(v.encode(&Value::Float(230.59), None).unwrap(), vec![0x09, 0x01]);
        assert!(matches!(v.encode(&Value::Float(-1.0), None), Err(InverterError::InvalidValue(_))));
        assert!(matches!(v.encode(&Value::Float(7000.0), None), Err(InverterError::InvalidValue(_))));
        let c = sensor(Codec::CurrentS, 0);
        assert_eq!(c.encode(&Value::Float(-1.5), None).unwrap(), (-15i16).to_be_bytes().to_vec());
    }

    #[test]
    fn encode_integers_and_decimals_are_signed_or_unsigned() {
        assert_eq!(sensor(Codec::Integer, 0).encode(&Value::Int(65535), None).unwrap(), vec![0xFF, 0xFF]);
        assert!(sensor(Codec::Integer, 0).encode(&Value::Int(-1), None).is_err());
        assert_eq!(sensor(Codec::IntegerS, 0).encode(&Value::Int(-1), None).unwrap(), vec![0xFF, 0xFF]);
        assert_eq!(sensor(Codec::Long, 0).encode(&Value::Int(1), None).unwrap(), vec![0, 0, 0, 1]);
        assert_eq!(sensor(Codec::LongS, 0).encode(&Value::Int(-2), None).unwrap(), (-2i32).to_be_bytes().to_vec());
        // Decimal(100): 0.95 * 100 = 95.
        assert_eq!(sensor(Codec::Decimal(100), 0).encode(&Value::Float(0.95), None).unwrap(), vec![0, 95]);
    }

    #[test]
    fn encode_byte_halves_keeps_the_other_byte() {
        let high = sensor(Codec::ByteH, 0);
        assert_eq!(high.encode(&Value::Int(5), Some(&[0x11, 0x22])).unwrap(), vec![0x05, 0x22]);
        let low = sensor(Codec::ByteL, 0);
        assert_eq!(low.encode(&Value::Int(-1), Some(&[0x11, 0x22])).unwrap(), vec![0x11, 0xFF]);
        assert!(matches!(low.encode(&Value::Int(1), None), Err(InverterError::RequestFailed(_))));
        assert!(matches!(high.encode(&Value::Int(200), Some(&[0, 0])), Err(InverterError::InvalidValue(_))));
    }

    #[test]
    fn encode_timestamp_from_value_or_text() {
        let ts = sensor(Codec::Timestamp, 0);
        let expected = vec![26, 12, 31, 12, 0, 1];
        assert_eq!(ts.encode(&Value::Text("2026-12-31 12:00:01".into()), None).unwrap(), expected);
        assert_eq!(ts.encode(&Value::Text("2026-12-31T12:00:01".into()), None).unwrap(), expected);
        assert_eq!(ts.encode(&Value::Text("2026-12-31 12:00".into()), None).unwrap(), vec![26, 12, 31, 12, 0, 0]);
        assert!(ts.encode(&Value::Text("2026-13-31 12:00".into()), None).is_err());
        assert!(ts.encode(&Value::Text("tomorrow".into()), None).is_err());
        assert!(ts.encode(&Value::Int(3), None).is_err());
    }

    #[test]
    fn codecs_without_an_encoder_are_not_writable() {
        let err = sensor(Codec::Enum(PV_MODES), 0).encode(&Value::Int(1), None).unwrap_err();
        assert!(matches!(err, InverterError::Unsupported(_)));
        assert!(matches!(sensor(Codec::Temp, 0).encode(&Value::Float(1.0), None), Err(InverterError::Unsupported(_))));
    }

    #[test]
    fn parse_timestamp_accepts_seconds_optional_and_rejects_bad_fields() {
        assert_eq!(parse_timestamp("2026-12-31 23:59").unwrap().second, 0);
        assert!(parse_timestamp("2026-12-31 24:00").is_none());
        assert!(parse_timestamp("2026-12-31").is_none());
    }

    #[test]
    fn eco_groups_decode_and_encode_round_trip() {
        let raw = vec![7, 0, 18, 30, 0xFF, 0xCE, 0xFF, 0x7E];
        let v = read(Codec::EcoV1, &raw);
        let Value::Eco(group) = &v else { panic!("expected an eco group, got {v:?}") };
        assert_eq!(group.power, -50);
        assert!(matches!(read(Codec::EcoV1, &raw[..4]), Value::Null));
        // Out-of-range power reads as null, as Python raises and the value is missing.
        assert!(matches!(read(Codec::EcoV1, &[0, 0, 0, 0, 0, 200, 0, 0]), Value::Null));
        let sensor = sensor(Codec::EcoV1, 0);
        assert_eq!(sensor.encode(&v, None).unwrap(), raw);
    }

    #[test]
    fn eco_codecs_refuse_the_wrong_form_and_non_groups() {
        let v1 = Value::Eco(crate::eco::EcoGroup::parse(true, &[0, 0, 23, 59, 0, 0, 0xFF, 127]).unwrap());
        assert!(sensor(Codec::Schedule, 0).encode(&v1, None).is_err());
        assert!(sensor(Codec::EcoV1, 0).encode(&Value::Int(1), None).is_err());
    }
}
