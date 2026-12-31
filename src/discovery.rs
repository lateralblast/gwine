//! Finding inverters on the network. Port of `discover()`, `connect()` and
//! `search_inverters()` in goodwe/__init__.py.

use std::net::UdpSocket;
use std::time::Duration;

use crate::inverter::Inverter;
use crate::exceptions::{InverterError, Result};
use crate::inverter::decode_text;
use crate::model::{DT_MODEL_TAGS, ES_MODEL_TAGS, ET_MODEL_TAGS};
use crate::protocol::{InverterProtocol, ProtocolCommand, Transport};
use crate::GOODWE_UDP_PORT;

/// Broadcast port and payload used by the Wi-Fi dongle's discovery protocol.
pub const SEARCH_PORT: u16 = 48899;
pub const SEARCH_PAYLOAD: &[u8] = b"WIFIKIT-214028-READ";

/// Inverter family, as detected from the serial number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// ET/EH/BT/BH and GE GEH (supported).
    Et,
    /// ES/EM/BP (not yet ported).
    Es,
    /// DT/MS/D-NS/XS and GE GEP (not yet ported).
    Dt,
}

/// Result of the AA55 identification probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub family: Family,
    pub model_name: String,
    pub serial_number: String,
}

/// Send the AA55 discovery command (`01 02 00`) and read the model and serial number.
///
/// AA55 is only spoken over UDP, so this always uses UDP regardless of `port`.
pub fn probe(host: &str, port: u16, timeout: Duration, retries: u32) -> Result<Probe> {
    let mut proto = InverterProtocol::new(host, port, 0, timeout, retries).with_transport(Transport::Udp);
    let command = ProtocolCommand::aa55(&[0x01, 0x02, 0x00], Some(0x0182), 0);
    let response = proto.send(&command)?;
    let data = response.response_data();
    if data.len() < 47 {
        return Err(InverterError::RequestFailed(format!(
            "discovery reply too short: {} bytes",
            data.len()
        )));
    }
    let model_name = decode_text(&data[5..15]);
    let serial_number = decode_text(&data[31..47]);
    let family = family_of(&serial_number).ok_or_else(|| {
        InverterError::RequestFailed(format!("unknown inverter model {model_name} (S/N {serial_number})"))
    })?;
    Ok(Probe {
        family,
        model_name,
        serial_number,
    })
}

/// Family for a serial number. ET tags are checked first, then ES, then DT.
pub fn family_of(serial: &str) -> Option<Family> {
    if ET_MODEL_TAGS.iter().any(|t| serial.contains(t)) {
        Some(Family::Et)
    } else if ES_MODEL_TAGS.iter().any(|t| serial.contains(t)) {
        Some(Family::Es)
    } else if DT_MODEL_TAGS.iter().any(|t| serial.contains(t)) {
        Some(Family::Dt)
    } else {
        None
    }
}

/// Connect to the inverter at `host` and return a client for its family.
///
/// On the standard UDP port the AA55 probe identifies the family, and the matching client reads
/// the device information. On other ports the ET Modbus protocol is tried. `comm_addr` sets the
/// Modbus address for ET and DT inverters (0 selects the family default).
pub fn connect(host: &str, port: u16, comm_addr: u8, timeout: Duration, retries: u32) -> Result<Inverter> {
    if port == GOODWE_UDP_PORT {
        if let Ok(found) = probe(host, port, timeout, retries) {
            let mut inverter = Inverter::new(found.family, host, port, comm_addr, timeout, retries)
                .expect("every family has a client");
            read_device_info(&mut inverter)?;
            return Ok(inverter);
        }
    }

    let mut inverter = Inverter::new(Family::Et, host, port, comm_addr, timeout, retries)
        .expect("ET is always supported");
    read_device_info(&mut inverter).map_err(|e| {
        InverterError::RequestFailed(format!("unable to connect to the inverter at {host}:{port}: {e}"))
    })?;
    Ok(inverter)
}

fn read_device_info(inverter: &mut Inverter) -> Result<()> {
    match inverter {
        Inverter::Et(et) => et.read_device_info(),
        Inverter::Es(es) => es.read_device_info(),
        Inverter::Dt(dt) => dt.read_device_info(),
    }
}

/// Broadcast the discovery request and collect every reply received within `timeout`.
/// Each reply is the dongle's own text, which includes its IP address.
pub fn search_inverters(timeout: Duration) -> Result<Vec<Vec<u8>>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.send_to(SEARCH_PAYLOAD, ("255.255.255.255", SEARCH_PORT))?;

    let mut replies = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        match socket.recv_from(&mut buf) {
            Ok((n, _)) => replies.push(buf[..n].to_vec()),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                break
            }
            Err(e) => return Err(e.into()),
        }
    }
    if replies.is_empty() {
        return Err(InverterError::RequestFailed(
            "No valid response received to broadcast request.".into(),
        ));
    }
    Ok(replies)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;

    /// Fake dongle answering the AA55 discovery probe with a model and serial number.
    fn spawn_fake_aa55(model: &str, serial: &str) -> u16 {
        // Real replies pad the text fields with spaces, not NULs.
        let mut payload = vec![b' '; 47];
        payload[..5].fill(0);
        payload[5..15].copy_from_slice(format!("{model:<10}").as_bytes());
        payload[31..47].copy_from_slice(format!("{serial:<16}").as_bytes());

        let mut reply = vec![0xAA, 0x55, 0x7F, 0xC0, 0x01, 0x82, payload.len() as u8];
        reply.extend_from_slice(&payload);
        let sum: u32 = reply.iter().map(|&b| b as u32).sum();
        reply.extend_from_slice(&(sum as u16).to_be_bytes());

        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                let Ok((_, peer)) = socket.recv_from(&mut buf) else { return };
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    #[test]
    fn probe_reads_model_and_serial_from_aa55_reply() {
        let port = spawn_fake_aa55("GW10K-ET", "ETU123456789ABCD");
        let found = probe("127.0.0.1", port, Duration::from_millis(500), 1).unwrap();
        assert_eq!(found.model_name, "GW10K-ET");
        assert_eq!(found.serial_number, "ETU123456789ABCD");
        assert_eq!(found.family, Family::Et);
    }

    #[test]
    fn probe_identifies_es_and_dt_families_from_serial_tags() {
        let port = spawn_fake_aa55("GW5K-ES", "ESU1234567890123");
        assert_eq!(
            probe("127.0.0.1", port, Duration::from_millis(500), 1).unwrap().family,
            Family::Es
        );
        let port = spawn_fake_aa55("GW3000-XS", "DSN1234567890123");
        assert_eq!(
            probe("127.0.0.1", port, Duration::from_millis(500), 1).unwrap().family,
            Family::Dt
        );
    }

    #[test]
    fn family_of_matches_model_tags() {
        assert_eq!(family_of("ETU1234567890123"), Some(Family::Et));
        // EMN is an ET (platform 745) tag, so it is checked before the ES tags.
        assert_eq!(family_of("EMN1234567890123"), Some(Family::Et));
        assert_eq!(family_of("ESU1234567890123"), Some(Family::Es));
        assert_eq!(family_of("DSN1234567890123"), Some(Family::Dt));
        assert_eq!(family_of("XX0000000000000"), None);
    }

    #[test]
    fn unknown_serial_is_an_error() {
        let port = spawn_fake_aa55("UNKNOWN", "XX0000000000000");
        assert!(probe("127.0.0.1", port, Duration::from_millis(500), 1).is_err());
    }
}
