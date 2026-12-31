//! ES/EM/BP family support (platform 105, single-phase hybrid inverters).
//! Port of the read-only parts of goodwe/es.py: device info, running data and base settings.
//!
//! These inverters speak the AA55 framing over UDP, and Modbus RTU for registers above 30000.
//! Writes: `write_setting`, the export limit, the battery DoD, the operation mode and the restart.
//! The EMS mode is not supported on these inverters (Python raises the same error).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::exceptions::{InverterError, Result};
use crate::es_sensors::{eco_settings_arm_fw_14_sensors, runtime_sensors, settings_arm_fw_19_sensors, settings_sensors};
use crate::inverter::{decode_text, map_response, DeviceInfo, RuntimeData};
use crate::protocol::{InverterProtocol, ProtocolCommand, ProtocolResponse, Transport};
use crate::eco::EcoGroup;
use crate::modes::{OperationMode, ScheduleType};
use crate::sensor::{read_i_at, read_u_at, Codec, Sensor, Timestamp, Value};
use crate::inverter::write_register;

const READ_DEVICE_INFO: [u8; 3] = [0x01, 0x02, 0x00];
const READ_DEVICE_INFO_TYPE: u16 = 0x0182;
const READ_RUNNING_DATA: [u8; 3] = [0x01, 0x06, 0x00];
const READ_RUNNING_DATA_TYPE: u16 = 0x0186;
const READ_SETTINGS_DATA: [u8; 3] = [0x01, 0x09, 0x00];
const READ_SETTINGS_DATA_TYPE: u16 = 0x0189;
/// Comm address used when none is given (Python `ES.__init__`).
const DEFAULT_COMM_ADDR: u8 = 0xF7;
/// Settings read one at a time from their own register, not from the base settings reply.
const DIRECT_SETTINGS: [&str; 6] = ["eco_mode_1", "eco_mode_2", "eco_mode_3", "eco_mode_4", "fast_charging", "fast_charging_soc"];

/// An ES/EM/BP inverter reached over UDP port 8899.
#[derive(Debug)]
pub struct Es {
    protocol: InverterProtocol,
    info: DeviceInfo,
    sensors: Vec<Sensor>,
    settings: Vec<Sensor>,
}

impl Es {
    /// Create an ES client. AA55 is only spoken over UDP, so the transport is always UDP. A
    /// `comm_addr` of 0 means the default `0xF7`, as in Python. It is used for Modbus reads.
    pub fn new(host: impl Into<String>, port: u16, comm_addr: u8, timeout: Duration, retries: u32) -> Self {
        let comm_addr = if comm_addr == 0 { DEFAULT_COMM_ADDR } else { comm_addr };
        Self {
            protocol: InverterProtocol::new(host, port, comm_addr, timeout, retries).with_transport(Transport::Udp),
            info: DeviceInfo::default(),
            sensors: runtime_sensors(),
            settings: settings_sensors(),
        }
    }

    /// Requests in a row that got no valid reply. Reset by the next successful request.
    pub fn consecutive_failures(&self) -> u32 {
        self.protocol.consecutive_failures()
    }

    /// Device information. Only populated after [`Es::read_device_info`].
    pub fn device_info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Runtime sensors (see [`Es::read_runtime_data`]).
    pub fn sensors(&self) -> &[Sensor] {
        &self.sensors
    }

    /// Base settings sensors (see [`Es::read_settings_data`]).
    pub fn settings(&self) -> &[Sensor] {
        &self.settings
    }

    /// Read the model, serial number and firmware versions.
    pub fn read_device_info(&mut self) -> Result<()> {
        let cmd = ProtocolCommand::aa55(&READ_DEVICE_INFO, Some(READ_DEVICE_INFO_TYPE), 0);
        let response = self.protocol.send(&cmd)?;
        let d = response.response_data().to_vec();

        let mut info = DeviceInfo {
            firmware: decode_text(slice(&d, 0, 5)),
            model_name: decode_text(slice(&d, 5, 15)),
            serial_number: decode_text(slice(&d, 31, 47)),
            arm_firmware: decode_text(slice(&d, 51, 63)),
            ..DeviceInfo::default()
        };
        parse_firmware_versions(&info.firmware.clone(), &mut info);
        // Settings depend on the firmware. Eco-mode schedules (ARM 14 and later) replace the
        // group settings of the same id, as the Python dict update does.
        self.settings = settings_sensors();
        if supports_eco_mode_v2(&info) {
            merge_settings(&mut self.settings, eco_settings_arm_fw_14_sensors());
        }
        if info.arm_version >= 19 {
            merge_settings(&mut self.settings, settings_arm_fw_19_sensors());
        }
        self.info = info;
        Ok(())
    }

    /// Read the running data (PV, battery, grid, load and energy values).
    pub fn read_runtime_data(&mut self) -> Result<RuntimeData> {
        let cmd = ProtocolCommand::aa55(&READ_RUNNING_DATA, Some(READ_RUNNING_DATA_TYPE), 0);
        let mut response: ProtocolResponse = self.protocol.send(&cmd)?;
        Ok(RuntimeData::new(map_response(&mut response, &self.sensors)))
    }

