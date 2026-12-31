//! DT/MS/D-NS/XS family support (grid-only inverters, and GE's GEP PSB/PSC).
//! Port of goodwe/dt.py: device info, running data, the meter block, settings and the
//! export-limit operations. Other operation modes are reported as unsupported, as in Python.

use std::time::Duration;

use crate::dt_sensors::{
    meter_sensors, running_sensors, settings_sensors, settings_single_phase_sensors,
    settings_three_phase_sensors,
};
use crate::exceptions::{InverterError, Result};
use crate::inverter::{
    decode_text, map_response, read_register, read_sensor_value, write_register, write_sensor_value,
    DeviceInfo, RuntimeData,
};
use crate::model;
use crate::protocol::{InverterProtocol, ProtocolResponse, Transport};
use crate::sensor::{read_u_at, Sensor, Value};

/// Default Modbus address of DT inverters (Python uses 0x7F, not 0xF7).
pub const DEFAULT_COMM_ADDR: u8 = 0x7F;

const READ_DEVICE_INFO: (u16, u16) = (0x7531, 0x28);
const READ_METER_VERSION_INFO: (u16, u16) = (0x756F, 0x14);
const READ_DEVICE_MODEL: (u16, u16) = (0x9CED, 0x08);
const READ_RUNNING_DATA: (u16, u16) = (0x7594, 0x49);
const READ_METER_DATA: (u16, u16) = (0x75F3, 0x0F);

/// A DT family inverter reached over Modbus.
#[derive(Debug)]
pub struct Dt {
    protocol: InverterProtocol,
    info: DeviceInfo,
    meter_software_version: Option<u16>,
    meter_serial_number: String,
    sensors: Vec<Sensor>,
    meter: Vec<Sensor>,
    settings: Vec<Sensor>,
    has_meter: bool,
}

