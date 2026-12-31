//! ET family support (ET/EH/BT/BH, platforms 205, 745 and 753).
//! Port of the device info and running-data parts of goodwe/et.py: running data, battery,
//! second battery, meter and MPPT blocks.
//!
//! Not yet ported: settings and write operations.

use std::time::Duration;

use crate::eco::EcoGroup;
use crate::exceptions::{InverterError, Result};
use crate::modes::{EmsMode, OperationMode, ScheduleType};
use crate::inverter::{read_register, read_sensor_value, write_register, write_sensor_value};
use crate::et_sensors::{
    battery2_extended_sensors, battery2_sensors, battery_sensors, meter_sensors, mppt_sensors, running_sensors,
    settings_arm_fw_19_sensors, settings_arm_fw_22_sensors, settings_sensors,
};
use crate::inverter::{decode_text, map_response, RuntimeData};
use crate::modbus::ILLEGAL_DATA_ADDRESS;
use crate::model;
use crate::protocol::{be_unsigned, InverterProtocol, ProtocolResponse, Transport};
use crate::sensor::{read_grid_mode, read_i_at, read_u_at, Sensor, Value};


/// Default Modbus address of ET/EH/BT/BH/ES/EM/BP inverters.
pub const DEFAULT_COMM_ADDR: u8 = 0xF7;

const READ_DEVICE_INFO: (u16, u16) = (0x88B8, 0x21);
const READ_RUNNING_DATA: (u16, u16) = (0x891C, 0x7D);
const READ_BATTERY_INFO: (u16, u16) = (0x9088, 0x18);
const READ_BATTERY2_INFO: (u16, u16) = (0x9858, 0x16);
const READ_BATTERY2_INFO_EXTENDED: (u16, u16) = (0x89BE, 0x06);
const READ_METER_DATA: (u16, u16) = (0x8CA0, 0x2D);
const READ_METER_DATA_EXTENDED: (u16, u16) = (0x8CA0, 0x3A);
const READ_METER_DATA_EXTENDED2: (u16, u16) = (0x8CA0, 0x7D);
const READ_MPPT_DATA: (u16, u16) = (0x89E5, 0x3D);

/// Meter sensors above this offset need the extended meter block (Python `_not_extended_meter`).
const EXTENDED_METER_OFFSET: u16 = 36045;
/// Meter sensors above this offset need the second extended meter block (Python `_not_extended_meter2`).
const EXTENDED_METER2_OFFSET: u16 = 36058;

pub use crate::inverter::DeviceInfo;

/// An ET family inverter reached over the protocol in `InverterProtocol`.
#[derive(Debug)]
pub struct Et {
    protocol: InverterProtocol,
    info: DeviceInfo,
    sensors: Vec<Sensor>,
    battery: Vec<Sensor>,
    battery2: Vec<Sensor>,
    battery2_extended: Vec<Sensor>,
    meter: Vec<Sensor>,
    mppt: Vec<Sensor>,
    settings: Vec<Sensor>,
    has_battery: bool,
    has_battery2: bool,
    has_meter_extended: bool,
    has_meter_extended2: bool,
    has_mppt: bool,
}

impl Et {
    /// Create an ET client. A `comm_addr` of 0 selects the default address `0xF7`.
    pub fn new(host: impl Into<String>, port: u16, comm_addr: u8, timeout: Duration, retries: u32) -> Self {
        let addr = if comm_addr == 0 { DEFAULT_COMM_ADDR } else { comm_addr };
        Self {
            protocol: InverterProtocol::new(host, port, addr, timeout, retries),
            info: DeviceInfo::default(),
            sensors: running_sensors(),
            battery: battery_sensors(),
            battery2: battery2_sensors(),
            battery2_extended: battery2_extended_sensors(),
            meter: meter_sensors(),
            mppt: mppt_sensors(),
            settings: settings_sensors(),
            has_battery: true,
            has_battery2: false,
            has_meter_extended: false,
            has_meter_extended2: false,
            has_mppt: false,
        }
    }

    /// Force the wire protocol instead of choosing it from the port number.
    pub fn with_transport(mut self, transport: Transport) -> Self {
        self.protocol = self.protocol.with_transport(transport);
        self
    }

    /// Keep the Modbus TCP connection open between requests (see `InverterProtocol::with_keep_alive`).
    pub fn with_keep_alive(mut self, keep_alive: bool) -> Self {
        self.protocol = self.protocol.with_keep_alive(keep_alive);
        self
    }

    /// Requests in a row that got no valid reply. Reset by the next successful request.
    pub fn consecutive_failures(&self) -> u32 {
        self.protocol.consecutive_failures()
    }

    /// Device information. Only populated after [`Et::read_device_info`].
    pub fn device_info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Runtime sensors that apply to this inverter (valid after [`Et::read_device_info`]).
    pub fn sensors(&self) -> &[Sensor] {
        &self.sensors
    }

    /// Battery sensors, read from block 37000 when the inverter reports a battery.
    pub fn battery_sensors(&self) -> &[Sensor] {
        &self.battery
    }

    /// Second battery sensors (block 0x9858), read when the model has a second battery.
    pub fn battery2_sensors(&self) -> &[Sensor] {
        &self.battery2
    }

    /// Extended second battery sensors (block 0x89BE), read with the second battery.
    pub fn battery2_extended_sensors(&self) -> &[Sensor] {
        &self.battery2_extended
    }

    /// Meter sensors (block 0x8CA0). Single-phase and extended-meter filters are applied.
    pub fn meter_sensors(&self) -> &[Sensor] {
        &self.meter
    }

    /// MPPT sensors (block 0x89E5), read on 745 platform and 15 kW+ models.
    pub fn mppt_sensors(&self) -> &[Sensor] {
        &self.mppt
    }

    /// Settings this inverter exposes. The firmware-dependent settings are added by
    /// [`Et::read_device_info`] when the inverter accepts their registers.
    pub fn settings(&self) -> &[Sensor] {
        &self.settings
    }