    /// Read one sensor by id from the running data, or a raw register with `modbusN`
    /// (Python `read_sensor`). Unknown ids are an error.
    pub fn read_sensor(&mut self, id: &str) -> Result<Value> {
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            let cmd = self.protocol.read_command(address, 1);
            let mut response = self.protocol.send(&cmd)?;
            let bytes = response.read(2).to_vec();
            return Ok(Value::Int(crate::protocol::be_signed(&bytes)));
        }
        let data = self.read_runtime_data()?;
        data.get(id)
            .cloned()
            .ok_or_else(|| InverterError::Unsupported(format!("unknown sensor \"{id}\"")))
    }

    /// Read one setting by id (Python `read_setting`). `time` is the current clock, in UTC
    /// (Python uses local time, which the standard library cannot provide). `modbusN` reads a raw
    /// register.
    pub fn read_setting(&mut self, id: &str) -> Result<Value> {
        if id == "time" {
            return Ok(Value::Timestamp(utc_now()));
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            let cmd = self.protocol.read_command(address, 1);
            let mut response = self.protocol.send(&cmd)?;
            let bytes = response.read(2).to_vec();
            return Ok(Value::Int(crate::protocol::be_signed(&bytes)));
        }
        if DIRECT_SETTINGS.contains(&id) {
            return self.read_setting_direct(id);
        }
        if self.settings.iter().any(|s| s.id == id) {
            let data = self.read_settings_data()?;
            return Ok(data.get(id).cloned().unwrap_or(Value::Null));
        }
        Err(InverterError::Unsupported(format!("unknown setting \"{id}\"")))
    }

    /// Read one setting from its own register (Python `_read_setting`). Registers below 30000 use
    /// an AA55 read, and the rest a Modbus read.
    fn read_setting_direct(&mut self, id: &str) -> Result<Value> {
        let setting = self
            .settings
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| InverterError::Unsupported(format!("unknown setting \"{id}\"")))?;
        let count = (u16::from(setting.size) + u16::from(setting.size) % 2) / 2;
        let cmd = if setting.offset > 30000 {
            self.protocol.read_command(setting.offset, count)
        } else {
            ProtocolCommand::aa55_read(setting.offset, count as u8)
        };
        let mut response = self.protocol.send(&cmd)?;
        Ok(setting.read(&mut response))
    }

    /// Write one setting by id (Python `write_setting`). `time` sets the inverter clock from a
    /// `Value::Timestamp`, and `modbusN` writes a raw register. Settings above register 30000 are
    /// written over Modbus, and the rest over AA55.
    pub fn write_setting(&mut self, id: &str, value: &Value) -> Result<()> {
        if id == "time" {
            return self.write_time(value);
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return write_register(&mut self.protocol, address, value);
        }
        let setting = self
            .settings
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| InverterError::Unsupported(format!("unknown setting \"{id}\"")))?;
        self.write_sensor(&setting, value)
    }

    /// Encode and write one setting (Python `_write_setting`). A one-byte setting first reads its
    /// register, so the other byte is kept.
    fn write_sensor(&mut self, setting: &Sensor, value: &Value) -> Result<()> {
        let modbus = setting.offset > 30000;
        let register = if setting.size == 1 {
            let cmd = if modbus {
                self.protocol.read_command(setting.offset, 1)
            } else {
                ProtocolCommand::aa55_read(setting.offset, 1)
            };
            let response = self.protocol.send(&cmd)?;
            let bytes = response.response_data().get(0..2).map(|b| b.to_vec()).ok_or_else(|| {
                InverterError::RequestFailed(format!("short register read for {}", setting.id))
            })?;
            Some(bytes)
        } else {
            None
        };
        let raw = setting.encode(value, register.as_deref())?;
        if raw.len() <= 2 {
            let word = crate::protocol::be_signed(&raw) as u16;
            let cmd = if modbus {
                self.protocol.write_command(setting.offset, word)
            } else {
                ProtocolCommand::aa55_write(setting.offset, word)
            };
            self.protocol.send(&cmd)?;
        } else {
            let cmd = if modbus {
                self.protocol.write_multi_command(setting.offset, &raw)
            } else {
                ProtocolCommand::aa55_write_multi(setting.offset, &raw)
            };
            self.protocol.send(&cmd)?;
        }
        Ok(())
    }

    /// Set the inverter clock (Python `write_setting("time", ...)`).
    fn write_time(&mut self, value: &Value) -> Result<()> {
        let clock = Sensor {
            id: "time",
            offset: 0,
            name: "Time",
            unit: "",
            kind: None,
            codec: Codec::Timestamp,
            size: 6,
        };
        let raw = clock.encode(value, None)?;
        let mut payload = vec![0x03, 0x02, 0x06];
        payload.extend_from_slice(&raw);
        let cmd = ProtocolCommand::aa55(&payload, Some(0x0382), 0);
        self.protocol.send(&cmd)?;
        Ok(())
    }

    /// Read the grid export limit in watts (Python `get_grid_export_limit`).
    pub fn get_grid_export_limit(&mut self) -> Result<Value> {
        self.read_setting("grid_export_limit")
    }

    /// Set the grid export limit in watts (Python `set_grid_export_limit`). A negative limit is
    /// ignored, as in Python.
    pub fn set_grid_export_limit(&mut self, export_limit: i64) -> Result<()> {
        if export_limit < 0 {
            return Ok(());
        }
        let limit = u16::try_from(export_limit)
            .map_err(|_| InverterError::InvalidValue(format!("export limit {export_limit} is out of range")))?;
        let mut payload = vec![0x03, 0x35, 0x02];
        payload.extend_from_slice(&limit.to_be_bytes());
        self.protocol.send(&ProtocolCommand::aa55(&payload, Some(0x03B5), 0))?;
        Ok(())
    }

    /// Read the on-grid battery depth of discharge in percent (Python `get_ongrid_battery_dod`).
    pub fn get_ongrid_battery_dod(&mut self) -> Result<Value> {
        self.read_setting("dod")
    }

    /// Set the on-grid battery depth of discharge in percent (Python `set_ongrid_battery_dod`).
    /// The inverter stores 100 minus the depth. Values outside 0 to 100 are ignored, as in Python.
    pub fn set_ongrid_battery_dod(&mut self, dod: i64) -> Result<()> {
        if !(0..=100).contains(&dod) {
            return Ok(());
        }
        self.protocol.send(&ProtocolCommand::aa55_write(0x0560, (100 - dod) as u16))?;
        Ok(())
    }

    /// The operation modes this model supports (Python `get_operation_modes`). Peak shaving and
    /// self use are never listed, and the emulated eco modes only when `include_emulated` is set.
    pub fn operation_modes(&self, include_emulated: bool) -> Vec<OperationMode> {
        let mut modes = vec![
            OperationMode::General,
            OperationMode::OffGrid,
            OperationMode::Backup,
            OperationMode::Eco,
            OperationMode::EcoCharge,
            OperationMode::EcoDischarge,
        ];
        if !include_emulated {
            modes.retain(|m| !matches!(m, OperationMode::EcoCharge | OperationMode::EcoDischarge));
        }
        modes
    }

    /// The current operation mode (Python `get_operation_mode`). `None` for an unknown work mode.
    pub fn get_operation_mode(&mut self) -> Result<Option<OperationMode>> {
        let Value::Int(code) = self.read_setting("work_mode")? else { return Ok(None) };
        let Some(mode) = OperationMode::from_code(code) else { return Ok(None) };
        if mode != OperationMode::Eco {
            return Ok(Some(mode));
        }
        Ok(Some(match self.read_setting("eco_mode_1")? {
            Value::Eco(group) if group.is_eco_charge_mode() => OperationMode::EcoCharge,
            Value::Eco(group) if group.is_eco_discharge_mode() => OperationMode::EcoDischarge,
            _ => OperationMode::Eco,
        }))
    }

    /// Set the operation mode (Python `set_operation_mode`). The steps depend on the ARM firmware,
    /// as in Python. Peak shaving is refused, and self use does nothing, as in Python.
    pub fn set_operation_mode(&mut self, mode: OperationMode, eco_mode_power: i64, eco_mode_soc: i64) -> Result<()> {
        let arm = self.info.arm_version;
        let eco_v2 = supports_eco_mode_v2(&self.info);
        match mode {
            OperationMode::General => {
                if arm >= 7 {
                    if eco_v2 {
                        self.clear_battery_mode_param()?;
                    } else {
                        self.set_limit_power(false, (0, 0), (0, 0), 0)?;
                        self.set_limit_power(true, (0, 0), (0, 0), 0)?;
                        self.clear_battery_mode_param()?;
                    }
                } else {
                    self.set_limit_power(false, (0, 0), (0, 0), 0)?;
                    self.set_limit_power(true, (0, 0), (0, 0), 0)?;
                }
                self.set_offgrid_work_mode(0)?;
                self.set_work_mode(OperationMode::General)?;
            }
            OperationMode::OffGrid => {
                if arm >= 7 {
                    self.clear_battery_mode_param()?;
                } else {
                    self.set_limit_power(false, (0, 0), (23, 59), 0)?;
                    self.set_limit_power(true, (0, 0), (0, 0), 0)?;
                }
                self.set_offgrid_work_mode(1)?;
                self.set_relay_control(3)?;
                self.set_store_energy_mode(0)?;
                self.set_work_mode(OperationMode::OffGrid)?;
            }
            OperationMode::Backup => {
                if arm >= 7 {
                    if eco_v2 {
                        self.clear_battery_mode_param()?;
                    } else {
                        self.clear_battery_mode_param()?;
                        self.set_limit_power(false, (0, 0), (23, 59), 10)?;
                    }
                } else {
                    self.set_limit_power(false, (0, 0), (23, 59), 10)?;
                    self.set_limit_power(true, (0, 0), (0, 0), 0)?;
                }
                self.set_offgrid_work_mode(0)?;
                self.set_work_mode(OperationMode::Backup)?;
            }
            OperationMode::Eco => self.set_eco_mode()?,
            OperationMode::PeakShaving => {
                return Err(InverterError::Unsupported("Operation not supported.".into()));
            }
            OperationMode::SelfUse => {}
            OperationMode::EcoCharge | OperationMode::EcoDischarge => {
                if !(0..=100).contains(&eco_mode_power) || !(0..=100).contains(&eco_mode_soc) {
                    return Err(InverterError::InvalidValue("eco mode power and SoC must be 0 to 100".into()));
                }
                let version1 = self.settings.iter().find(|s| s.id == "eco_mode_1").map(|s| s.size == 8).unwrap_or(true);
                let mut group = match self.read_setting("eco_mode_1")? {
                    Value::Eco(group) => group,
                    _ => EcoGroup::blank(version1),
                };
                group.set_schedule_type(ScheduleType::EcoMode, false);
                let bytes = if mode == OperationMode::EcoCharge {
                    group.encode_charge(eco_mode_power, eco_mode_soc)
                } else {
                    group.encode_discharge(eco_mode_power)
                };
                let written = EcoGroup::parse(group.version1, &bytes)
                    .map_err(|e| InverterError::InvalidValue(format!("eco_mode_1: {e}")))?;
                self.write_setting("eco_mode_1", &Value::Eco(written))?;
                for id in ["eco_mode_2_switch", "eco_mode_3_switch", "eco_mode_4_switch"] {
                    self.write_setting(id, &Value::Int(0))?;
                }
                self.set_eco_mode()?;
            }
        }
        Ok(())
    }

    /// The current EMS mode is not available on ES/EM/BP inverters (Python raises).
    pub fn get_ems_mode(&mut self) -> Result<Option<crate::modes::EmsMode>> {
        Err(InverterError::Unsupported("Operation not supported.".into()))
    }

    /// Setting the EMS mode is not available on ES/EM/BP inverters (Python raises).
    pub fn set_ems_mode(&mut self, _mode: crate::modes::EmsMode, _power_limit: Option<i64>) -> Result<()> {
        Err(InverterError::Unsupported("Operation not supported.".into()))
    }

    /// Send one AA55 command and check its reply type (the Python `Aa55ProtocolCommand` pairs).
    fn aa55_command(&mut self, payload: &[u8], response_type: u16) -> Result<()> {
        self.protocol.send(&ProtocolCommand::aa55(payload, Some(response_type), 0))?;
        Ok(())
    }

    /// Clear the battery mode parameter (Python `_clear_battery_mode_param`).
    fn clear_battery_mode_param(&mut self) -> Result<()> {
        self.protocol.send(&ProtocolCommand::aa55_write(0x0700, 1))?;
        Ok(())
    }

    /// Set the charge (`discharge` false) or discharge window and limit (Python
    /// `_set_limit_power_for_charge` and `_set_limit_power_for_discharge`).
    fn set_limit_power(&mut self, discharge: bool, start: (u8, u8), stop: (u8, u8), limit: i64) -> Result<()> {
        if !(0..=100).contains(&limit) {
            return Err(InverterError::InvalidValue(format!("limit {limit} must be 0 to 100")));
        }
        let (command, response) = if discharge { (0x2D, 0x03AD) } else { (0x2C, 0x03AC) };
        let payload = [0x03, command, 0x05, start.0, start.1, stop.0, stop.1, limit as u8];
        self.aa55_command(&payload, response)
    }

    fn set_offgrid_work_mode(&mut self, mode: u8) -> Result<()> {
        self.aa55_command(&[0x03, 0x36, 0x01, mode], 0x03B6)
    }

    fn set_relay_control(&mut self, mode: u8) -> Result<()> {
        let param = match mode {
            2 => 16,
            3 => 48,
            _ => 0,
        };
        self.aa55_command(&[0x03, 0x27, 0x02, 0x00, param], 0x03B7)
    }

    fn set_store_energy_mode(&mut self, mode: u8) -> Result<()> {
        let param = match mode {
            0 => 4,
            1 => 2,
            2 => 8,
            3 => 1,
            _ => 0,
        };
        self.aa55_command(&[0x03, 0x26, 0x01, param], 0x03B6)
    }

    fn set_work_mode(&mut self, mode: OperationMode) -> Result<()> {
        self.aa55_command(&[0x03, 0x59, 0x01, mode.code() as u8], 0x03D9)
    }

    fn set_eco_mode(&mut self) -> Result<()> {
        self.set_offgrid_work_mode(0)?;
        self.set_work_mode(OperationMode::Eco)
    }

    /// Restart the inverter (Python `ES._reset_inverter`, private there). The inverter is offline
    /// while it restarts, so the caller should expect the connection to drop.
    pub fn reset_inverter(&mut self) -> Result<()> {
        self.protocol.send(&ProtocolCommand::aa55(&[0x03, 0x1D, 0x00], Some(0x039D), 0))?;
        Ok(())
    }

    /// Read the base settings (export limit, battery and charge settings, work mode).
    pub fn read_settings_data(&mut self) -> Result<RuntimeData> {
        let cmd = ProtocolCommand::aa55(&READ_SETTINGS_DATA, Some(READ_SETTINGS_DATA_TYPE), 0);
        let mut response = self.protocol.send(&cmd)?;
        Ok(RuntimeData::new(map_response(&mut response, &self.settings)))
    }
}