impl Dt {
    /// Create a DT client. A `comm_addr` of 0 selects the default address `0x7F`.
    pub fn new(host: impl Into<String>, port: u16, comm_addr: u8, timeout: Duration, retries: u32) -> Self {
        let addr = if comm_addr == 0 { DEFAULT_COMM_ADDR } else { comm_addr };
        Self {
            protocol: InverterProtocol::new(host, port, addr, timeout, retries),
            info: DeviceInfo::default(),
            meter_software_version: None,
            meter_serial_number: String::new(),
            sensors: running_sensors(),
            meter: meter_sensors(),
            settings: settings_sensors(),
            has_meter: true,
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

    /// Requests in a row that got no valid reply.
    pub fn consecutive_failures(&self) -> u32 {
        self.protocol.consecutive_failures()
    }

    /// Device information. Only populated after [`Dt::read_device_info`].
    pub fn device_info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Software version of the attached meter, if one answered.
    pub fn meter_software_version(&self) -> Option<u16> {
        self.meter_software_version
    }

    /// Serial number of the attached meter, if one answered.
    pub fn meter_serial_number(&self) -> &str {
        &self.meter_serial_number
    }

    /// Running-data sensors that apply to this inverter (valid after [`Dt::read_device_info`]).
    pub fn sensors(&self) -> &[Sensor] {
        &self.sensors
    }

    /// Meter sensors. They are read only while the inverter answers the meter block.
    pub fn meter_sensors(&self) -> &[Sensor] {
        &self.meter
    }

    /// Whether the meter block is still being read (it is switched off after a rejection).
    pub fn has_meter(&self) -> bool {
        self.has_meter
    }

    /// Settings this inverter exposes, including the single- or three-phase export limit.
    pub fn settings(&self) -> &[Sensor] {
        &self.settings
    }

    /// Every sensor read by [`Dt::read_runtime_data`]: running data, then meter data if enabled.
    pub fn all_sensors(&self) -> Vec<&Sensor> {
        let mut all: Vec<&Sensor> = self.sensors.iter().collect();
        if self.has_meter {
            all.extend(self.meter.iter());
        }
        all
    }

    /// Read the device information and tailor the sensor and settings lists to the model.
    pub fn read_device_info(&mut self) -> Result<()> {
        let cmd = self.protocol.read_command(READ_DEVICE_INFO.0, READ_DEVICE_INFO.1);
        let response = self.protocol.send(&cmd)?;
        let d = response.response_data().to_vec();

        let mut info = DeviceInfo {
            serial_number: decode_text(slice(&d, 6, 22)),
            dsp1_version: u16_at(&d, 66),
            dsp2_version: u16_at(&d, 68),
            arm_version: u16_at(&d, 70),
            dsp_svn_version: u16_at(&d, 72),
            arm_svn_version: u16_at(&d, 74),
            ..DeviceInfo::default()
        };
        info.firmware = format!("{}.{}.{:02x}", info.dsp1_version, info.dsp2_version, info.arm_version);

        // The model name is plain ASCII here, with trailing whitespace removed (Python `rstrip()`,
        // which leaves NUL bytes in place). Otherwise read it from its own block.
        let model_bytes = slice(&d, 22, 32);
        if model_bytes.is_ascii() {
            info.model_name = String::from_utf8_lossy(model_bytes).trim_end().to_string();
        } else {
            match self.read_model_block() {
                Ok(name) => info.model_name = name,
                Err(InverterError::Io(e)) => return Err(InverterError::Io(e)),
                Err(_) => {} // no model name from the inverter
            }
        }
        self.info = info;

        let serial = self.info.serial_number.clone();
        if model::is_single_phase(&serial) {
            self.sensors.retain(single_phase_only);
            merge_settings(&mut self.settings, settings_single_phase_sensors());
        } else {
            merge_settings(&mut self.settings, settings_three_phase_sensors());
        }

        if model::is_4_mppt(&serial) {
            // Four MPPTs: keep every PV input.
        } else if model::is_3_mppt(&serial) {
            self.sensors.retain(|s| !s.id.contains("pv4"));
        } else {
            self.sensors.retain(|s| !s.id.contains("pv4") && !s.id.contains("pv3"));
        }

        // The meter version block is optional: any inverter error just leaves it unset.
        let cmd = self.protocol.read_command(READ_METER_VERSION_INFO.0, READ_METER_VERSION_INFO.1);
        match self.protocol.send(&cmd) {
            Ok(response) => {
                let d = response.response_data().to_vec();
                self.meter_software_version = Some(u16_at(&d, 0));
                self.meter_serial_number = decode_text(slice(&d, 24, 38));
            }
            Err(InverterError::Io(e)) => return Err(InverterError::Io(e)),
            Err(_) => {}
        }
        Ok(())
    }

    /// Read the model name from its own block (Python fallback), as text up to the first NUL.
    fn read_model_block(&mut self) -> Result<String> {
        let cmd = self.protocol.read_command(READ_DEVICE_MODEL.0, READ_DEVICE_MODEL.1);
        let response = self.protocol.send(&cmd)?;
        let d = response.response_data();
        let bytes = slice(d, 0, 16);
        if !bytes.is_ascii() {
            return Err(InverterError::Unsupported("model name is not ASCII".into()));
        }
        Ok(String::from_utf8_lossy(bytes).trim_end_matches('\0').trim().to_string())
    }

    /// Read the running data, plus the meter block while the inverter supports it. House
    /// consumption is the absolute difference between PV power and meter power, as in Python.
    pub fn read_runtime_data(&mut self) -> Result<RuntimeData> {
        let cmd = self.protocol.read_command(READ_RUNNING_DATA.0, READ_RUNNING_DATA.1);
        let mut response = self.protocol.send(&cmd)?;
        let mut entries = map_response(&mut response, &self.sensors);

        if self.has_meter {
            let cmd = self.protocol.read_command(READ_METER_DATA.0, READ_METER_DATA.1);
            match self.protocol.send(&cmd) {
                Ok(mut response) => {
                    entries.extend(map_response(&mut response, &self.meter));
                    let number = |id: &str| match entries.iter().find(|(k, _)| *k == id).map(|(_, v)| v) {
                        Some(Value::Int(n)) => *n,
                        _ => 0,
                    };
                    let house = (number("ppv") - number("meter_active_power")).abs();
                    entries.push(("house_consumption", Value::Int(house)));
                }
                Err(InverterError::RequestRejected(_)) | Err(InverterError::RequestFailed(_)) => {
                    self.has_meter = false;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(RuntimeData::new(entries))
    }

    /// Read one sensor by id, or a raw register with `modbusN` (Python `read_sensor`).
    pub fn read_sensor(&mut self, id: &str) -> Result<Value> {
        let found = self.all_sensors().into_iter().find(|s| s.id == id).cloned();
        if let Some(sensor) = found {
            if sensor.size == 0 {
                // Calculated sensors have no registers of their own: read them from the running data.
                let data = self.read_runtime_data()?;
                return Ok(data.get(id).cloned().unwrap_or(Value::Null));
            }
            return read_sensor_value(&mut self.protocol, &sensor);
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return read_register(&mut self.protocol, address);
        }
        Err(InverterError::Unsupported(format!("unknown sensor \"{id}\"")))
    }

    /// Read one setting by id, or a raw register with `modbusN`. A setting the inverter rejects
    /// is removed from the list (Python `read_setting`).
    pub fn read_setting(&mut self, id: &str) -> Result<Value> {
        let found = self.settings.iter().find(|s| s.id == id).cloned();
        if let Some(setting) = found {
            return match read_sensor_value(&mut self.protocol, &setting) {
                Err(InverterError::Unsupported(msg)) => {
                    self.settings.retain(|s| s.id != id);
                    Err(InverterError::Unsupported(msg))
                }
                other => other,
            };
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return read_register(&mut self.protocol, address);
        }
        Err(InverterError::Unsupported(format!("unknown setting \"{id}\"")))
    }

    /// Read every setting. As in Python, the first rejected setting ends the call with an error.
    pub fn read_settings_data(&mut self) -> Result<RuntimeData> {
        let ids: Vec<&'static str> = self.settings.iter().map(|s| s.id).collect();
        let mut entries = Vec::with_capacity(ids.len());
        for id in ids {
            entries.push((id, self.read_setting(id)?));
        }
        Ok(RuntimeData::new(entries))
    }

    /// Write one setting by id, or a raw register with `modbusN` (Python `write_setting`).
    /// This changes the inverter's configuration.
    pub fn write_setting(&mut self, id: &str, value: &Value) -> Result<()> {
        let found = self.settings.iter().find(|s| s.id == id).cloned();
        if let Some(setting) = found {
            return write_sensor_value(&mut self.protocol, &setting, value);
        }
        if let Some(address) = id.strip_prefix("modbus").and_then(|a| a.parse::<u16>().ok()) {
            return write_register(&mut self.protocol, address, value);
        }
        Err(InverterError::Unsupported(format!("unknown setting \"{id}\"")))
    }

    /// Current export limit (Python `get_grid_export_limit`): a percentage on three-phase
    /// models and watts on single-phase models.
    pub fn get_grid_export_limit(&mut self) -> Result<Value> {
        self.read_setting("grid_export_limit")
    }

    /// Set the export limit (Python `set_grid_export_limit`). Negative values are ignored
    /// without an error, as in the Python library.
    pub fn set_grid_export_limit(&mut self, export_limit: i64) -> Result<()> {
        if export_limit >= 0 {
            self.write_setting("grid_export_limit", &Value::Int(export_limit))?;
        }
        Ok(())
    }

    /// DT inverters have no operation modes through this API (Python `get_operation_modes` is empty).
    pub fn operation_modes(&self) -> &'static [crate::modes::OperationMode] {
        &[]
    }

    /// Operation modes are not supported on DT inverters.
    pub fn get_operation_mode(&self) -> Result<crate::modes::OperationMode> {
        Err(InverterError::Unsupported("Operation not supported.".into()))
    }

    /// Operation modes are not supported on DT inverters.
    pub fn set_operation_mode(&self) -> Result<()> {
        Err(InverterError::Unsupported("Operation not supported.".into()))
    }

    /// EMS modes are not supported on DT inverters.
    pub fn get_ems_mode(&self) -> Result<crate::modes::EmsMode> {
        Err(InverterError::Unsupported("Operation not supported.".into()))
    }

    /// EMS modes are not supported on DT inverters.
    pub fn set_ems_mode(&self) -> Result<()> {
        Err(InverterError::Unsupported("Operation not supported.".into()))
    }

    /// Battery depth of discharge: DT inverters have no batteries.
    pub fn get_ongrid_battery_dod(&self) -> Result<i64> {
        Err(InverterError::Unsupported("Operation not supported, inverter has no batteries.".into()))
    }

    /// Battery depth of discharge: DT inverters have no batteries.
    pub fn set_ongrid_battery_dod(&self) -> Result<()> {
        Err(InverterError::Unsupported("Operation not supported, inverter has no batteries.".into()))
    }
}

/// Keep the sensors that are not phase 2 or 3 (ids ending in 2 or 3, except PV strings).
fn single_phase_only(s: &Sensor) -> bool {
    !((s.id.ends_with('2') || s.id.ends_with('3')) && !s.id.contains("pv"))
}

/// Add settings to the list. A setting with the same id replaces the old one in place, as a
/// Python dict update does.
fn merge_settings(list: &mut Vec<Sensor>, extra: Vec<Sensor>) {
    for setting in extra {
        match list.iter_mut().find(|s| s.id == setting.id) {
            Some(slot) => *slot = setting,
            None => list.push(setting),
        }
    }
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    crate::protocol::be_unsigned(slice(data, offset, offset + 2)) as u16
}

fn slice(data: &[u8], start: usize, end: usize) -> &[u8] {
    let end = end.min(data.len());
    let start = start.min(end);
    &data[start..end]
}

/// Voltage in volts from a 2-byte register (0xFFFF reads as 0), as Python `read_voltage`.
fn volt(d: &mut ProtocolResponse, address: u16) -> f64 {
    read_u_at(d, address, 2, 0xFFFF) as f64 / 10.0
}

/// Current in amps from a 2-byte register (0xFFFF reads as 0), as Python `read_current`.
fn amp(d: &mut ProtocolResponse, address: u16) -> f64 {
    read_u_at(d, address, 2, 0xFFFF) as f64 / 10.0
}

/// `round(voltage * current)` as an integer, rounding half to even as Python does.
fn power(d: &mut ProtocolResponse, volt_addr: u16, amp_addr: u16) -> i64 {
    (volt(d, volt_addr) * amp(d, amp_addr)).round_ties_even() as i64
}

pub fn dt_ppv1(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30103, 30104))
}

pub fn dt_ppv2(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30105, 30106))
}

