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
pub const VERSION: &str = "0.3.7";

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

    /// Recursively list the files under `dir`, skipping build output and version control.
    fn repo_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if name != "target" && name != ".git" {
                    repo_files(&path, out);
                }
            } else {
                out.push(path);
            }
        }
    }

    /// Credential-looking file names that must never be in the repo.
    const CREDENTIAL_FILE_NAMES: &[&str] = &[".env", "id_rsa", "id_ed25519", ".netrc", "credentials.json", ".npmrc", ".pypirc"];
    const CREDENTIAL_FILE_SUFFIXES: &[&str] = &[".pem", ".key", ".p12", ".pfx", ".keystore", ".kdbx"];

    /// The first credential-like pattern in `text`, as a short description. The needles are built at
    /// run time so that this file does not match itself.
    fn credential_in(text: &str) -> Option<&'static str> {
        let private_key = ["PRIVATE", " KEY-----"].concat();
        if text.contains(&private_key) {
            return Some("private key block");
        }
        let github = [["gh", "p_"], ["gh", "o_"], ["gh", "u_"], ["gh", "s_"], ["gh", "r_"], ["github", "_pat_"]];
        if github.iter().any(|p| text.contains(&p.concat())) {
            return Some("GitHub token");
        }
        if text.contains(&["xox", "b-"].concat()) || text.contains(&["xox", "p-"].concat()) {
            return Some("Slack token");
        }
        // AWS access key id: "AKIA" followed by 16 upper-case letters or digits.
        let aws = ["AK", "IA"].concat();
        for (i, _) in text.match_indices(&aws) {
            let tail = &text[i + 4..];
            if tail.len() >= 16 && tail[..16].bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
                return Some("AWS access key id");
            }
        }
        // A password, secret, API key or token assigned a quoted literal of 8 or more characters.
        let keywords = ["password", "passwd", "secret", "api_key", "apikey", "api-key", "access_token", "auth_token"];
        let lower = text.to_ascii_lowercase();
        for keyword in keywords {
            for (i, _) in lower.match_indices(keyword) {
                let rest = lower[i + keyword.len()..].trim_start();
                let Some(rest) = rest.strip_prefix(['=', ':']) else { continue };
                let Some(rest) = rest.trim_start().strip_prefix(['"', '\'']) else { continue };
                let value: String = rest.chars().take_while(|c| *c != '"' && *c != '\'' && *c != '\n').collect();
                if value.len() >= 8 && !value.contains(' ') {
                    return Some("quoted password, secret or key");
                }
            }
        }
        None
    }

    /// No private keys, tokens, passwords or credential files in the repo. Checked on every
    /// file outside `target/` and `.git/`, including ignored ones.
    #[test]
    fn no_credentials_in_the_repo() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        repo_files(root, &mut files);
        assert!(!files.is_empty(), "no files found under {}", root.display());
        let mut problems = Vec::new();
        for path in &files {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let credential_name = CREDENTIAL_FILE_NAMES.contains(&name)
                || name.starts_with(".env.")
                || CREDENTIAL_FILE_SUFFIXES.iter().any(|s| name.ends_with(s));
            if credential_name {
                problems.push(format!("{}: credential file name", path.display()));
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else { continue };
            if bytes.contains(&0) {
                continue; // binary file
            }
            if let Some(kind) = credential_in(&String::from_utf8_lossy(&bytes)) {
                problems.push(format!("{}: {kind}", path.display()));
            }
        }
        assert!(problems.is_empty(), "credentials found:\n{}", problems.join("\n"));
    }

    /// Parse `MAJOR.MINOR.PATCH`, where every part is a plain number from 0 to 9.
    fn parse_version(text: &str) -> (u32, u32, u32) {
        let parts: Vec<&str> = text.split('.').collect();
        assert_eq!(parts.len(), 3, "{text} must have three parts");
        let mut numbers = [0u32; 3];
        for (i, part) in parts.iter().enumerate() {
            assert!(!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()), "{text}: not a number");
            assert!(part.len() == 1 || !part.starts_with('0'), "{text}: leading zero");
            numbers[i] = part.parse().unwrap();
            assert!(numbers[i] <= 9, "{text}: no part may exceed 9");
        }
        (numbers[0], numbers[1], numbers[2])
    }

    /// The version after `v` under the rule: a patch rolls into the minor past 9, and a minor
    /// rolls into the major past 9.
    fn next_version((major, minor, patch): (u32, u32, u32)) -> (u32, u32, u32) {
        if patch < 9 {
            (major, minor, patch + 1)
        } else if minor < 9 {
            (major, minor + 1, 0)
        } else {
            (major + 1, 0, 0)
        }
    }

    #[test]
    fn version_follows_the_numbering_rule() {
        parse_version(VERSION);
    }

    /// Every versioned CHANGELOG heading is valid, and each release is exactly one step after the
    /// previous one (newest first).
    #[test]
    fn changelog_versions_step_by_one_under_the_rule() {
        let changelog = include_str!("../CHANGELOG.md");
        let versions: Vec<(u32, u32, u32)> = changelog
            .lines()
            .filter_map(|line| line.strip_prefix("## ["))
            .filter_map(|rest| rest.split(']').next())
            .filter(|v| *v != "Unreleased")
            .map(parse_version)
            .collect();
        assert!(!versions.is_empty(), "no versioned headings in CHANGELOG.md");
        assert_eq!(versions[0], parse_version(VERSION), "newest heading must be the crate version");
        for pair in versions.windows(2) {
            let (newer, older) = (pair[0], pair[1]);
            assert_eq!(
                next_version(older),
                newer,
                "{:?} should be followed by {:?}",
                older,
                next_version(older)
            );
        }
    }
}