    /// Read the device information and tailor the sensor lists to the model.
    pub fn read_device_info(&mut self) -> Result<()> {
        let cmd = self.protocol.read_command(READ_DEVICE_INFO.0, READ_DEVICE_INFO.1);
        let response = self.protocol.send(&cmd)?;
        let d = response.response_data().to_vec();

        let info = DeviceInfo {
            modbus_version: u16_at(&d, 0),
            rated_power: u16_at(&d, 2),
            ac_output_type: u16_at(&d, 4),
            serial_number: decode_text(slice(&d, 6, 22)),
            model_name: decode_text(slice(&d, 22, 32)),
            dsp1_version: u16_at(&d, 32),
            dsp2_version: u16_at(&d, 34),
            dsp_svn_version: u16_at(&d, 36),
            arm_version: u16_at(&d, 38),
            arm_svn_version: u16_at(&d, 40),
            firmware: decode_text(slice(&d, 42, 54)),
            arm_firmware: decode_text(slice(&d, 54, 66)),
        };
        self.info = info;

        let serial = self.info.serial_number.clone();
        let rated = self.info.rated_power;
        if !model::is_4_mppt(&serial) && rated < 15000 {
            // No 3rd or 4th PV input on this model.
            self.sensors.retain(|s| !s.id.contains("pv4") && !s.id.contains("pv3"));
        }
        if model::is_single_phase(&serial) {
            // Single phase: drop the L2 and L3 sensors (ids ending in 2 or 3, except PV strings).
            self.sensors.retain(single_phase_only);
            self.meter.retain(single_phase_only);
        }
        if model::is_2_battery(&serial) || rated >= 25000 {
            self.has_battery2 = true;
        }
        if model::is_745_platform(&serial) || rated >= 15000 {
            self.has_mppt = true;
            self.has_meter_extended = true;
            self.has_meter_extended2 = true;
        } else {
            self.meter.retain(|s| (s.offset as u16) < EXTENDED_METER_OFFSET);
        }
        // Settings added in ARM firmware 19 and 22 exist only if the inverter accepts their registers.
        self.add_settings_if_readable((47547, 6), settings_arm_fw_19_sensors)?;
        self.add_settings_if_readable((47589, 6), settings_arm_fw_22_sensors)?;
        Ok(())
    }