pub fn dt_ppv3(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30107, 30108))
}

pub fn dt_ppv4(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30109, 30110))
}

/// Total PV power: the four PV inputs added together.
pub fn dt_ppv(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30103, 30104) + power(d, 30105, 30106) + power(d, 30107, 30108) + power(d, 30109, 30110))
}

pub fn dt_pgrid1(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30118, 30121))
}

pub fn dt_pgrid2(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30119, 30122))
}

pub fn dt_pgrid3(d: &mut ProtocolResponse) -> Value {
    Value::Int(power(d, 30120, 30123))
}

/// House consumption needs the meter block, so [`Dt::read_runtime_data`] fills it in.
pub fn dt_house_consumption(_d: &mut ProtocolResponse) -> Value {
    Value::Null
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modbus::modbus_checksum;
    use std::net::UdpSocket;
    use std::sync::{Arc, Mutex};

    type Writes = Arc<Mutex<Vec<(u16, u16)>>>;

    fn rtu_reply(addr: u8, cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut reply = vec![0xAA, 0x55, addr, cmd, payload.len() as u8];
        reply.extend_from_slice(payload);
        let crc = modbus_checksum(&reply[2..]);
        reply.push((crc & 0xFF) as u8);
        reply.push((crc >> 8) as u8);
        reply
    }

    fn rtu_exception(addr: u8, cmd: u8, code: u8) -> Vec<u8> {
        let mut reply = vec![0xAA, 0x55, addr, cmd | 0x80, code];
        let crc = modbus_checksum(&reply[2..]);
        reply.push((crc & 0xFF) as u8);
        reply.push((crc >> 8) as u8);
        reply
    }

    fn set_reg(block: &mut [u8], base: u16, addr: u16, value: u16) {
        let i = (addr - base) as usize * 2;
        block[i..i + 2].copy_from_slice(&value.to_be_bytes());
    }

    /// Fake DT inverter on loopback. Serves device info, running data, meter data (unless
    /// `meter` is false), the meter info block, and the extra `(offset, count, payload)` blocks.
    /// Records every write as `(register, value)`. Other blocks are ILLEGAL DATA ADDRESS.
    fn spawn_fake_dt(serial: &str, meter: bool, extra: Vec<(u16, u16, Vec<u8>)>, writes: Writes) -> u16 {
        let mut device = vec![0u8; 80];
        device[6..6 + serial.len()].copy_from_slice(serial.as_bytes());
        device[22..32].copy_from_slice(b"GW10K-DT  ");
        device[66..68].copy_from_slice(&2u16.to_be_bytes()); // dsp1
        device[68..70].copy_from_slice(&3u16.to_be_bytes()); // dsp2
        device[70..72].copy_from_slice(&26u16.to_be_bytes()); // arm 0x1a

        let mut meter_info = vec![0u8; 40];
        meter_info[0..2].copy_from_slice(&7u16.to_be_bytes());
        meter_info[24..30].copy_from_slice(b"METER1");

        let mut running = vec![0u8; 146];
        set_reg(&mut running, 30100, 30103, 3000); // vpv1 = 300.0 V
        set_reg(&mut running, 30100, 30104, 25); // ipv1 = 2.5 A
        set_reg(&mut running, 30100, 30118, 2300); // vgrid1 = 230.0 V
        set_reg(&mut running, 30100, 30121, 50); // igrid1 = 5.0 A

        let mut meter_block = vec![0u8; 30];
        meter_block[0..4].copy_from_slice(&(-500i32).to_be_bytes()); // meter active power -500 W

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
                let reply = if cmd == 0x06 {
                    let register = offset;
                    let value = count;
                    writes.lock().unwrap().push((register, value));
                    let mut echo = vec![0xAA, 0x55, addr, cmd];
                    echo.extend_from_slice(&buf[2..6]);
                    let crc = modbus_checksum(&echo[2..]);
                    echo.push((crc & 0xFF) as u8);
                    echo.push((crc >> 8) as u8);
                    echo
                } else if let Some((_, _, payload)) = extra.iter().find(|(o, c, _)| *o == offset && *c == count) {
                    rtu_reply(addr, cmd, payload)
                } else {
                    match (offset, count) {
                        (0x7531, 0x28) => rtu_reply(addr, cmd, &device),
                        (0x756F, 0x14) => rtu_reply(addr, cmd, &meter_info),
                        (0x7594, 0x49) => rtu_reply(addr, cmd, &running),
                        (0x75F3, 0x0F) if meter => rtu_reply(addr, cmd, &meter_block),
                        _ => rtu_exception(addr, cmd, 2),
                    }
                };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    fn client(port: u16) -> Dt {
        Dt::new("127.0.0.1", port, 0, Duration::from_millis(500), 1).with_transport(Transport::Udp)
    }

    fn writes() -> Writes {
        Arc::new(Mutex::new(Vec::new()))
    }

    #[test]
    fn reads_device_info_and_meter_info() {
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", true, vec![], writes()));
        dt.read_device_info().unwrap();
        let info = dt.device_info();
        assert_eq!(info.serial_number, "DTU1234567890ABC");
        assert_eq!(info.model_name, "GW10K-DT");
        assert_eq!(info.firmware, "2.3.1a");
        assert_eq!(dt.meter_software_version(), Some(7));
        assert_eq!(dt.meter_serial_number(), "METER1");
    }

    #[test]
    fn reads_running_data_with_calculated_power_and_house_consumption() {
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", true, vec![], writes()));
        dt.read_device_info().unwrap();
        let data = dt.read_runtime_data().unwrap();
        assert_eq!(data.get("vpv1"), Some(&Value::Float(300.0)));
        assert_eq!(data.get("ppv1"), Some(&Value::Int(750)));
        assert_eq!(data.get("ppv"), Some(&Value::Int(750)));
        assert_eq!(data.get("pgrid1"), Some(&Value::Int(1150)));
        assert_eq!(data.get("meter_active_power"), Some(&Value::Int(-500)));
        // |750 - (-500)|
        assert_eq!(data.get("house_consumption"), Some(&Value::Int(1250)));
    }

    #[test]
    fn a_rejected_meter_block_switches_the_meter_off() {
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", false, vec![], writes()));
        dt.read_device_info().unwrap();
        let data = dt.read_runtime_data().unwrap();
        assert!(!dt.has_meter());
        assert_eq!(data.get("house_consumption"), None);
        assert!(!dt.all_sensors().iter().any(|s| s.id == "meter_active_power"));
        // Once off, the meter block is not tried again and the running data still reads.
        assert_eq!(dt.read_runtime_data().unwrap().get("vpv1"), Some(&Value::Float(300.0)));
    }

    #[test]
    fn single_phase_models_drop_phase_two_and_three_sensors_and_use_the_watt_limit() {
        let extra = vec![(40328, 2, vec![0, 0, 0, 0])];
        let mut dt = client(spawn_fake_dt("ESN1234567890ABC", true, extra, writes()));
        dt.read_device_info().unwrap();
        assert!(!dt.sensors().iter().any(|s| s.id == "vgrid2"));
        assert!(dt.sensors().iter().any(|s| s.id == "vgrid1"));
        let limit = dt.settings().iter().find(|s| s.id == "grid_export_limit").unwrap();
        assert_eq!(limit.offset, 40328);
        assert_eq!(limit.size, 4);
    }

    #[test]
    fn three_phase_models_drop_the_pv3_and_pv4_inputs_without_four_mppts() {
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", true, vec![], writes()));
        dt.read_device_info().unwrap();
        assert!(dt.sensors().iter().any(|s| s.id == "vpv2"));
        assert!(!dt.sensors().iter().any(|s| s.id == "vpv3" || s.id == "vpv4"));
    }

    #[test]
    fn export_limit_reads_and_writes_the_three_phase_register() {
        let recorded = writes();
        let extra = vec![(40336, 1, vec![0x00, 0x2A])]; // grid_export_limit = 42 %
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", true, extra, recorded.clone()));
        dt.read_device_info().unwrap();
        assert_eq!(dt.get_grid_export_limit().unwrap(), Value::Int(42));
        dt.set_grid_export_limit(40).unwrap();
        // A negative limit is ignored without error, as in Python.
        dt.set_grid_export_limit(-5).unwrap();
        assert_eq!(*recorded.lock().unwrap(), vec![(40336, 40)]);
    }

    #[test]
    fn sensors_and_raw_registers_read_by_id() {
        let extra = vec![(30103, 1, vec![0x0B, 0xB8])]; // vpv1 = 300.0 V, also the raw register 30103
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", true, extra, writes()));
        dt.read_device_info().unwrap();
        assert_eq!(dt.read_sensor("ppv1").unwrap(), Value::Int(750));
        assert_eq!(dt.read_sensor("vpv1").unwrap(), Value::Float(300.0));
        assert_eq!(dt.read_sensor("modbus30103").unwrap(), Value::Int(3000));
        assert!(matches!(dt.read_sensor("no_such_sensor"), Err(InverterError::Unsupported(_))));
    }

    #[test]
    fn operations_other_than_the_export_limit_are_unsupported() {
        let dt = client(spawn_fake_dt("DTU1234567890ABC", true, vec![], writes()));
        assert!(dt.operation_modes().is_empty());
        assert!(matches!(dt.get_operation_mode(), Err(InverterError::Unsupported(_))));
        assert!(matches!(dt.get_ongrid_battery_dod(), Err(InverterError::Unsupported(_))));
    }

    #[test]
    fn read_settings_data_fails_on_the_first_rejected_setting_as_python_does() {
        let mut dt = client(spawn_fake_dt("DTU1234567890ABC", true, vec![], writes()));
        dt.read_device_info().unwrap();
        assert!(matches!(dt.read_settings_data(), Err(InverterError::Unsupported(_))));
    }

    #[test]
    fn dt_defaults_to_comm_address_7f() {
        assert_eq!(Dt::new("h", 8899, 0, Duration::from_secs(1), 0).protocol.comm_addr, 0x7F);
    }
}