/// Whether the ARM and DSP versions of this model have the eco-mode schedules (Python
/// `ES._supports_eco_mode_v2`).
fn supports_eco_mode_v2(info: &DeviceInfo) -> bool {
    if info.arm_version < 14 {
        return false;
    }
    let serial = &info.serial_number;
    if serial.contains("EMU") || serial.contains("EMJ") {
        info.dsp1_version >= 11
    } else if serial.contains("ESU") || serial.contains("ESA") {
        info.dsp1_version >= 22
    } else if serial.contains("BPS") || serial.contains("BPU") {
        info.dsp1_version >= 10
    } else {
        false
    }
}

/// Add sensors to a list, replacing any with the same id in place (Python dict update).
fn merge_settings(settings: &mut Vec<Sensor>, extra: Vec<Sensor>) {
    for sensor in extra {
        match settings.iter().position(|s| s.id == sensor.id) {
            Some(i) => settings[i] = sensor,
            None => settings.push(sensor),
        }
    }
}

/// The current UTC time.
fn utc_now() -> Timestamp {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    timestamp_from_unix(secs)
}

/// Calendar date and time (UTC) for Unix seconds, using the proleptic Gregorian calendar.
pub(crate) fn timestamp_from_unix(secs: i64) -> Timestamp {
    let days = secs.div_euclid(86_400) + 719_468;
    let rem = secs.rem_euclid(86_400);
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Timestamp {
        year: year as u16,
        month: month as u8,
        day: day as u8,
        hour: (rem / 3600) as u8,
        minute: ((rem % 3600) / 60) as u8,
        second: (rem % 60) as u8,
    }
}