    /// Probe `block`; if the inverter answers, add the settings from `make`. A rejected or failed
    /// probe means the firmware does not have them, which is not an error (Python `read_device_info`).
    fn add_settings_if_readable(&mut self, block: (u16, u16), make: fn() -> Vec<Sensor>) -> Result<()> {
        let cmd = self.protocol.read_command(block.0, block.1);
        match self.protocol.send(&cmd) {
            Ok(_) => self.settings.extend(make()),
            Err(InverterError::RequestRejected(_)) | Err(InverterError::RequestFailed(_)) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Every sensor definition across the running, battery, meter and MPPT blocks.
    fn all_sensors(&self) -> impl Iterator<Item = &Sensor> {
        self.sensors
            .iter()
            .chain(&self.battery)
            .chain(&self.battery2)
            .chain(&self.battery2_extended)
            .chain(&self.meter)
            .chain(&self.mppt)
    }

    /// Read the value of one sensor by id, or a raw register with `modbusN` (Python `read_sensor`).
    /// Sensors the inverter rejects read as `Value::Null`. Unknown ids are an error.
    pub fn read_sensor(&mut self, id: &str) -> Result<Value> {
        let found = self.all_sensors().find(|s| s.id == id).cloned();
        if let Some(sensor) = found {
            if sensor.size == 0 {
                // Calculated sensors have no registers of their own: read them from the running data.
                let data = self.read_runtime_data()?;
                return Ok(data.get(id).cloned().unwrap_or(Value::Null));
            }
            return self.read_one(&sensor);
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return self.read_raw_register(address);
        }
        Err(InverterError::Unsupported(format!("unknown sensor \"{id}\"")))
    }

    /// The operation modes this model supports (Python `get_operation_modes`). Peak shaving is
    /// listed only when the model has the peak-shaving setting, self use only on the 745 platform,
    /// and the emulated eco charge and discharge modes only when `include_emulated` is set.
    pub fn operation_modes(&self, include_emulated: bool) -> Vec<OperationMode> {
        let mut modes = vec![
            OperationMode::General,
            OperationMode::OffGrid,
            OperationMode::Backup,
            OperationMode::Eco,
            OperationMode::PeakShaving,
            OperationMode::SelfUse,
            OperationMode::EcoCharge,
            OperationMode::EcoDischarge,
        ];
        if !self.settings.iter().any(|s| s.id == "peak_shaving_mode") {
            modes.retain(|m| *m != OperationMode::PeakShaving);
        }
        if !model::is_745_platform(&self.info.serial_number) {
            modes.retain(|m| *m != OperationMode::SelfUse);
        }
        if !include_emulated {
            modes.retain(|m| !matches!(m, OperationMode::EcoCharge | OperationMode::EcoDischarge));
        }
        modes
    }

    /// The current operation mode (Python `get_operation_mode`). Eco mode is reported as eco
    /// charge or eco discharge when the first eco-mode group is the all-day form of either.
    /// `None` for a work mode the library does not know.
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

    /// Set the operation mode (Python `set_operation_mode`). For eco charge and eco discharge the
    /// first eco-mode group is rewritten, and the other eco groups are switched off. `eco_mode_power`
    /// is a percentage from 0 to 100, and `eco_mode_soc` too.
    pub fn set_operation_mode(&mut self, mode: OperationMode, eco_mode_power: i64, eco_mode_soc: i64) -> Result<()> {
        match mode {
            OperationMode::General => {
                self.write_setting("work_mode", &Value::Int(0))?;
                self.set_offline(false)?;
                self.clear_battery_mode_param()?;
            }
            OperationMode::OffGrid => {
                self.write_setting("work_mode", &Value::Int(1))?;
                self.set_offline(true)?;
                self.write_setting("backup_supply", &Value::Int(1))?;
                self.write_setting("cold_start", &Value::Int(4))?;
                self.clear_battery_mode_param()?;
            }
            OperationMode::Backup => {
                self.write_setting("work_mode", &Value::Int(2))?;
                self.set_offline(false)?;
                self.clear_battery_mode_param()?;
            }
            OperationMode::Eco => {
                self.write_setting("work_mode", &Value::Int(3))?;
                self.set_offline(false)?;
            }
            OperationMode::PeakShaving => {
                self.write_setting("work_mode", &Value::Int(4))?;
                self.set_offline(false)?;
                self.clear_battery_mode_param()?;
            }
            OperationMode::SelfUse => {
                self.write_setting("work_mode", &Value::Int(5))?;
                self.set_offline(false)?;
                self.clear_battery_mode_param()?;
            }
            OperationMode::EcoCharge | OperationMode::EcoDischarge => {
                if !(0..=100).contains(&eco_mode_power) || !(0..=100).contains(&eco_mode_soc) {
                    return Err(InverterError::InvalidValue("eco mode power and SoC must be 0 to 100".into()));
                }
                // Read the current group to keep its schedule type where it can be read.
                let version1 = self.settings.iter().find(|s| s.id == "eco_mode_1").map(|s| s.size == 8).unwrap_or(true);
                let mut group = match self.read_setting("eco_mode_1") {
                    Ok(Value::Eco(group)) => group,
                    Ok(_) | Err(InverterError::Unsupported(_)) => EcoGroup::blank(version1),
                    Err(e) => return Err(e),
                };
                group.set_schedule_type(ScheduleType::EcoMode, model::is_745_platform(&self.info.serial_number));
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
                self.write_setting("work_mode", &Value::Int(3))?;
                self.set_offline(false)?;
            }
        }
        Ok(())
    }

    /// Switch the grid-off mode register block (Python `_set_offline`).
    fn set_offline(&mut self, offline: bool) -> Result<()> {
        let value: [u8; 4] = if offline { [0x00, 0x07, 0x00, 0x00] } else { [0x00, 0x01, 0x00, 0x00] };
        let cmd = self.protocol.write_multi_command(0xB997, &value);
        self.protocol.send(&cmd)?;
        Ok(())
    }

    /// Clear the battery mode parameter (Python `_clear_battery_mode_param`).
    fn clear_battery_mode_param(&mut self) -> Result<()> {
        let cmd = self.protocol.write_command(0xB9AD, 1);
        self.protocol.send(&cmd)?;
        Ok(())
    }

    /// The current EMS mode (Python `get_ems_mode`). `None` for an unknown value.
    pub fn get_ems_mode(&mut self) -> Result<Option<EmsMode>> {
        Ok(match self.read_setting("ems_mode")? {
            Value::Int(code) => EmsMode::from_code(code),
            _ => None,
        })
    }

    /// Set the EMS mode and, when it is non-zero, its power limit (Python `set_ems_mode`).
    pub fn set_ems_mode(&mut self, mode: EmsMode, power_limit: Option<i64>) -> Result<()> {
        self.write_setting("ems_mode", &Value::Int(mode.code()))?;
        if let Some(limit) = power_limit.filter(|l| *l != 0) {
            self.write_setting("ems_power_limit", &Value::Int(limit))?;
        }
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
        self.write_setting("grid_export_limit", &Value::Int(export_limit))
    }

    /// Read the on-grid battery depth of discharge in percent (Python `get_ongrid_battery_dod`).
    /// The inverter stores the discharge depth, so this is 100 minus that value.
    pub fn get_ongrid_battery_dod(&mut self) -> Result<Value> {
        Ok(match self.read_setting("battery_discharge_depth")? {
            Value::Int(depth) => Value::Int(100 - depth),
            other => other,
        })
    }

    /// Set the on-grid battery depth of discharge in percent (Python `set_ongrid_battery_dod`).
    /// Values outside 0 to 100 are ignored, as in Python.
    pub fn set_ongrid_battery_dod(&mut self, dod: i64) -> Result<()> {
        if !(0..=100).contains(&dod) {
            return Ok(());
        }
        self.write_setting("battery_discharge_depth", &Value::Int(100 - dod))
    }

    /// Write one setting by id, or a raw register with `modbusN` (Python `write_setting`).
    /// This changes the inverter's configuration.
    pub fn write_setting(&mut self, id: &str, value: &Value) -> Result<()> {
        let found = self.settings.iter().find(|s| s.id == id).cloned();
        if let Some(setting) = found {
            return self.write_one(&setting, value);
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return write_register(&mut self.protocol, address, value);
        }
        Err(InverterError::Unsupported(format!("unknown setting \"{id}\"")))
    }

    /// Encode and write one setting. A one-byte setting first reads its register, so the other
    /// byte is kept, as Python `_write_setting` does.
    fn write_one(&mut self, setting: &Sensor, value: &Value) -> Result<()> {
        write_sensor_value(&mut self.protocol, setting, value)
    }

    /// Read the registers of one sensor or setting. A rejected address is `Unsupported` (and the
    /// caller decides what that means); other rejections read as `Null`.
    fn read_one(&mut self, sensor: &Sensor) -> Result<Value> {
        read_sensor_value(&mut self.protocol, sensor)
    }

    /// Read one setting by id, or a raw register with `modbusN` (Python `read_setting`).
    /// A setting the inverter rejects is removed from the list, as Python does.
    pub fn read_setting(&mut self, id: &str) -> Result<Value> {
        let found = self.settings.iter().find(|s| s.id == id).cloned();
        if let Some(setting) = found {
            return match self.read_one(&setting) {
                Err(InverterError::Unsupported(msg)) => {
                    self.settings.retain(|s| s.id != id);
                    Err(InverterError::Unsupported(msg))
                }
                other => other,
            };
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return self.read_raw_register(address);
        }
        Err(InverterError::Unsupported(format!("unknown setting \"{id}\"")))
    }

    /// Read every setting. Settings that fail read as `Null` (Python `read_settings_data`).
    pub fn read_settings_data(&mut self) -> Result<RuntimeData> {
        let ids: Vec<&'static str> = self.settings.iter().map(|s| s.id).collect();
        let mut entries = Vec::with_capacity(ids.len());
        for id in ids {
            let value = match self.read_setting(id) {
                Ok(v) => v,
                Err(InverterError::Unsupported(_)) | Err(InverterError::RequestFailed(_)) => Value::Null,
                Err(e) => return Err(e),
            };
            entries.push((id, value));
        }
        Ok(RuntimeData::new(entries))
    }

    /// Read one holding register as a signed 16-bit value (`modbusN` in Python).
    pub(crate) fn read_raw_register(&mut self, address: u16) -> Result<Value> {
        read_register(&mut self.protocol, address)
    }

    /// Read one block. `Ok(None)` when the inverter rejects the address, meaning the block is
    /// not supported. Other errors are returned.
    fn read_block(&mut self, block: (u16, u16)) -> Result<Option<ProtocolResponse>> {
        let cmd = self.protocol.read_command(block.0, block.1);
        match self.protocol.send(&cmd) {
            Ok(response) => Ok(Some(response)),
            Err(InverterError::RequestRejected(msg)) if msg == ILLEGAL_DATA_ADDRESS => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Read the running data and every block the model reports (battery, second battery, meter,
    /// MPPT). A block the inverter rejects is skipped and not tried again.
    pub fn read_runtime_data(&mut self) -> Result<RuntimeData> {
        let cmd = self.protocol.read_command(READ_RUNNING_DATA.0, READ_RUNNING_DATA.1);
        let mut response = self.protocol.send(&cmd)?;
        let mut entries = map_response(&mut response, &self.sensors);

        let battery_mode = entries
            .iter()
            .find(|(id, _)| *id == "battery_mode")
            .and_then(|(_, v)| v.as_i64())
            .unwrap_or(0);
        self.has_battery = battery_mode != 0;

        if self.has_battery {
            match self.read_block(READ_BATTERY_INFO)? {
                Some(mut response) => entries.extend(map_response(&mut response, &self.battery)),
                // Older firmware has no battery block: leave battery values out.
                None => self.has_battery = false,
            }
        }

        if self.has_battery2 {
            if let Some(mut response) = self.read_block(READ_BATTERY2_INFO)? {
                entries.extend(map_response(&mut response, &self.battery2));
                if let Some(mut response) = self.read_block(READ_BATTERY2_INFO_EXTENDED)? {
                    entries.extend(map_response(&mut response, &self.battery2_extended));
                }
            } else {
                self.has_battery2 = false;
            }
        }

        entries.extend(self.read_meter()?);

        if self.has_mppt {
            match self.read_block(READ_MPPT_DATA)? {
                Some(mut response) => entries.extend(map_response(&mut response, &self.mppt)),
                None => self.has_mppt = false,
            }
        }
        Ok(RuntimeData::new(entries))
    }

    /// Read the meter, trying the longest extended block first and falling back as the
    /// inverter rejects each one. Python `read_runtime_data` meter section.
    fn read_meter(&mut self) -> Result<Vec<(&'static str, Value)>> {
        let mut out = Vec::new();
        if self.has_meter_extended2 {
            if let Some(mut response) = self.read_block(READ_METER_DATA_EXTENDED2)? {
                out.extend(map_response(&mut response, &self.meter));
                return Ok(out);
            }
            self.has_meter_extended2 = false;
            self.meter.retain(|s| (s.offset as u16) < EXTENDED_METER2_OFFSET);
        }
        if self.has_meter_extended {
            if let Some(mut response) = self.read_block(READ_METER_DATA_EXTENDED)? {
                out.extend(map_response(&mut response, &self.meter));
                return Ok(out);
            }
            self.has_meter_extended = false;
            self.meter.retain(|s| (s.offset as u16) < EXTENDED_METER_OFFSET);
        }
        if let Some(mut response) = self.read_block(READ_METER_DATA)? {
            out.extend(map_response(&mut response, &self.meter));
        }
        Ok(out)
    }
}

fn single_phase_only(s: &Sensor) -> bool {
    !((s.id.ends_with('2') || s.id.ends_with('3')) && !s.id.contains("pv"))
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    be_unsigned(slice(data, offset, offset + 2)) as u16
}

fn slice(data: &[u8], start: usize, end: usize) -> &[u8] {
    let end = end.min(data.len());
    let start = start.min(end);
    &data[start..end]
}

/// Total PV power: sum of the four PV inputs, each read as unsigned (0 when undefined).
pub fn calc_ppv(data: &mut ProtocolResponse) -> Value {
    let total: i64 = [35105u16, 35109, 35113, 35117]
        .iter()
        .map(|&addr| read_u_at(data, addr, 4, 0xFFFF_FFFF) as i64)
        .sum();
    Value::Int(total)
}

/// Grid direction code from the active power register.
pub fn calc_grid_in_out(data: &mut ProtocolResponse) -> Value {
    Value::Int(read_grid_mode(data, 35140))
}

/// House consumption: PV + battery discharge - grid export.
pub fn calc_house_consumption(data: &mut ProtocolResponse) -> Value {
    let pv: i64 = [35105u16, 35109, 35113, 35117]
        .iter()
        .map(|&addr| read_u_at(data, addr, 4, 0xFFFF_FFFF) as i64)
        .sum();
    let battery = read_i_at(data, 35182, 4);
    let grid = read_i_at(data, 35140, 2);
    Value::Int(pv + battery - grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ProtocolCommand;
    use crate::sensor::Value;
    use std::net::UdpSocket;

    /// Modbus RTU reply: header, address, command, payload length, payload, CRC-16.
    fn rtu_reply(addr: u8, cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut reply = vec![0xAA, 0x55, addr, cmd, payload.len() as u8];
        reply.extend_from_slice(payload);
        let crc = crate::modbus::modbus_checksum(&reply[2..]);
        reply.push((crc & 0xFF) as u8);
        reply.push((crc >> 8) as u8);
        reply
    }

    /// Modbus RTU exception reply: header, address, command | 0x80, exception code, CRC-16.
    fn rtu_exception(addr: u8, cmd: u8, code: u8) -> Vec<u8> {
        let mut reply = vec![0xAA, 0x55, addr, cmd | 0x80, code];
        let crc = crate::modbus::modbus_checksum(&reply[2..]);
        reply.push((crc & 0xFF) as u8);
        reply.push((crc >> 8) as u8);
        reply
    }

    /// Set the 16-bit register at `addr` in a block that starts at register `base`.
    fn set_reg(block: &mut [u8], base: u16, addr: u16, value: u16) {
        let i = (addr - base) as usize * 2;
        block[i..i + 2].copy_from_slice(&value.to_be_bytes());
    }

    /// Fake ET inverter on loopback over UDP. Serves device info, running data and battery
    /// data. With `battery_missing` set, the battery block is answered with ILLEGAL DATA ADDRESS.
    fn spawn_fake_et(battery_missing: bool) -> u16 {
        let mut device = vec![0u8; 66];
        device[2..4].copy_from_slice(&10000u16.to_be_bytes());
        device[6..22].copy_from_slice(b"ET1234567890ABCD");
        device[22..32].copy_from_slice(b"GW10K-ET  ");

        let mut running = vec![0u8; 250];
        set_reg(&mut running, 35100, 35103, 3000); // vpv1 = 300.0 V
        set_reg(&mut running, 35100, 35121, 2300); // vgrid = 230.0 V
        set_reg(&mut running, 35100, 35123, 5000); // fgrid = 50.0 Hz
        set_reg(&mut running, 35100, 35140, (-1500i16) as u16); // active power = -1500 W
        set_reg(&mut running, 35100, 35184, 3); // battery mode = Charge
        set_reg(&mut running, 35100, 35187, 1); // work mode = Normal (On-Grid)
        set_reg(&mut running, 35100, 35106, 1000); // PV1 power, low word of u32 at 35105

        let mut battery = vec![0u8; 48];
        set_reg(&mut battery, 37000, 37007, 85); // SOC = 85 %

        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                if n < 8 {
                    continue;
                }
                let (addr, cmd) = (buf[0], buf[1]);
                let offset = u16::from_be_bytes([buf[2], buf[3]]);
                let reply = match offset {
                    0x88B8 => rtu_reply(addr, cmd, &device),
                    0x891C => rtu_reply(addr, cmd, &running),
                    0x9088 if battery_missing => rtu_exception(addr, cmd, 2),
                    0x9088 => rtu_reply(addr, cmd, &battery),
                    // EcoMode and peak shaving probes: report them as unsupported.
                    _ => rtu_exception(addr, cmd, 2),
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    fn fake_et_client(port: u16) -> Et {
        Et::new("127.0.0.1", port, 0, Duration::from_millis(500), 1).with_transport(Transport::Udp)
    }

    #[test]
    fn reads_device_info_and_trims_sensors_for_a_10kw_model() {
        let port = spawn_fake_et(false);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let info = et.device_info();
        assert_eq!(info.serial_number, "ET1234567890ABCD");
        assert_eq!(info.model_name, "GW10K-ET");
        assert_eq!(info.rated_power, 10000);
        assert!(!et.sensors().iter().any(|s| s.id.contains("pv3") || s.id.contains("pv4")));
        assert!(et.sensors().iter().any(|s| s.id == "vpv2"));
    }

    #[test]
    fn reads_runtime_data_including_battery() {
        let port = spawn_fake_et(false);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let data = et.read_runtime_data().unwrap();

        assert_eq!(data.get("vpv1"), Some(&Value::Float(300.0)));
        assert_eq!(data.get("vgrid"), Some(&Value::Float(230.0)));
        assert_eq!(data.get("fgrid"), Some(&Value::Float(50.0)));
        assert_eq!(data.get("active_power"), Some(&Value::Int(-1500)));
        assert_eq!(data.get("grid_in_out_label"), Some(&Value::Text("Importing".into())));
        assert_eq!(data.get("battery_mode_label"), Some(&Value::Text("Charge".into())));
        assert_eq!(data.get("work_mode_label"), Some(&Value::Text("Normal (On-Grid)".into())));
        assert_eq!(data.get("ppv"), Some(&Value::Int(1000)));
        // from the battery block
        assert_eq!(data.get("battery_soc"), Some(&Value::Int(85)));
    }

    #[test]
    fn runtime_data_without_battery_block_still_reads_the_grid() {
        let port = spawn_fake_et(true);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let data = et.read_runtime_data().unwrap();
        assert_eq!(data.get("vgrid"), Some(&Value::Float(230.0)));
        assert_eq!(data.get("battery_soc"), None);
    }

    #[test]
    fn running_sensor_table_has_every_python_sensor() {
        // Count of sensor definitions in goodwe/et.py __all_sensors (checked with ast).
        assert_eq!(crate::et_sensors::running_sensors().len(), RUNNING_SENSOR_COUNT);
        assert_eq!(crate::et_sensors::battery_sensors().len(), BATTERY_SENSOR_COUNT);
    }

    const RUNNING_SENSOR_COUNT: usize = 98;
    const BATTERY_SENSOR_COUNT: usize = 26;

    #[test]
    fn device_info_registers_decode_from_response_bytes() {
        let mut payload = vec![0u8; 66];
        payload[0..2].copy_from_slice(&[0x00, 0x0B]); // modbus version
        payload[2..4].copy_from_slice(&10000u16.to_be_bytes()); // rated power
        payload[6..22].copy_from_slice(b"ET1234567890ABCD");
        payload[22..32].copy_from_slice(b"GW10K-ET  ");
        assert_eq!(u16_at(&payload, 2), 10000);
        assert_eq!(decode_text(slice(&payload, 6, 22)), "ET1234567890ABCD");
        assert_eq!(decode_text(slice(&payload, 22, 32)), "GW10K-ET");
    }

    #[test]
    fn single_phase_filter_keeps_pv_strings_and_drops_phase_2_and_3() {
        let keep = |id: &'static str| Sensor {
            id,
            offset: 0,
            name: "",
            unit: "",
            kind: None,
            codec: crate::sensor::Codec::Integer,
            size: 2,
        };
        assert!(single_phase_only(&keep("vpv2")));
        assert!(!single_phase_only(&keep("vgrid2")));
        assert!(!single_phase_only(&keep("pgrid3")));
        assert!(single_phase_only(&keep("vgrid")));
    }

    #[test]
    fn new_defaults_comm_address_to_f7() {
        let et = Et::new("192.0.2.1", 8899, 0, Duration::from_secs(1), 3);
        let cmd: ProtocolCommand = et.protocol.read_command(0x88B8, 0x21);
        assert_eq!(cmd.request[0], 0xF7);
    }

    /// Fake ET inverter on loopback. Serves device info for the given serial and rated power,
    /// plus the running-data block and each `(offset, count, payload)` in `blocks`. Blocks are
    /// matched on both offset and count, since the meter blocks share an offset. Any other
    /// request is answered with ILLEGAL DATA ADDRESS.
    fn spawn_fake_et_blocks(serial: &str, rated: u16, blocks: Vec<(u16, u16, Vec<u8>)>) -> u16 {
        let mut device = vec![0u8; 66];
        device[2..4].copy_from_slice(&rated.to_be_bytes());
        device[6..6 + serial.len()].copy_from_slice(serial.as_bytes());
        device[22..32].copy_from_slice(b"GW10K-ET  ");

        let mut running = vec![0u8; 250];
        set_reg(&mut running, 35100, 35121, 2300); // vgrid = 230.0 V

        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                if n < 8 {
                    continue;
                }
                let (addr, cmd) = (buf[0], buf[1]);
                let offset = u16::from_be_bytes([buf[2], buf[3]]);
                let count = u16::from_be_bytes([buf[4], buf[5]]);
                let reply = if offset == 0x88B8 {
                    rtu_reply(addr, cmd, &device)
                } else if offset == 0x891C {
                    rtu_reply(addr, cmd, &running)
                } else if let Some((_, _, payload)) = blocks.iter().find(|(o, c, _)| *o == offset && *c == count) {
                    rtu_reply(addr, cmd, payload)
                } else {
                    rtu_exception(addr, cmd, 2)
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    type Writes = std::sync::Arc<std::sync::Mutex<Vec<(u16, Vec<u8>)>>>;

    /// Fake ET that serves device info, the running block, and `blocks` (offset, count, payload),
    /// and records each write as `(register, raw bytes)`. Single writes (0x06) and multi-register
    /// writes (0x10) are both recorded.
    fn spawn_fake_et_rw(serial: &str, blocks: Vec<(u16, u16, Vec<u8>)>, writes: Writes) -> u16 {
        let mut device = vec![0u8; 66];
        device[2..4].copy_from_slice(&10000u16.to_be_bytes());
        device[6..6 + serial.len()].copy_from_slice(serial.as_bytes());
        device[22..32].copy_from_slice(b"GW10K-ET  ");
        let mut running = vec![0u8; 250];
        set_reg(&mut running, 35100, 35121, 2300);

        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                if n < 8 {
                    continue;
                }
                let (addr, cmd) = (buf[0], buf[1]);
                let offset = u16::from_be_bytes([buf[2], buf[3]]);
                let count = u16::from_be_bytes([buf[4], buf[5]]);
                let reply = match cmd {
                    0x06 => {
                        writes.lock().unwrap().push((offset, buf[4..6].to_vec()));
                        let mut echo = vec![0xAA, 0x55, addr, cmd];
                        echo.extend_from_slice(&buf[2..6]);
                        let crc = crate::modbus::modbus_checksum(&echo[2..]);
                        echo.push((crc & 0xFF) as u8);
                        echo.push((crc >> 8) as u8);
                        echo
                    }
                    0x10 => {
                        let len = buf[6] as usize;
                        writes.lock().unwrap().push((offset, buf[7..7 + len].to_vec()));
                        let mut echo = vec![0xAA, 0x55, addr, cmd];
                        echo.extend_from_slice(&buf[2..6]);
                        let crc = crate::modbus::modbus_checksum(&echo[2..]);
                        echo.push((crc & 0xFF) as u8);
                        echo.push((crc >> 8) as u8);
                        echo
                    }
                    _ if offset == 0x88B8 => rtu_reply(addr, cmd, &device),
                    _ if offset == 0x891C => rtu_reply(addr, cmd, &running),
                    _ => match blocks.iter().find(|(o, c, _)| *o == offset && *c == count) {
                        Some((_, _, payload)) => rtu_reply(addr, cmd, payload),
                        None => rtu_exception(addr, cmd, 2),
                    },
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    fn fresh_writes() -> Writes {
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))
    }

    #[test]
    fn operation_modes_depend_on_the_model() {
        let port = spawn_fake_et_rw("ETU1234567890ABCD", vec![], fresh_writes());
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert_eq!(
            et.operation_modes(false),
            vec![OperationMode::General, OperationMode::OffGrid, OperationMode::Backup, OperationMode::Eco]
        );
        assert!(et.operation_modes(true).contains(&OperationMode::EcoCharge));
    }

    #[test]
    fn operation_mode_reads_eco_charge_from_the_first_group() {
        // Work mode 3 (eco), group 1 all day at -20 % (charge).
        let group = vec![0, 0, 23, 59, 0xFF, 0xEC, 0xFF, 0x7F];
        let blocks = vec![(47000, 1, vec![0x00, 0x03]), (47515, 4, group)];
        let mut et = fake_et_client(spawn_fake_et_rw("ETU1234567890ABCD", blocks, fresh_writes()));
        et.read_device_info().unwrap();
        assert_eq!(et.get_operation_mode().unwrap(), Some(OperationMode::EcoCharge));
    }

    #[test]
    fn eco_charge_writes_the_group_switches_and_mode_as_python_does() {
        let writes = fresh_writes();
        // Work mode 0 (general), eco groups 2 to 4 each have their switch read first.
        let blocks = vec![
            (47000, 1, vec![0x00, 0x00]),
            (47515, 4, vec![0, 0, 23, 59, 0xFF, 0xCE, 0xFF, 0x7F]),
            (47522, 1, vec![0x00, 0x01]),
            (47526, 1, vec![0x00, 0x01]),
            (47530, 1, vec![0x00, 0x01]),
        ];
        let mut et = fake_et_client(spawn_fake_et_rw("ETU1234567890ABCD", blocks, writes.clone()));
        et.read_device_info().unwrap();
        et.set_operation_mode(OperationMode::EcoCharge, 50, 100).unwrap();
        assert_eq!(
            *writes.lock().unwrap(),
            vec![
                (47515, vec![0x00, 0x00, 0x17, 0x3B, 0xFF, 0xCE, 0xFF, 0x7F]),
                (47522, vec![0x00, 0x01]),
                (47526, vec![0x00, 0x01]),
                (47530, vec![0x00, 0x01]),
                (47000, vec![0x00, 0x03]),
                (0xB997, vec![0x00, 0x01, 0x00, 0x00]),
            ]
        );
    }

    #[test]
    fn off_grid_sets_offline_backup_supply_and_cold_start() {
        let writes = fresh_writes();
        let blocks = vec![(45252, 1, vec![0, 0]), (45248, 1, vec![0, 0]), (47000, 1, vec![0, 0])];
        let mut et = fake_et_client(spawn_fake_et_rw("ETU1234567890ABCD", blocks, writes.clone()));
        et.read_device_info().unwrap();
        et.set_operation_mode(OperationMode::OffGrid, 100, 100).unwrap();
        let log = writes.lock().unwrap();
        assert_eq!(log.first(), Some(&(47000, vec![0x00, 0x01])));
        assert!(log.contains(&(0xB997, vec![0x00, 0x07, 0x00, 0x00])));
        assert_eq!(log.last(), Some(&(0xB9AD, vec![0x00, 0x01])));
    }

    #[test]
    fn ems_mode_reads_and_writes_mode_and_power_limit() {
        let writes = fresh_writes();
        let blocks = vec![(47511, 1, vec![0x00, 0x02])];
        let mut et = fake_et_client(spawn_fake_et_rw("ETU1234567890ABCD", blocks, writes.clone()));
        et.read_device_info().unwrap();
        assert_eq!(et.get_ems_mode().unwrap(), Some(EmsMode::ChargePv));
        et.set_ems_mode(EmsMode::Auto, Some(3000)).unwrap();
        et.set_ems_mode(EmsMode::Auto, Some(0)).unwrap(); // zero limit is not written, as in Python
        assert_eq!(
            *writes.lock().unwrap(),
            vec![(47511, vec![0x00, 0x01]), (47512, vec![0x0B, 0xB8]), (47511, vec![0x00, 0x01])]
        );
    }

    #[test]
    fn eco_mode_rejects_power_or_soc_out_of_range_without_writing() {
        let writes = fresh_writes();
        let mut et = fake_et_client(spawn_fake_et_rw("ETU1234567890ABCD", vec![], writes.clone()));
        et.read_device_info().unwrap();
        assert!(matches!(
            et.set_operation_mode(OperationMode::EcoDischarge, 101, 100),
            Err(InverterError::InvalidValue(_))
        ));
        assert!(writes.lock().unwrap().is_empty());
    }

    /// Meter block payload: 0x2D registers (90 bytes) with `active_power_total` (36008) set.
    fn meter_plain_payload() -> Vec<u8> {
        let mut block = vec![0u8; 90];
        set_reg(&mut block, 36000, 36008, 1234);
        block
    }

    /// Extended meter payload (0x7D registers) with `meter_e_total_exp1` (36092) set.
    fn meter_extended2_payload() -> Vec<u8> {
        let mut block = vec![0u8; 250];
        set_reg(&mut block, 36000, 36008, 1234);
        set_reg(&mut block, 36000, 36092, 7);
        block
    }

    #[test]
    fn meter_block_is_read_on_a_10kw_model() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![(0x8CA0, 0x2D, meter_plain_payload())]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let data = et.read_runtime_data().unwrap();
        assert_eq!(data.get("active_power_total"), Some(&Value::Int(1234)));
        // Extended meter values are filtered out on this model.
        assert_eq!(data.get("meter_e_total_exp1"), None);
    }

    #[test]
    fn extended_meter_block_is_read_on_a_745_platform() {
        let port = spawn_fake_et_blocks(
            "ETT1234567890ABCD",
            10000,
            vec![(0x8CA0, 0x7D, meter_extended2_payload())],
        );
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert!(!et.mppt_sensors().is_empty());
        let data = et.read_runtime_data().unwrap();
        assert_eq!(data.get("active_power_total"), Some(&Value::Int(1234)));
        assert!(data.get("meter_e_total_exp1").is_some());
    }

    #[test]
    fn meter_falls_back_to_the_extended_block_when_0x7d_is_rejected() {
        // The 745 platform asks for the 0x7D block first. Only the 0x3A block is served, so the
        // 0x7D sensors must be dropped and the 0x3A values read.
        let mut extended = vec![0u8; 116];
        set_reg(&mut extended, 36000, 36008, 4321);
        let port = spawn_fake_et_blocks("ETT1234567890ABCD", 10000, vec![(0x8CA0, 0x3A, extended)]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let data = et.read_runtime_data().unwrap();
        assert_eq!(data.get("active_power_total"), Some(&Value::Int(4321)));
        assert!(!et.meter_sensors().iter().any(|s| s.offset >= 36058));
        assert!(et.meter_sensors().iter().any(|s| s.offset >= 36045));
    }

    #[test]
    fn meter_falls_back_to_the_plain_block_when_extended_blocks_are_rejected() {
        let port = spawn_fake_et_blocks("ETT1234567890ABCD", 10000, vec![(0x8CA0, 0x2D, meter_plain_payload())]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let data = et.read_runtime_data().unwrap();
        assert_eq!(data.get("active_power_total"), Some(&Value::Int(1234)));
        assert!(!et.meter_sensors().iter().any(|s| s.offset >= 36045));
        assert!(!et.has_meter_extended && !et.has_meter_extended2);
    }

    #[test]
    fn rejected_mppt_block_is_not_tried_again() {
        let port = spawn_fake_et_blocks("ETT1234567890ABCD", 10000, vec![]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert!(et.has_mppt);
        et.read_runtime_data().unwrap();
        assert!(!et.has_mppt);
    }

    #[test]
    fn duplicate_meter_ids_keep_the_last_value() {
        let data = crate::inverter::RuntimeData::new(vec![
            ("meter_e_total_exp", Value::Int(1)),
            ("vgrid", Value::Int(230)),
            ("meter_e_total_exp", Value::Int(2)),
        ]);
        assert_eq!(data.get("meter_e_total_exp"), Some(&Value::Int(2)));
        assert_eq!(data.len(), 2);
        assert_eq!(data.iter().next().unwrap().0, "meter_e_total_exp");
    }

    #[test]
    fn read_sensor_reads_one_sensor_and_raw_registers() {
        let blocks = vec![
            (35103, 1, vec![0x0B, 0xB8]), // vpv1 = 300.0 V
            (35101, 1, vec![0x00, 0x07]), // raw register 35101 = 7 (35100 is the running block)
        ];
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, blocks);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert_eq!(et.read_sensor("vpv1").unwrap(), Value::Float(300.0));
        assert_eq!(et.read_sensor("modbus35101").unwrap(), Value::Int(7));
    }

    #[test]
    fn read_sensor_rejects_unknown_and_unsupported_sensors() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert!(matches!(et.read_sensor("no_such_sensor"), Err(InverterError::Unsupported(_))));
        // Register is valid but the fake inverter rejects the address: unknown to this model.
        assert!(matches!(et.read_sensor("vpv2"), Err(InverterError::Unsupported(_))));
    }

    #[test]
    fn read_sensor_for_a_calculated_sensor_reads_the_running_data() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert_eq!(et.read_sensor("ppv").unwrap(), Value::Int(0));
    }

    #[test]
    fn sensors_carry_python_byte_sizes() {
        let sensors = running_sensors();
        assert_eq!(sensors.iter().find(|s| s.id == "vpv1").unwrap().size, 2);
        assert_eq!(sensors.iter().find(|s| s.id == "ppv").unwrap().size, 0);
        assert_eq!(meter_sensors().iter().find(|s| s.id == "meter_e_total_exp1").unwrap().size, 8);
    }

    #[test]
    fn read_setting_reads_integer_and_timestamp_settings() {
        let blocks = vec![
            (45127, 1, vec![0x00, 0xF7]),                    // comm_address = 247
            (45200, 3, vec![26, 12, 31, 12, 0, 1]),           // time = 2026-12-31 12:00:01
        ];
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, blocks);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert_eq!(et.read_setting("comm_address").unwrap(), Value::Int(247));
        assert_eq!(et.read_setting("time").unwrap().to_string(), "2026-12-31 12:00:01");
    }

    #[test]
    fn eco_mode_group_reads_as_a_parsed_group() {
        // Group 1: 07:00-18:30, -50 % (charge), on, Mon-Sat. Registers 47515 to 47518.
        let group = vec![7, 0, 18, 30, 0xFF, 0xCE, 0xFF, 0x7E];
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![(47515, 4, group)]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let value = et.read_setting("eco_mode_1").unwrap();
        assert_eq!(value.to_string(), "7:0-18:30 Mon,Tue,Wed,Thu,Fri,Sat -50% On");
        assert!(matches!(value, Value::Eco(ref g) if g.power == -50 && !g.is_eco_charge_mode()));
    }

    #[test]
    fn eco_mode_write_rejects_values_of_the_wrong_kind_without_sending() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert!(matches!(
            et.write_setting("eco_mode_1", &Value::Int(5)),
            Err(InverterError::InvalidValue(_))
        ));
    }

    #[test]
    fn firmware_gated_settings_are_added_only_when_the_registers_answer() {
        let without = fake_et_client(spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![]));
        let mut without = without;
        without.read_device_info().unwrap();
        assert!(!without.settings().iter().any(|s| s.id == "fast_charging"));
        assert!(!without.settings().iter().any(|s| s.id == "eco_mode_enable"));

        let with = spawn_fake_et_blocks(
            "ETU1234567890ABCD",
            10000,
            vec![(47547, 6, vec![0u8; 12]), (47589, 6, vec![0u8; 12])],
        );
        let mut with = fake_et_client(with);
        with.read_device_info().unwrap();
        assert!(with.settings().iter().any(|s| s.id == "fast_charging"));
        assert!(with.settings().iter().any(|s| s.id == "eco_mode_enable"));
    }

    #[test]
    fn rejected_setting_is_removed_from_the_list() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert!(et.settings().iter().any(|s| s.id == "battery_capacity"));
        assert!(matches!(et.read_setting("battery_capacity"), Err(InverterError::Unsupported(_))));
        assert!(!et.settings().iter().any(|s| s.id == "battery_capacity"));
    }

    #[test]
    fn read_settings_data_maps_failed_settings_to_null() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![(45127, 1, vec![0x00, 0x05])]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        let data = et.read_settings_data().unwrap();
        assert_eq!(data.get("comm_address"), Some(&Value::Int(5)));
        assert_eq!(data.get("battery_capacity"), Some(&Value::Null));
    }

    /// Fake ET inverter that records every write as `(register, value)` and echoes it back.
    fn spawn_fake_et_recording_writes(writes: std::sync::Arc<std::sync::Mutex<Vec<(u16, u16)>>>) -> u16 {
        let mut device = vec![0u8; 66];
        device[2..4].copy_from_slice(&10000u16.to_be_bytes());
        device[6..22].copy_from_slice(b"ETU123456789ABCD");
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                if n < 8 {
                    continue;
                }
                let (addr, cmd) = (buf[0], buf[1]);
                let reply = if cmd == 0x06 {
                    let register = u16::from_be_bytes([buf[2], buf[3]]);
                    let value = u16::from_be_bytes([buf[4], buf[5]]);
                    writes.lock().unwrap().push((register, value));
                    // Echo: header, address, command, register, value, CRC-16 (little-endian).
                    let mut echo = vec![0xAA, 0x55, addr, cmd];
                    echo.extend_from_slice(&buf[2..6]);
                    let crc = crate::modbus::modbus_checksum(&echo[2..]);
                    echo.push((crc & 0xFF) as u8);
                    echo.push((crc >> 8) as u8);
                    echo
                } else if u16::from_be_bytes([buf[2], buf[3]]) == 0x88B8 {
                    rtu_reply(addr, cmd, &device)
                } else {
                    rtu_exception(addr, cmd, 2)
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    #[test]
    fn write_setting_sends_the_encoded_register() {
        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let port = spawn_fake_et_recording_writes(writes.clone());
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        et.write_setting("comm_address", &Value::Int(247)).unwrap();
        et.write_setting("modbus45200", &Value::Int(5)).unwrap();
        assert_eq!(*writes.lock().unwrap(), vec![(45127, 247), (45200, 5)]);
    }

    #[test]
    fn export_limit_and_dod_writes_go_to_their_registers() {
        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let port = spawn_fake_et_recording_writes(writes.clone());
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        et.set_grid_export_limit(4000).unwrap();
        et.set_grid_export_limit(-1).unwrap(); // ignored, as in Python
        et.set_ongrid_battery_dod(20).unwrap(); // stored as 100 - 20 = 80
        et.set_ongrid_battery_dod(101).unwrap(); // ignored
        assert_eq!(*writes.lock().unwrap(), vec![(47510, 4000), (45356, 80)]);
    }

    #[test]
    fn ongrid_dod_reads_as_100_minus_the_stored_depth() {
        let port = spawn_fake_et_blocks("ETU1234567890ABCD", 10000, vec![(45356, 1, vec![0x00, 0x50])]);
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert_eq!(et.get_ongrid_battery_dod().unwrap(), Value::Int(20));
    }

    #[test]
    fn write_setting_rejects_out_of_range_and_unwritable_values_without_sending() {
        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let port = spawn_fake_et_recording_writes(writes.clone());
        let mut et = fake_et_client(port);
        et.read_device_info().unwrap();
        assert!(matches!(
            et.write_setting("comm_address", &Value::Int(70000)),
            Err(InverterError::InvalidValue(_))
        ));
        // Text is not a number for an integer setting.
        assert!(matches!(
            et.write_setting("grid_export_limit", &Value::Text("ten".into())),
            Err(InverterError::InvalidValue(_))
        ));
        assert!(writes.lock().unwrap().is_empty());
    }
}
