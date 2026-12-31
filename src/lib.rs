//! Rust port of the Python `goodwe` library: talks to GoodWe solar inverters
//! over the local network (UDP port 8899 or Modbus/TCP port 502).
//!
//! Port of <https://pypi.org/project/goodwe/> (MIT, Marcel Blijleven).
//!
//! # Example
//!
//! ```no_run
//! use std::time::Duration;
//! use goodwe::{connect, Value};
//!
//! let mut inverter = connect("192.168.1.14", 8899, 0, Duration::from_secs(1), 3)?;
//! let data = inverter.read_runtime_data()?;
//! if let Some(Value::Float(v)) = data.get("vpv1") {
//!     println!("PV1 voltage: {v} V");
//! }
//! # Ok::<(), goodwe::InverterError>(())
//! ```

pub mod et;
pub mod discovery;
pub mod eco;
pub mod dt;
pub mod dt_sensors;
pub mod es;
pub mod es_sensors;
pub mod et_sensors;
pub mod exceptions;
pub mod inverter;
pub mod model;
pub mod modes;
pub mod modbus;
pub mod protocol;
pub mod sensor;
pub mod tables;

pub use exceptions::{InverterError, Result};
pub use discovery::{connect, search_inverters, Family};
pub use inverter::Inverter;
pub use modes::{EmsMode, OperationMode, ScheduleType};
pub use dt::Dt;
pub use et::Et;
pub use inverter::RuntimeData;
pub use protocol::{InverterProtocol, ProtocolCommand, ProtocolResponse, Validator};
pub use sensor::{Codec, Kind, Sensor, Value};

/// Crate version. Kept identical to `Cargo.toml`, the `Version:` line in `README.md`
/// and the newest `CHANGELOG.md` heading.
pub const VERSION: &str = "0.3.6";

/// UDP port used by the inverter's Wi-Fi/LAN dongle (AA55 and Modbus-RTU over UDP).
pub const GOODWE_UDP_PORT: u16 = 8899;

/// Standard Modbus/TCP port (V2.0 LAN+WiFi dongle).
pub const GOODWE_TCP_PORT: u16 = 502;

#[cfg(test)]
mod tests {
    use super::VERSION;

    /// The version must match in every place it is written: Cargo.toml, the README
    /// `Version:` line, the constant above and the newest CHANGELOG heading.
    #[test]
    fn version_is_consistent_across_files() {
        let cargo = include_str!("../Cargo.toml");
        let readme = include_str!("../README.md");
        let changelog = include_str!("../CHANGELOG.md");
        assert!(cargo.contains(&format!("version = \"{VERSION}\"")), "Cargo.toml");
        assert!(readme.contains(&format!("Version: {VERSION}")), "README.md");
        assert!(changelog.contains(&format!("## [{VERSION}] - ")), "CHANGELOG.md");
        // The release tag is `v` plus the version (see gwine-release.sh), and the README's git
        // examples pin to it.
        let tag = format!("v{VERSION}");
        assert!(readme.contains(&format!("tag = \"{tag}\"")), "README.md git tag");
        assert!(readme.contains(&format!("--tag {tag}")), "README.md cargo add tag");
    }
}