/// Firmware string layout: 2 digits DSP1, 2 digits DSP2, then one base-36 digit ARM version.
/// Parsing stops at the first field that is not a number, as the Python `int()` calls do.
fn parse_firmware_versions(firmware: &str, info: &mut DeviceInfo) {
    let chars: Vec<char> = firmware.chars().collect();
    if chars.len() >= 2 {
        match digits(&chars[0..2]) {
            Some(v) => info.dsp1_version = v,
            None => return,
        }
    }
    if chars.len() >= 4 {
        match digits(&chars[2..4]) {
            Some(v) => info.dsp2_version = v,
            None => return,
        }
    }
    if chars.len() >= 5 {
        if let Some(v) = chars[4].to_digit(36) {
            info.arm_version = v as u16;
        }
    }
}

fn digits(chars: &[char]) -> Option<u16> {
    let text: String = chars.iter().collect();
    text.parse::<u16>().ok()
}

fn slice(data: &[u8], start: usize, end: usize) -> &[u8] {
    let end = end.min(data.len());
    let start = start.min(end);
    &data[start..end]
}

// Helpers for the calculated sensors. Each reads by absolute byte offset, as the Python lambdas do.

/// Voltage in volts from an unsigned 2-byte register (undefined reads as 0).
fn volt(d: &mut ProtocolResponse, addr: u16) -> f64 {
    read_u_at(d, addr, 2, 0xFFFF) as f64 / 10.0
}

/// Current in amps from an unsigned 2-byte register (undefined reads as 0).
fn amp(d: &mut ProtocolResponse, addr: u16) -> f64 {
    read_u_at(d, addr, 2, 0xFFFF) as f64 / 10.0
}

/// Unsigned 2-byte register, undefined reads as 0.
fn u16_or_zero(d: &mut ProtocolResponse, addr: u16) -> i64 {
    read_u_at(d, addr, 2, 0xFFFF) as i64
}

/// Signed 1-byte register (mode codes).
fn byte(d: &mut ProtocolResponse, addr: u16) -> i64 {
    read_i_at(d, addr, 1)
}

/// `-1` when the mode byte at `addr` equals `code`, otherwise `1`.
fn sign_if(d: &mut ProtocolResponse, addr: u16, code: i64) -> i64 {
    if byte(d, addr) == code {
        -1
    } else {
        1
    }
}

fn pv1_power(d: &mut ProtocolResponse) -> i64 {
    (volt(d, 0x0) * amp(d, 0x2)).round_ties_even() as i64
}

fn pv2_power(d: &mut ProtocolResponse) -> i64 {
    (volt(d, 0x5) * amp(d, 0x7)).round_ties_even() as i64
}

/// Battery power in watts; negative while charging (mode code 3).
fn battery_power(d: &mut ProtocolResponse) -> i64 {
    let p = (volt(d, 0xA) * amp(d, 0x12)).round_ties_even() as i64;
    p.abs() * sign_if(d, 30, 3)
}

/// Grid power in watts; negative when importing (mode code 2).
fn grid_power(d: &mut ProtocolResponse) -> i64 {
    let p = read_i_at(d, 38, 2);
    p.abs() * sign_if(d, 80, 2)
}

pub fn es_ppv1(d: &mut ProtocolResponse) -> Value {
    Value::Int(pv1_power(d))
}

pub fn es_ppv2(d: &mut ProtocolResponse) -> Value {
    Value::Int(pv2_power(d))
}

pub fn es_ppv(d: &mut ProtocolResponse) -> Value {
    Value::Int(pv1_power(d) + pv2_power(d))
}

/// Battery current in amps; negative while charging. `+ 0.0` turns -0.0 into 0.0.
pub fn es_ibattery1(d: &mut ProtocolResponse) -> Value {
    let i = amp(d, 0x12).abs() * sign_if(d, 30, 3) as f64;
    Value::Float(i + 0.0)
}

pub fn es_pbattery1(d: &mut ProtocolResponse) -> Value {
    Value::Int(battery_power(d))
}

pub fn es_pgrid(d: &mut ProtocolResponse) -> Value {
    Value::Int(grid_power(d))
}

/// Load on the back-up and on-grid outputs together.
pub fn es_plant_power(d: &mut ProtocolResponse) -> Value {
    Value::Int(u16_or_zero(d, 47) + u16_or_zero(d, 81))
}

/// PV + battery discharge - grid export.
pub fn es_house_consumption(d: &mut ProtocolResponse) -> Value {
    Value::Int(pv1_power(d) + pv2_power(d) + battery_power(d) - grid_power(d))
}

