//! Shared inverter types. Port of the generic parts of goodwe/inverter.py.

use std::time::Duration;

use crate::discovery::Family;
use crate::dt::Dt;
use crate::es::Es;
use crate::et::Et;
use crate::exceptions::{InverterError, Result};
use crate::modbus::ILLEGAL_DATA_ADDRESS;
use crate::protocol::{be_signed, InverterProtocol, ProtocolResponse};
use crate::sensor::{Sensor, Value};

/// A connected inverter of a supported family.
pub enum Inverter {
    Et(Et),
    Es(Es),
    Dt(Dt),
}

impl Inverter {
    /// Create an unconnected client for `family`. Returns `None` only for a family with no client.
    pub fn new(family: Family, host: &str, port: u16, comm_addr: u8, timeout: Duration, retries: u32) -> Option<Self> {
        Some(match family {
            Family::Et => Inverter::Et(Et::new(host, port, comm_addr, timeout, retries)),
            Family::Es => Inverter::Es(Es::new(host, port, comm_addr, timeout, retries)),
            Family::Dt => Inverter::Dt(Dt::new(host, port, comm_addr, timeout, retries)),
        })
    }

    pub fn family(&self) -> Family {
        match self {
            Inverter::Et(_) => Family::Et,
            Inverter::Es(_) => Family::Es,
            Inverter::Dt(_) => Family::Dt,
        }
    }

    /// Device information. Populated by `read_device_info`, which `connect` calls.
    pub fn device_info(&self) -> &DeviceInfo {
        match self {
            Inverter::Et(et) => et.device_info(),
            Inverter::Es(es) => es.device_info(),
            Inverter::Dt(dt) => dt.device_info(),
        }
    }

    /// Every sensor definition this client can read, runtime, battery and meter.
    pub fn sensors(&self) -> Vec<&Sensor> {
        match self {
            Inverter::Et(et) => et
                .sensors()
                .iter()
                .chain(et.battery_sensors())
                .chain(et.battery2_sensors())
                .chain(et.battery2_extended_sensors())
                .chain(et.meter_sensors())
                .chain(et.mppt_sensors())
                .collect(),
            Inverter::Es(es) => es.sensors().iter().collect(),
            Inverter::Dt(dt) => dt.all_sensors(),
        }
    }

    /// Requests in a row that got no valid reply. Reset by the next successful request.
    pub fn consecutive_failures(&self) -> u32 {
        match self {
            Inverter::Et(et) => et.consecutive_failures(),
            Inverter::Es(es) => es.consecutive_failures(),
            Inverter::Dt(dt) => dt.consecutive_failures(),
        }
    }

    /// Settings this inverter exposes.
    pub fn settings(&self) -> Vec<&Sensor> {
        match self {
            Inverter::Et(et) => et.settings().iter().collect(),
            Inverter::Es(es) => es.settings().iter().collect(),
            Inverter::Dt(dt) => dt.settings().iter().collect(),
        }
    }

    /// Read one setting by id (Python `read_setting`). `modbusN` reads a raw register.
    pub fn read_setting(&mut self, id: &str) -> Result<Value> {
        match self {
            Inverter::Et(et) => et.read_setting(id),
            Inverter::Es(es) => es.read_setting(id),
            Inverter::Dt(dt) => dt.read_setting(id),
        }
    }

    /// Read every setting (Python `read_settings_data`). Failed settings read as `null`.
    pub fn read_settings_data(&mut self) -> Result<RuntimeData> {
        match self {
            Inverter::Et(et) => et.read_settings_data(),
            Inverter::Es(es) => es.read_settings_data(),
            Inverter::Dt(dt) => dt.read_settings_data(),
        }
    }

    /// Write one setting by id (Python `write_setting`). This changes the inverter's configuration.
    /// ES inverters are read-only in this crate for now.
    pub fn write_setting(&mut self, id: &str, value: &Value) -> Result<()> {
        match self {
            Inverter::Et(et) => et.write_setting(id, value),
            Inverter::Dt(dt) => dt.write_setting(id, value),
            Inverter::Es(es) => es.write_setting(id, value),
        }
    }