/// Depth of discharge setting: 100 minus the stored SoC limit.
pub fn es_dod(d: &mut ProtocolResponse) -> Value {
    Value::Int(100 - u16_or_zero(d, 32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ProtocolCommand;

    /// Framed running-data reply (AA 55 7F C0, type 01 86, length, payload, sum checksum).
    fn running(payload: &[u8]) -> ProtocolResponse {
        let cmd = ProtocolCommand::aa55(&READ_RUNNING_DATA, Some(READ_RUNNING_DATA_TYPE), 0);
        let mut raw = vec![0xAA, 0x55, 0x7F, 0xC0, 0x01, 0x86, payload.len() as u8];
        raw.extend_from_slice(payload);
        let sum: u32 = raw.iter().map(|&b| b as u32).sum();
        raw.extend_from_slice(&(sum as u16).to_be_bytes());
        ProtocolResponse::new(raw, cmd)
    }

    #[test]
    fn firmware_string_gives_dsp_and_arm_versions() {
        let mut info = DeviceInfo::default();
        parse_firmware_versions("04082", &mut info);
        assert_eq!((info.dsp1_version, info.dsp2_version, info.arm_version), (4, 8, 2));
    }

    #[test]
    fn firmware_parsing_stops_at_a_non_number() {
        let mut info = DeviceInfo::default();
        parse_firmware_versions("0A082", &mut info);
        assert_eq!((info.dsp1_version, info.dsp2_version), (0, 0));
    }

    #[test]
    fn arm_version_is_base_36() {
        let mut info = DeviceInfo::default();
        parse_firmware_versions("0408B", &mut info);
        assert_eq!(info.arm_version, 11);
    }

    #[test]
    fn pv_power_is_voltage_times_current_rounded() {
        // PV1: 300.0 V x 2.5 A = 750 W; PV2: 250.0 V x 3.0 A = 750 W
        let mut payload = vec![0u8; 12];
        payload[0..2].copy_from_slice(&3000u16.to_be_bytes());
        payload[2..4].copy_from_slice(&25u16.to_be_bytes());
        payload[5..7].copy_from_slice(&2500u16.to_be_bytes());
        payload[7..9].copy_from_slice(&30u16.to_be_bytes());
        let mut d = running(&payload);
        assert_eq!(es_ppv1(&mut d), Value::Int(750));
        assert_eq!(es_ppv2(&mut d), Value::Int(750));
        assert_eq!(es_ppv(&mut d), Value::Int(1500));
    }

    #[test]
    fn battery_current_is_negative_while_charging() {
        let mut payload = vec![0u8; 40];
        payload[18..20].copy_from_slice(&105u16.to_be_bytes()); // 10.5 A
        payload[30] = 3; // Charge
        let mut d = running(&payload);
        assert_eq!(es_ibattery1(&mut d), Value::Float(-10.5));
        payload[30] = 2; // Discharge
        let mut d = running(&payload);
        assert_eq!(es_ibattery1(&mut d), Value::Float(10.5));
    }

    #[test]
    fn grid_power_sign_follows_grid_mode_byte() {
        let mut payload = vec![0u8; 81];
        payload[38..40].copy_from_slice(&(-1200i16).to_be_bytes());
        payload[80] = 2; // importing
        assert_eq!(es_pgrid(&mut running(&payload)), Value::Int(-1200));
        payload[80] = 1; // exporting
        assert_eq!(es_pgrid(&mut running(&payload)), Value::Int(1200));
    }

    #[test]
    fn house_consumption_balances_pv_battery_and_grid() {
        // PV 1000 W, battery discharging 500 W, exporting 300 W -> 1200 W house load
        let mut payload = vec![0u8; 81];
        payload[0..2].copy_from_slice(&4000u16.to_be_bytes()); // 400.0 V
        payload[2..4].copy_from_slice(&25u16.to_be_bytes()); // 2.5 A -> 1000 W
        payload[10..12].copy_from_slice(&5000u16.to_be_bytes()); // 500.0 V
        payload[18..20].copy_from_slice(&10u16.to_be_bytes()); // 1.0 A -> 500 W
        payload[30] = 2; // discharging
        payload[38..40].copy_from_slice(&300i16.to_be_bytes());
        payload[80] = 1; // exporting
        assert_eq!(es_house_consumption(&mut running(&payload)), Value::Int(1200));
    }

    #[test]
    fn undefined_load_register_reads_as_zero() {
        let mut payload = vec![0xFF; 83];
        payload[80] = 0;
        assert_eq!(es_plant_power(&mut running(&payload)), Value::Int(0));
    }


    /// AA55 reply: header AA 55 7F C0, response type, length, payload, sum checksum.
    fn aa55_reply(rtype: [u8; 2], payload: &[u8]) -> Vec<u8> {
        let mut raw = vec![0xAA, 0x55, 0x7F, 0xC0, rtype[0], rtype[1], payload.len() as u8];
        raw.extend_from_slice(payload);
        let sum: u32 = raw.iter().map(|&b| b as u32).sum();
        raw.extend_from_slice(&(sum as u16).to_be_bytes());
        raw
    }

    /// Fake ES dongle on loopback: answers device info (01 02 00) and running data (01 06 00).
    /// Fake ES dongle with AA55 and Modbus RTU replies. `aa55` answers AA55 reads of
    /// `(offset, count)` and `modbus` answers Modbus reads of `(offset, count)`, both with the
    /// payload given. Any other request is ignored.
    type Writes = std::sync::Arc<std::sync::Mutex<Vec<(u16, Vec<u8>)>>>;

    /// Records every write as `(register, raw bytes)`.
    fn writes() -> Writes {
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))
    }

    fn spawn_fake_es_blocks(firmware: &str, aa55: Vec<(u16, u8, Vec<u8>)>, modbus: Vec<(u16, u16, Vec<u8>)>, writes: Writes) -> u16 {
        let mut info = vec![b' '; 70];
        info[0..5].copy_from_slice(firmware.as_bytes());
        info[5..15].copy_from_slice(b"GW5K-ES   ");
        info[31..47].copy_from_slice(b"ESU123456789ABC ");
        info[51..63].copy_from_slice(b"02169-05-S01");
        let info_reply = aa55_reply([0x01, 0x82], &info);
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                let reply = if n >= 9 && buf[4..7] == [0x01, 0x02, 0x00] {
                    info_reply.clone()
                } else if n >= 11 && buf[4..7] == [0x02, 0x39, 0x05] {
                    writes.lock().unwrap().push((u16::from_be_bytes([buf[7], buf[8]]), buf[10..12].to_vec()));
                    aa55_reply([0x02, 0xB9], &[])
                } else if n >= 11 && buf[4..7] == [0x02, 0x39, 0x0B] {
                    let len = buf[9] as usize;
                    writes.lock().unwrap().push((u16::from_be_bytes([buf[7], buf[8]]), buf[10..10 + len].to_vec()));
                    aa55_reply([0x02, 0xB9], &[])
                } else if n >= 9 && buf[4..7] == [0x03, 0x35, 0x02] {
                    // Export limit: recorded under the command's register 0x3502.
                    writes.lock().unwrap().push((0x3502, buf[7..9].to_vec()));
                    aa55_reply([0x03, 0xB5], &[])
                } else if n >= 7 && buf[4..7] == [0x03, 0x1D, 0x00] {
                    writes.lock().unwrap().push((0x031D, Vec::new()));
                    aa55_reply([0x03, 0x9D], &[])
                } else if n >= 7 && buf[4..7] == [0x03, 0x02, 0x06] {
                    aa55_reply([0x03, 0x82], &[])
                } else if n >= 8 && buf[1] == 0x06 {
                    // Modbus single write: echo the register and value in a 10-byte reply.
                    writes.lock().unwrap().push((u16::from_be_bytes([buf[2], buf[3]]), buf[4..6].to_vec()));
                    let mut reply = vec![0xAA, 0x55, buf[0], 0x06];
                    reply.extend_from_slice(&buf[2..6]);
                    let crc = crate::modbus::modbus_checksum(&reply[2..]);
                    reply.push((crc & 0xFF) as u8);
                    reply.push((crc >> 8) as u8);
                    reply
                } else if n >= 10 && buf[4..7] == [0x01, 0x1A, 0x03] {
                    let offset = u16::from_be_bytes([buf[7], buf[8]]);
                    let count = buf[9];
                    match aa55.iter().find(|(o, c, _)| *o == offset && *c == count) {
                        Some((_, _, payload)) => aa55_reply([0x01, 0x9A], payload),
                        None => continue,
                    }
                } else if n >= 8 && buf[1] == 0x03 {
                    let offset = u16::from_be_bytes([buf[2], buf[3]]);
                    let count = u16::from_be_bytes([buf[4], buf[5]]);
                    match modbus.iter().find(|(o, c, _)| *o == offset && *c == count) {
                        Some((_, _, payload)) => {
                            // Modbus replies over UDP start with AA 55, the address and the command.
                            let mut reply = vec![0xAA, 0x55, buf[0], 0x03, payload.len() as u8];
                            reply.extend_from_slice(payload);
                            let crc = crate::modbus::modbus_checksum(&reply[2..]);
                            reply.push((crc & 0xFF) as u8);
                            reply.push((crc >> 8) as u8);
                            reply
                        }
                        None => continue,
                    }
                } else {
                    continue;
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    fn spawn_fake_es() -> u16 {
        let mut info = vec![b' '; 70];
        info[0..5].copy_from_slice(b"04082");
        info[5..15].copy_from_slice(b"GW5K-ES   ");
        info[31..47].copy_from_slice(b"ESU123456789ABC ");
        info[51..63].copy_from_slice(b"02169-05-S01");
        let info_reply = aa55_reply([0x01, 0x82], &info);

        let mut running = vec![0u8; 81];
        running[0..2].copy_from_slice(&3000u16.to_be_bytes()); // PV1 300.0 V
        running[2..4].copy_from_slice(&50u16.to_be_bytes()); // PV1 5.0 A
        running[34..36].copy_from_slice(&2300u16.to_be_bytes()); // grid 230.0 V
        running[38..40].copy_from_slice(&(-800i16).to_be_bytes()); // grid power -800 W
        running[80] = 2; // importing
        let running_reply = aa55_reply([0x01, 0x86], &running);

        let mut settings = vec![0u8; 70];
        settings[22..24].copy_from_slice(&100u16.to_be_bytes()); // capacity 100 Ah
        settings[24..26].copy_from_slice(&512u16.to_be_bytes()); // charge voltage 51.2 V
        settings[52..54].copy_from_slice(&3000u16.to_be_bytes()); // export limit 3000 W
        settings[66..68].copy_from_slice(&1u16.to_be_bytes()); // work mode 1
        let settings_reply = aa55_reply([0x01, 0x89], &settings);

        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                let reply = if n >= 9 && buf[4..7] == [0x01, 0x02, 0x00] {
                    &info_reply
                } else if n >= 9 && buf[4..7] == [0x01, 0x06, 0x00] {
                    &running_reply
                } else if n >= 9 && buf[4..7] == [0x01, 0x09, 0x00] {
                    &settings_reply
                } else {
                    continue;
                };
                socket.send_to(reply, peer).unwrap();
            }
        });
        port
    }

    #[test]
    fn reads_device_info_over_aa55() {
        let port = spawn_fake_es();
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        let info = es.device_info();
        assert_eq!(info.firmware, "04082");
        assert_eq!(info.model_name, "GW5K-ES");
        assert_eq!(info.serial_number, "ESU123456789ABC");
        assert_eq!(info.arm_firmware, "02169-05-S01");
        assert_eq!((info.dsp1_version, info.dsp2_version, info.arm_version), (4, 8, 2));
    }

    #[test]
    fn reads_runtime_data_over_aa55() {
        let port = spawn_fake_es();
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        let data = es.read_runtime_data().unwrap();
        assert_eq!(data.get("vpv1"), Some(&Value::Float(300.0)));
        assert_eq!(data.get("ipv1"), Some(&Value::Float(5.0)));
        assert_eq!(data.get("ppv1"), Some(&Value::Int(1500)));
        assert_eq!(data.get("vgrid"), Some(&Value::Float(230.0)));
        assert_eq!(data.get("pgrid"), Some(&Value::Int(-800)));
        assert_eq!(data.get("grid_in_out_label"), Some(&Value::Text("Importing".into())));
    }

    #[test]
    fn eco_settings_depend_on_the_firmware() {
        // ARM 2: only the group 8-byte settings exist, and fast charging is absent.
        let port = spawn_fake_es_blocks("04082", vec![], vec![], writes());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        let group1 = es.settings().iter().find(|s| s.id == "eco_mode_1").unwrap();
        assert_eq!(group1.offset, 1793);
        assert!(!es.settings().iter().any(|s| s.id == "fast_charging"));

        // ARM 19, DSP 22 on an ESU: the schedules replace the groups of the same id, and fast
        // charging is added.
        let port = spawn_fake_es_blocks("2222J", vec![], vec![], writes());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        let group1 = es.settings().iter().find(|s| s.id == "eco_mode_1").unwrap();
        assert_eq!(group1.offset, 47547);
        assert_eq!(es.settings().iter().filter(|s| s.id == "eco_mode_1").count(), 1);
        assert!(es.settings().iter().any(|s| s.id == "fast_charging"));
    }

    #[test]
    fn eco_group_reads_over_aa55_below_register_30000() {
        // Group 1 at 1793: 07:00-18:30, -50 % (charge), on, Mon-Sat.
        let group = vec![7, 0, 18, 30, 0xFF, 0xCE, 0xFF, 0x7E];
        let port = spawn_fake_es_blocks("04082", vec![(1793, 4, group)], vec![], writes());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        let value = es.read_setting("eco_mode_1").unwrap();
        assert_eq!(value.to_string(), "7:0-18:30 Mon,Tue,Wed,Thu,Fri,Sat -50% On");
    }

    #[test]
    fn schedule_and_fast_charging_read_over_modbus_above_register_30000() {
        // Schedule 1 at 47547 (12 bytes): 08:00-17:00, peak shaving form is not used here, eco
        // mode with on/off 0 (on), all days, power 20 %, SoC 100 %, all months.
        let schedule = vec![8, 0, 17, 0, 0, 127, 0, 20, 0, 100, 0x0F, 0xFF];
        let port = spawn_fake_es_blocks(
            "2222J",
            vec![],
            vec![(47547, 6, schedule), (47545, 1, vec![0x00, 0x01])],
            writes(),
        );
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        assert_eq!(
            es.read_setting("eco_mode_1").unwrap().to_string(),
            "8:0-17:0 Sun,Mon,Tue,Wed,Thu,Fri,Sat 20% (SoC 100%) Off"
        );
        assert_eq!(es.read_setting("fast_charging").unwrap(), Value::Int(1));
    }

    #[test]
    fn writes_go_over_aa55_below_register_30000_and_over_modbus_above() {
        let log = writes();
        let port = spawn_fake_es_blocks("04082", vec![], vec![], log.clone());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        // Export limit is a 2-byte setting at 52: one AA55 single write.
        es.write_setting("grid_export_limit", &Value::Int(2000)).unwrap();
        // Group 1 is 8 bytes at 1793: one AA55 multi write.
        let group = crate::eco::EcoGroup::parse(true, &[7, 0, 18, 30, 0xFF, 0xCE, 0xFF, 0x7E]).unwrap();
        es.write_setting("eco_mode_1", &Value::Eco(group)).unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            vec![(52, vec![0x07, 0xD0]), (1793, vec![7, 0, 18, 30, 0xFF, 0xCE, 0xFF, 0x7E])]
        );

        let log = writes();
        let port = spawn_fake_es_blocks("2222J", vec![], vec![], log.clone());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        es.write_setting("fast_charging", &Value::Int(1)).unwrap();
        es.write_setting("modbus45200", &Value::Int(5)).unwrap();
        assert_eq!(*log.lock().unwrap(), vec![(47545, vec![0x00, 0x01]), (45200, vec![0x00, 0x05])]);
    }

    #[test]
    fn export_limit_and_dod_writes_match_python() {
        let log = writes();
        let port = spawn_fake_es_blocks("04082", vec![], vec![], log.clone());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        es.set_grid_export_limit(3500).unwrap();
        es.set_grid_export_limit(-1).unwrap(); // ignored, as in Python
        es.set_ongrid_battery_dod(20).unwrap(); // stored as 100 - 20 = 80 at register 0x560
        es.set_ongrid_battery_dod(150).unwrap(); // ignored
        assert!(matches!(es.set_grid_export_limit(70_000), Err(InverterError::InvalidValue(_))));
        assert_eq!(
            *log.lock().unwrap(),
            vec![(0x3502, vec![0x0D, 0xAC]), (0x0560, vec![0x00, 0x50])]
        );
    }

    #[test]
    fn reset_sends_the_restart_command() {
        let log = writes();
        let port = spawn_fake_es_blocks("04082", vec![], vec![], log.clone());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        es.reset_inverter().unwrap();
        assert_eq!(*log.lock().unwrap(), vec![(0x031D, vec![])]);
    }

    #[test]
    fn writes_reject_wrong_values_and_unknown_settings_without_sending() {
        let log = writes();
        let port = spawn_fake_es_blocks("04082", vec![], vec![], log.clone());
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        assert!(matches!(es.write_setting("eco_mode_1", &Value::Int(5)), Err(InverterError::InvalidValue(_))));
        assert!(matches!(es.write_setting("no_such", &Value::Int(5)), Err(InverterError::Unsupported(_))));
        assert!(log.lock().unwrap().is_empty());
    }

    type Log = std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>;

    fn fresh_log() -> Log {
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))
    }

    /// Reply type Python expects for an AA55 write command, by its second and third bytes.
    fn aa55_write_reply(command: u8) -> [u8; 2] {
        match command {
            0x2C => [0x03, 0xAC],
            0x2D => [0x03, 0xAD],
            0x36 => [0x03, 0xB6],
            0x27 => [0x03, 0xB7],
            0x26 => [0x03, 0xB6],
            0x59 => [0x03, 0xD9],
            0x35 => [0x03, 0xB5],
            0x1D => [0x03, 0x9D],
            0x02 => [0x03, 0x82],
            _ => [0x02, 0xB9],
        }
    }

    /// Fake ES that answers device info, AA55 reads of `aa55` and Modbus reads of `modbus`, and
    /// logs the payload of every write (AA55 payloads after the header, Modbus requests without
    /// the CRC).
    fn spawn_fake_es_log(firmware: &str, aa55: Vec<(u16, u8, Vec<u8>)>, modbus: Vec<(u16, u16, Vec<u8>)>, log: Log) -> u16 {
        let mut info = vec![b' '; 70];
        info[0..5].copy_from_slice(firmware.as_bytes());
        info[5..15].copy_from_slice(b"GW5K-ES   ");
        info[31..47].copy_from_slice(b"ESU123456789ABC ");
        info[51..63].copy_from_slice(b"02169-05-S01");
        let info_reply = aa55_reply([0x01, 0x82], &info);
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                let reply: Vec<u8> = if n >= 9 && buf[4..7] == [0x01, 0x02, 0x00] {
                    info_reply.clone()
                } else if n >= 10 && buf[4..7] == [0x01, 0x1A, 0x03] {
                    let offset = u16::from_be_bytes([buf[7], buf[8]]);
                    let count = buf[9];
                    match aa55.iter().find(|(o, c, _)| *o == offset && *c == count) {
                        Some((_, _, payload)) => aa55_reply([0x01, 0x9A], payload),
                        None => continue,
                    }
                } else if n >= 7 && buf[4] == 0x02 {
                    log.lock().unwrap().push(buf[4..n - 2].to_vec());
                    aa55_reply(aa55_write_reply(0x39), &[])
                } else if n >= 7 && buf[4] == 0x03 {
                    log.lock().unwrap().push(buf[4..n - 2].to_vec());
                    aa55_reply(aa55_write_reply(buf[5]), &[])
                } else if n >= 8 && (buf[1] == 0x06 || buf[1] == 0x10) {
                    log.lock().unwrap().push(buf[..n - 2].to_vec());
                    let mut reply = vec![0xAA, 0x55, buf[0], buf[1]];
                    reply.extend_from_slice(&buf[2..6]);
                    let crc = crate::modbus::modbus_checksum(&reply[2..]);
                    reply.push((crc & 0xFF) as u8);
                    reply.push((crc >> 8) as u8);
                    reply
                } else if n >= 8 && buf[1] == 0x03 {
                    let offset = u16::from_be_bytes([buf[2], buf[3]]);
                    let count = u16::from_be_bytes([buf[4], buf[5]]);
                    match modbus.iter().find(|(o, c, _)| *o == offset && *c == count) {
                        Some((_, _, payload)) => {
                            let mut reply = vec![0xAA, 0x55, buf[0], 0x03, payload.len() as u8];
                            reply.extend_from_slice(payload);
                            let crc = crate::modbus::modbus_checksum(&reply[2..]);
                            reply.push((crc & 0xFF) as u8);
                            reply.push((crc >> 8) as u8);
                            reply
                        }
                        None => continue,
                    }
                } else {
                    continue;
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    #[test]
    fn eco_charge_on_a_v1_model_writes_the_group_then_switches_then_the_mode() {
        let log = fresh_log();
        let group = vec![0, 0, 23, 59, 0xFF, 0xCE, 0xFF, 0x7F];
        let aa55 = vec![
            (1793, 4, group),
            (1800, 1, vec![0x00, 0x01]),
            (1804, 1, vec![0x00, 0x01]),
            (1808, 1, vec![0x00, 0x01]),
        ];
        let mut es = Es::new("127.0.0.1", spawn_fake_es_log("04082", aa55, vec![], log.clone()), 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        es.set_operation_mode(OperationMode::EcoCharge, 50, 100).unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            vec![
                vec![0x02, 0x39, 0x0B, 0x07, 0x01, 0x08, 0x00, 0x00, 0x17, 0x3B, 0xFF, 0xCE, 0xFF, 0x7F],
                vec![0x02, 0x39, 0x05, 0x07, 0x08, 0x01, 0x00, 0x01],
                vec![0x02, 0x39, 0x05, 0x07, 0x0C, 0x01, 0x00, 0x01],
                vec![0x02, 0x39, 0x05, 0x07, 0x10, 0x01, 0x00, 0x01],
                vec![0x03, 0x36, 0x01, 0x00],
                vec![0x03, 0x59, 0x01, 0x03],
            ]
        );
    }

    #[test]
    fn general_and_off_grid_send_the_limits_and_modes_python_sends() {
        let log = fresh_log();
        let mut es = Es::new("127.0.0.1", spawn_fake_es_log("04082", vec![], vec![], log.clone()), 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        es.set_operation_mode(OperationMode::General, 100, 100).unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            vec![
                vec![0x03, 0x2C, 0x05, 0, 0, 0, 0, 0],
                vec![0x03, 0x2D, 0x05, 0, 0, 0, 0, 0],
                vec![0x03, 0x36, 0x01, 0x00],
                vec![0x03, 0x59, 0x01, 0x00],
            ]
        );

        log.lock().unwrap().clear();
        es.set_operation_mode(OperationMode::OffGrid, 100, 100).unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            vec![
                vec![0x03, 0x2C, 0x05, 0, 0, 23, 59, 0],
                vec![0x03, 0x2D, 0x05, 0, 0, 0, 0, 0],
                vec![0x03, 0x36, 0x01, 0x01],
                vec![0x03, 0x27, 0x02, 0x00, 0x30],
                vec![0x03, 0x26, 0x01, 0x04],
                vec![0x03, 0x59, 0x01, 0x01],
            ]
        );
    }

    #[test]
    fn peak_shaving_and_ems_are_refused_as_in_python() {
        let log = fresh_log();
        let mut es = Es::new("127.0.0.1", spawn_fake_es_log("04082", vec![], vec![], log.clone()), 0, Duration::from_millis(500), 1);
        es.read_device_info().unwrap();
        assert!(matches!(es.set_operation_mode(OperationMode::PeakShaving, 0, 0), Err(InverterError::Unsupported(_))));
        assert!(matches!(es.get_ems_mode(), Err(InverterError::Unsupported(_))));
        assert!(matches!(es.set_ems_mode(crate::modes::EmsMode::Auto, None), Err(InverterError::Unsupported(_))));
        assert!(log.lock().unwrap().is_empty());
        assert!(!es.operation_modes(true).contains(&OperationMode::PeakShaving));
        assert!(!es.operation_modes(false).contains(&OperationMode::EcoCharge));
    }

    #[test]
    fn reads_base_settings_over_aa55() {
        let port = spawn_fake_es();
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        let data = es.read_settings_data().unwrap();
        assert_eq!(data.get("capacity"), Some(&Value::Int(100)));
        assert_eq!(data.get("charge_v"), Some(&Value::Float(51.2)));
        assert_eq!(data.get("grid_export_limit"), Some(&Value::Int(3000)));
        assert_eq!(data.get("work_mode"), Some(&Value::Int(1)));
        // Eco-mode groups are not in the base settings reply, so they read as null here. They are
        // read on their own with read_setting.
        assert_eq!(data.get("eco_mode_1"), Some(&Value::Null));
    }

    #[test]
    fn read_sensor_returns_one_value_from_the_running_data() {
        let port = spawn_fake_es();
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        assert_eq!(es.read_sensor("vpv1").unwrap(), Value::Float(300.0));
        assert!(matches!(es.read_sensor("no_such_sensor"), Err(InverterError::Unsupported(_))));
    }

    #[test]
    fn unix_seconds_convert_to_calendar_time() {
        assert_eq!(timestamp_from_unix(0).to_string(), "1970-01-01 00:00:00");
        assert_eq!(timestamp_from_unix(1_767_225_600).to_string(), "2026-01-01 00:00:00");
        assert_eq!(timestamp_from_unix(1_709_164_799).to_string(), "2024-02-28 23:59:59");
        assert_eq!(timestamp_from_unix(1_709_164_800).to_string(), "2024-02-29 00:00:00");
    }

    #[test]
    fn read_setting_reads_base_settings_and_the_clock() {
        let port = spawn_fake_es();
        let mut es = Es::new("127.0.0.1", port, 0, Duration::from_millis(500), 1);
        assert_eq!(es.read_setting("capacity").unwrap(), Value::Int(100));
        assert_eq!(es.read_setting("grid_export_limit").unwrap(), Value::Int(3000));
        assert!(matches!(es.read_setting("time").unwrap(), Value::Timestamp(_)));
        assert!(matches!(es.read_setting("no_such_setting"), Err(InverterError::Unsupported(_))));
    }
}