    /// Read one sensor by id (Python `read_sensor`). `modbusN` reads a raw register.
    pub fn read_sensor(&mut self, id: &str) -> Result<Value> {
        match self {
            Inverter::Et(et) => et.read_sensor(id),
            Inverter::Es(es) => es.read_sensor(id),
            Inverter::Dt(dt) => dt.read_sensor(id),
        }
    }

    /// Read the runtime sensors (and battery and meter sensors where the family has them).
    pub fn read_runtime_data(&mut self) -> Result<RuntimeData> {
        match self {
            Inverter::Et(et) => et.read_runtime_data(),
            Inverter::Es(es) => es.read_runtime_data(),
            Inverter::Dt(dt) => dt.read_runtime_data(),
        }
    }
}

/// Identification read from the inverter. Fields a family does not report keep their defaults.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceInfo {
    pub modbus_version: u16,
    pub rated_power: u16,
    /// 0: single phase, 1: three phase (4 wire), 2: three phase (3 wire).
    pub ac_output_type: u16,
    pub serial_number: String,
    pub model_name: String,
    pub dsp1_version: u16,
    pub dsp2_version: u16,
    pub dsp_svn_version: u16,
    pub arm_version: u16,
    pub arm_svn_version: u16,
    pub firmware: String,
    pub arm_firmware: String,
}

/// Sensor values from one read, in sensor definition order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuntimeData {
    entries: Vec<(&'static str, Value)>,
}

impl RuntimeData {
    /// Build from read entries. A repeated id keeps its first position and its last value,
    /// as Python's `dict.update` does (for example `meter_e_total_exp` in two meter blocks).
    pub fn new(entries: Vec<(&'static str, Value)>) -> Self {
        let mut out: Vec<(&'static str, Value)> = Vec::with_capacity(entries.len());
        for (id, value) in entries {
            match out.iter_mut().find(|(k, _)| *k == id) {
                Some(slot) => slot.1 = value,
                None => out.push((id, value)),
            }
        }
        Self { entries: out }
    }

    /// Value of the sensor called `id`, if it was read.
    pub fn get(&self, id: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(k, _)| *k == id)
            .map(|(_, v)| v)
    }

    /// All `(id, value)` pairs in order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.entries.iter().map(|(k, v)| (*k, v))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Read the registers of one sensor or setting, rounding an odd byte count up to whole registers
/// (Python `_read_sensor`). A rejected address is `Unsupported`; other rejections read as `Null`.
pub(crate) fn read_sensor_value(protocol: &mut InverterProtocol, sensor: &Sensor) -> Result<Value> {
    let count = (sensor.size as u16 + (sensor.size as u16 % 2)) / 2;
    let cmd = protocol.read_command(sensor.offset, count);
    match protocol.send(&cmd) {
        Ok(mut response) => Ok(sensor.read(&mut response)),
        Err(InverterError::RequestRejected(msg)) if msg == ILLEGAL_DATA_ADDRESS => {
            Err(InverterError::Unsupported(format!("unknown sensor or setting \"{}\"", sensor.id)))
        }
        Err(InverterError::RequestRejected(_)) => Ok(Value::Null),
        Err(e) => Err(e),
    }
}

/// Encode and write one setting (Python `_write_setting`). A one-byte setting first reads its
/// register so the other byte is kept.
pub(crate) fn write_sensor_value(protocol: &mut InverterProtocol, setting: &Sensor, value: &Value) -> Result<()> {
    let register = if setting.size == 1 {
        let cmd = protocol.read_command(setting.offset, 1);
        let response = protocol.send(&cmd)?;
        let data = response.response_data();
        Some(data.get(0..2).map(|b| b.to_vec()).ok_or_else(|| {
            InverterError::RequestFailed(format!("short register read for {}", setting.id))
        })?)
    } else {
        None
    };
    let raw = setting.encode(value, register.as_deref())?;
    if raw.len() == 2 {
        let cmd = protocol.write_command(setting.offset, u16::from_be_bytes([raw[0], raw[1]]));
        protocol.send(&cmd)?;
    } else {
        let cmd = protocol.write_multi_command(setting.offset, &raw);
        protocol.send(&cmd)?;
    }
    Ok(())
}

/// Read one holding register as a signed 16-bit value (Python `modbusN` ids).
pub(crate) fn read_register(protocol: &mut InverterProtocol, address: u16) -> Result<Value> {
    let cmd = protocol.read_command(address, 1);
    let mut response = protocol.send(&cmd)?;
    let bytes = response.read(2).to_vec();
    Ok(Value::Int(be_signed(&bytes)))
}

/// Write one holding register from an integer value in the 16-bit range (Python `modbusN` ids).
pub(crate) fn write_register(protocol: &mut InverterProtocol, address: u16, value: &Value) -> Result<()> {
    let number = match value.as_i64() {
        Some(n) if (-32768..=65535).contains(&n) => n,
        _ => return Err(InverterError::InvalidValue(format!("{value} is not a 16-bit register value"))),
    };
    let cmd = protocol.write_command(address, number as u16);
    protocol.send(&cmd)?;
    Ok(())
}

/// Read every sensor in `sensors` from `response`. Port of `Inverter._map_response`.
pub fn map_response(response: &mut ProtocolResponse, sensors: &[Sensor]) -> Vec<(&'static str, Value)> {
    sensors
        .iter()
        .map(|s| (s.id, s.read(response)))
        .collect()
}

/// Decode an identification string as the inverter encodes it.
///
/// Mirrors `Inverter._decode`: data with control bytes is treated as UTF-16BE,
/// plain ASCII is trimmed on the right, and anything else is shown as hex.
pub fn decode_text(data: &[u8]) -> String {
    // ASCII text followed only by NUL padding (as the inverter sends it) is plain ASCII.
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    if data[end..].iter().all(|&b| b == 0) && data[..end].iter().all(|&b| (32..128).contains(&b)) {
        return String::from_utf8_lossy(&data[..end]).trim_end().to_string();
    }
    if data.iter().any(|&b| b < 32) {
        let units: Vec<u16> = data
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units)
            .trim_end()
            .replace('\0', "");
    }
    if data.is_ascii() {
        return String::from_utf8_lossy(data).trim_end().to_string();
    }
    data.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_routes_each_family_to_its_client() {
        let timeout = Duration::from_secs(1);
        let es = Inverter::new(Family::Es, "192.0.2.1", 8899, 0, timeout, 3).unwrap();
        assert_eq!(es.family(), Family::Es);
        let et = Inverter::new(Family::Et, "192.0.2.1", 502, 0, timeout, 3).unwrap();
        assert_eq!(et.family(), Family::Et);
        let dt = Inverter::new(Family::Dt, "192.0.2.1", 8899, 0, timeout, 3).unwrap();
        assert_eq!(dt.family(), Family::Dt);
    }

    #[test]
    fn decodes_ascii_and_trims_padding() {
        assert_eq!(decode_text(b"ET1234567890   "), "ET1234567890");
    }

    #[test]
    fn decodes_utf16_when_control_bytes_present() {
        assert_eq!(decode_text(&[0x00, b'A', 0x00, b'B', 0x00, 0x00]), "AB");
    }

    #[test]
    fn nul_padded_ascii_is_not_utf16() {
        // Real reply from GoodWe ET inverter: model "GWGWGW" padded with NULs.
        assert_eq!(decode_text(b"GWGWGW\0\0\0\0"), "GWGWGW");
    }

    #[test]
    fn falls_back_to_hex_for_non_ascii() {
        assert_eq!(decode_text(&[0xC3, 0xA9]), "c3a9");
    }
}
