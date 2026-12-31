//! Low level protocol: command framing, response validation and the UDP/TCP transports.
//! Port of goodwe/protocol.py.
//!
//! The Python library is asyncio based. This port is blocking (`std::net`) and keeps the
//! same retry, fragment reassembly and framing behaviour. Each request uses a fresh
//! connection, as the Python client does when keep-alive is off.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use crate::exceptions::{InverterError, Result};
use crate::modbus::{
    create_rtu_multi_request, create_rtu_request, create_tcp_multi_request, create_tcp_request,
    validate_rtu_response, validate_tcp_response, MODBUS_READ_CMD, MODBUS_WRITE_CMD,
    MODBUS_WRITE_MULTI_CMD,
};
use crate::GOODWE_UDP_PORT;

const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DATAGRAM: usize = 4096;
const AA55_HEADER: [u8; 4] = [0xAA, 0x55, 0xC0, 0x7F];

/// Big-endian unsigned integer of any length (empty slice gives 0).
pub fn be_unsigned(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, &b| (acc << 8) | b as u64)
}

/// Big-endian two's complement integer of any length (empty slice gives 0).
pub fn be_signed(bytes: &[u8]) -> i64 {
    let n = bytes.len();
    if n == 0 {
        return 0;
    }
    let unsigned = be_unsigned(bytes);
    if n >= 8 {
        return unsigned as i64;
    }
    if bytes[0] & 0x80 != 0 {
        unsigned as i64 - (1i64 << (8 * n))
    } else {
        unsigned as i64
    }
}

/// Response validation strategy for a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validator {
    /// Accept any response (raw commands).
    Any,
    /// AA55 framing. When `response_type` is set, bytes 4..6 must match it.
    Aa55 { response_type: Option<u16> },
    /// Modbus RTU over UDP, expecting `cmd` for `offset`/`value`.
    ModbusRtu { cmd: u8, offset: u16, value: u16 },
    /// Modbus TCP, expecting `cmd` for `offset`/`value`.
    ModbusTcp { cmd: u8, offset: u16, value: u16 },
}

/// A request to send to the inverter, with the rules for validating its reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolCommand {
    pub request: Vec<u8>,
    pub validator: Validator,
    /// Register address the command starts at (used to map addresses to response offsets).
    pub first_address: u16,
}

impl ProtocolCommand {
    /// Command with no framing and no validation.
    pub fn raw(request: Vec<u8>) -> Self {
        Self {
            request,
            validator: Validator::Any,
            first_address: 0,
        }
    }

    /// Modbus RTU read of `count` registers starting at `offset`.
    pub fn modbus_rtu_read(comm_addr: u8, offset: u16, count: u16) -> Self {
        Self::rtu(comm_addr, MODBUS_READ_CMD, offset, count)
    }

    /// Modbus RTU write of a single register.
    pub fn modbus_rtu_write(comm_addr: u8, register: u16, value: u16) -> Self {
        Self::rtu(comm_addr, MODBUS_WRITE_CMD, register, value)
    }

    /// Modbus RTU write of several registers. `values` is the raw big-endian payload.
    pub fn modbus_rtu_write_multi(comm_addr: u8, offset: u16, values: &[u8]) -> Self {
        Self {
            request: create_rtu_multi_request(comm_addr, MODBUS_WRITE_MULTI_CMD, offset, values),
            validator: Validator::ModbusRtu {
                cmd: MODBUS_WRITE_MULTI_CMD,
                offset,
                value: (values.len() / 2) as u16,
            },
            first_address: offset,
        }
    }

    /// Modbus TCP read of `count` registers starting at `offset`.
    /// The transaction id (bytes 0..2) is filled in when the command is sent.
    pub fn modbus_tcp_read(comm_addr: u8, offset: u16, count: u16) -> Self {
        Self::tcp(comm_addr, MODBUS_READ_CMD, offset, count)
    }

    /// Modbus TCP write of a single register.
    pub fn modbus_tcp_write(comm_addr: u8, register: u16, value: u16) -> Self {
        Self::tcp(comm_addr, MODBUS_WRITE_CMD, register, value)
    }

    /// Modbus TCP write of several registers. `values` is the raw big-endian payload.
    pub fn modbus_tcp_write_multi(comm_addr: u8, offset: u16, values: &[u8]) -> Self {
        Self {
            request: create_tcp_multi_request(0, comm_addr, MODBUS_WRITE_MULTI_CMD, offset, values),
            validator: Validator::ModbusTcp {
                cmd: MODBUS_WRITE_MULTI_CMD,
                offset,
                value: (values.len() / 2) as u16,
            },
            first_address: offset,
        }
    }

    /// AA55 command. `payload` is the body after the `AA 55 C0 7F` header; a plain
    /// byte-sum checksum is appended.
    pub fn aa55(payload: &[u8], response_type: Option<u16>, first_address: u16) -> Self {
        let mut request = AA55_HEADER.to_vec();
        request.extend_from_slice(payload);
        let sum: u32 = request.iter().map(|&b| b as u32).sum();
        request.extend_from_slice(&(sum as u16).to_be_bytes());
        Self {
            request,
            validator: Validator::Aa55 { response_type },
            first_address,
        }
    }

    /// AA55 read of `count` registers starting at `offset`.
    pub fn aa55_read(offset: u16, count: u8) -> Self {
        let mut payload = vec![0x01, 0x1A, 0x03];
        payload.extend_from_slice(&offset.to_be_bytes());
        payload.push(count);
        Self::aa55(&payload, Some(0x019A), offset)
    }

    /// AA55 write of a single register.
    pub fn aa55_write(register: u16, value: u16) -> Self {
        let mut payload = vec![0x02, 0x39, 0x05];
        payload.extend_from_slice(&register.to_be_bytes());
        payload.push(0x01);
        payload.extend_from_slice(&value.to_be_bytes());
        Self::aa55(&payload, Some(0x02B9), register)
    }

    /// AA55 write of several registers. `values` is the raw big-endian payload.
    pub fn aa55_write_multi(offset: u16, values: &[u8]) -> Self {
        let mut payload = vec![0x02, 0x39, 0x0B];
        payload.extend_from_slice(&offset.to_be_bytes());
        payload.push(values.len() as u8);
        payload.extend_from_slice(values);
        Self::aa55(&payload, Some(0x02B9), offset)
    }

    fn rtu(comm_addr: u8, cmd: u8, offset: u16, value: u16) -> Self {
        Self {
            request: create_rtu_request(comm_addr, cmd, offset, value),
            validator: Validator::ModbusRtu { cmd, offset, value },
            first_address: offset,
        }
    }

    fn tcp(comm_addr: u8, cmd: u8, offset: u16, value: u16) -> Self {
        Self {
            request: create_tcp_request(0, comm_addr, cmd, offset, value),
            validator: Validator::ModbusTcp { cmd, offset, value },
            first_address: offset,
        }
    }

    /// Check a (complete) response. See [`crate::modbus::validate_rtu_response`] for the
    /// meaning of the return value.
    pub fn validate(&self, data: &[u8]) -> Result<bool> {
        match self.validator {
            Validator::Any => Ok(true),
            Validator::Aa55 { response_type } => validate_aa55_response(data, response_type),
            Validator::ModbusRtu { cmd, offset, value } => {
                validate_rtu_response(data, cmd, offset, value)
            }
            Validator::ModbusTcp { cmd, offset, value } => {
                validate_tcp_response(data, cmd, offset, value)
            }
        }
    }

    /// Strip the framing (header, length, checksum) from a raw response.
    pub fn trim_response<'a>(&self, raw: &'a [u8]) -> &'a [u8] {
        match self.validator {
            Validator::Any => raw,
            Validator::Aa55 { .. } => slice(raw, 7, raw.len().saturating_sub(2)),
            Validator::ModbusRtu { .. } => slice(raw, 5, raw.len().saturating_sub(2)),
            Validator::ModbusTcp { .. } => slice(raw, 9, raw.len()),
        }
    }

    /// Byte offset in the trimmed response of register `address`.
    /// Returns `None` when the address lies before the command's first register.
    pub fn get_offset(&self, address: u16) -> Option<usize> {
        match self.validator {
            Validator::ModbusRtu { .. } | Validator::ModbusTcp { .. } => {
                let delta = address as i64 - self.first_address as i64;
                usize::try_from(delta * 2).ok()
            }
            _ => usize::try_from(address as i64 - self.first_address as i64).ok(),
        }
    }
}

/// Validate an AA55 response.
///
/// Layout: `data[0..4]` header, `data[4..6]` response type, `data[6]` payload length,
/// last two bytes a plain byte-sum checksum of everything before them.
fn validate_aa55_response(data: &[u8], response_type: Option<u16>) -> Result<bool> {
    if data.len() <= 8 {
        return Ok(false);
    }
    let expected = data[6] as usize + 9;
    if data.len() < expected {
        return Err(InverterError::PartialResponse {
            length: data.len(),
            expected,
        });
    }
    if data.len() > expected {
        return Ok(false);
    }
    if let Some(rt) = response_type {
        if be_signed(&data[4..6]) != rt as i64 {
            return Ok(false);
        }
    }
    let body = &data[..data.len() - 2];
    let sum: u64 = body.iter().map(|&b| b as u64).sum();
    let received = be_signed(&data[data.len() - 2..]);
    Ok(sum as i64 == received)
}

/// Slice `raw[start..end]`, clamping both bounds so short input never panics.
fn slice(raw: &[u8], start: usize, end: usize) -> &[u8] {
    let end = end.min(raw.len());
    let start = start.min(end);
    &raw[start..end]
}

/// A validated response together with its trimmed payload and a read cursor.
/// Port of `ProtocolResponse`.
#[derive(Debug, Clone)]
pub struct ProtocolResponse {
    raw: Vec<u8>,
    data: Vec<u8>,
    pos: usize,
    command: Option<ProtocolCommand>,
}

impl ProtocolResponse {
    pub fn new(raw: Vec<u8>, command: ProtocolCommand) -> Self {
        let data = command.trim_response(&raw).to_vec();
        Self {
            raw,
            data,
            pos: 0,
            command: Some(command),
        }
    }

    /// Response without a command: no trimming, addresses are byte offsets.
    pub fn unframed(raw: Vec<u8>) -> Self {
        Self {
            data: raw.clone(),
            raw,
            pos: 0,
            command: None,
        }
    }

    /// The untouched bytes received from the inverter.
    pub fn raw_data(&self) -> &[u8] {
        &self.raw
    }

    /// The payload with framing removed.
    pub fn response_data(&self) -> &[u8] {
        &self.data
    }

    /// Move the cursor to register `address` (or to byte `address` when unframed).
    /// Addresses before the command's first register put the cursor out of range,
    /// so reads return nothing.
    pub fn seek(&mut self, address: u16) {
        self.pos = match &self.command {
            Some(cmd) => cmd.get_offset(address).unwrap_or(usize::MAX),
            None => address as usize,
        };
    }

    /// Read up to `size` bytes from the cursor, advancing it, like `BytesIO.read`.
    pub fn read(&mut self, size: usize) -> &[u8] {
        let len = self.data.len();
        let start = self.pos.min(len);
        let end = self.pos.saturating_add(size).min(len);
        if self.pos < len {
            self.pos = end;
        }
        &self.data[start..end]
    }
}

/// Which wire protocol to speak. Port uses UDP for port 8899 and Modbus/TCP otherwise,
/// as `Inverter._create_protocol` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
}

/// Connection parameters plus the send/retry loop. Port of `InverterProtocol`.
#[derive(Debug)]
pub struct InverterProtocol {
    pub host: String,
    pub port: u16,
    pub comm_addr: u8,
    pub timeout: Duration,
    /// Number of retries after the first attempt (so `retries + 1` attempts in total).
    pub retries: u32,
    pub transport: Transport,
    tx_id: u16,
    consecutive_failures: u32,
    /// Keep the TCP connection open between requests (Python `keep_alive`). Off by default.
    keep_alive: bool,
    /// The open connection when `keep_alive` is on. Never shared with a clone.
    tcp: Option<TcpStream>,
}

impl Clone for InverterProtocol {
    /// A clone starts without an open connection, so two clients never share one socket.
    fn clone(&self) -> Self {
        Self {
            host: self.host.clone(),
            port: self.port,
            comm_addr: self.comm_addr,
            timeout: self.timeout,
            retries: self.retries,
            transport: self.transport,
            tx_id: self.tx_id,
            consecutive_failures: self.consecutive_failures,
            keep_alive: self.keep_alive,
            tcp: None,
        }
    }
}

impl InverterProtocol {
    pub fn new(host: impl Into<String>, port: u16, comm_addr: u8, timeout: Duration, retries: u32) -> Self {
        let transport = if port == GOODWE_UDP_PORT {
            Transport::Udp
        } else {
            Transport::Tcp
        };
        Self {
            host: host.into(),
            port,
            comm_addr,
            timeout,
            retries,
            transport,
            tx_id: 0,
            consecutive_failures: 0,
            keep_alive: false,
            tcp: None,
        }
    }

    /// Keep the TCP connection open between requests (Python `keep_alive`). Only Modbus TCP uses
    /// it. The standard library cannot set the OS keep-alive option, so a dead connection is found
    /// by the next request, which then reconnects.
    pub fn with_keep_alive(mut self, keep_alive: bool) -> Self {
        self.keep_alive = keep_alive;
        if !keep_alive {
            self.tcp = None;
        }
        self
    }

    /// Force a transport instead of choosing it from the port number.
    pub fn with_transport(mut self, transport: Transport) -> Self {
        self.transport = transport;
        self
    }

    /// Modbus read command in this transport's framing.
    pub fn read_command(&self, offset: u16, count: u16) -> ProtocolCommand {
        match self.transport {
            Transport::Udp => ProtocolCommand::modbus_rtu_read(self.comm_addr, offset, count),
            Transport::Tcp => ProtocolCommand::modbus_tcp_read(self.comm_addr, offset, count),
        }
    }

    /// Modbus single-register write command in this transport's framing.
    pub fn write_command(&self, register: u16, value: u16) -> ProtocolCommand {
        match self.transport {
            Transport::Udp => ProtocolCommand::modbus_rtu_write(self.comm_addr, register, value),
            Transport::Tcp => ProtocolCommand::modbus_tcp_write(self.comm_addr, register, value),
        }
    }

    /// Modbus multi-register write command in this transport's framing.
    pub fn write_multi_command(&self, offset: u16, values: &[u8]) -> ProtocolCommand {
        match self.transport {
            Transport::Udp => ProtocolCommand::modbus_rtu_write_multi(self.comm_addr, offset, values),
            Transport::Tcp => ProtocolCommand::modbus_tcp_write_multi(self.comm_addr, offset, values),
        }
    }

    /// Send `command` and return its validated response.
    ///
    /// Retries on timeouts and invalid replies. An inverter rejection is returned at once.
    pub fn send(&mut self, command: &ProtocolCommand) -> Result<ProtocolResponse> {
        let result = match self.transport {
            Transport::Udp => self.send_udp(command),
            Transport::Tcp => self.send_tcp(command),
        };
        match &result {
            Ok(_) => self.consecutive_failures = 0,
            // Only failed requests count: a rejection from the inverter is a valid answer.
            Err(InverterError::RequestFailed(_)) | Err(InverterError::Io(_)) => {
                self.consecutive_failures += 1
            }
            Err(_) => {}
        }
        result
    }

    /// Requests in a row that got no valid reply. Reset by the next successful request
    /// (Python `_consecutive_failures_count`).
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// Modbus/TCP requests carry a transaction id that increments per request,
    /// wrapping back to 1 before 0xFFFF (as `_next_tx` does).
    fn framed_request(&mut self, command: &ProtocolCommand) -> Vec<u8> {
        let mut request = command.request.clone();
        if let Validator::ModbusTcp { .. } = command.validator {
            self.tx_id += 1;
            if self.tx_id == 0xFFFF {
                self.tx_id = 1;
            }
            request[0..2].copy_from_slice(&self.tx_id.to_be_bytes());
        }
        request
    }

    fn resolve(&self) -> Result<std::net::SocketAddr> {
        (self.host.as_str(), self.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| {
                InverterError::RequestFailed(format!("cannot resolve {}:{}", self.host, self.port))
            })
    }

    fn send_udp(&mut self, command: &ProtocolCommand) -> Result<ProtocolResponse> {
        let addr = self.resolve()?;
        let bind = if addr.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
        let socket = UdpSocket::bind(bind)?;
        socket.connect(addr)?;
        socket.set_read_timeout(Some(self.timeout))?;

        for _attempt in 0..=self.retries {
            let request = self.framed_request(command);
            socket.send(&request)?;

            // A fragment is kept until the datagram that completes it arrives.
            let mut partial: Option<(Vec<u8>, usize)> = None;
            loop {
                let mut buf = [0u8; MAX_DATAGRAM];
                let n = match socket.recv(&mut buf) {
                    Ok(n) => n,
                    Err(e) if is_timeout(&e) => break,
                    Err(e) => return Err(e.into()),
                };
                let mut data = buf[..n].to_vec();
                if let Some((prefix, missing)) = partial.take() {
                    if missing == n {
                        let mut joined = prefix;
                        joined.extend_from_slice(&data);
                        data = joined;
                    }
                }
                match command.validate(&data) {
                    Ok(true) => return Ok(ProtocolResponse::new(data, command.clone())),
                    Ok(false) => break,
                    Err(InverterError::PartialResponse { length, expected }) => {
                        partial = Some((data, expected - length));
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Err(InverterError::RequestFailed(format!(
            "No valid response received even after {} retries",
            self.retries
        )))
    }

    fn send_tcp(&mut self, command: &ProtocolCommand) -> Result<ProtocolResponse> {
        let addr = self.resolve()?;
        for _attempt in 0..=self.retries {
            // With keep-alive, reuse the open connection. A connection that fails is dropped and
            // the next attempt connects again.
            let reused = if self.keep_alive { self.tcp.take() } else { None };
            let Some(mut stream) = reused.or_else(|| TcpStream::connect_timeout(&addr, TCP_CONNECT_TIMEOUT).ok()) else {
                continue;
            };
            stream.set_read_timeout(Some(self.timeout))?;
            let request = self.framed_request(command);
            if stream.write_all(&request).is_err() {
                continue;
            }

            let mut received = Vec::new();
            loop {
                let mut buf = [0u8; MAX_DATAGRAM];
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => received.extend_from_slice(&buf[..n]),
                    Err(e) if is_timeout(&e) => break,
                    Err(e) => return Err(e.into()),
                }
                match command.validate(&received) {
                    Ok(true) => {
                        if self.keep_alive {
                            self.tcp = Some(stream);
                        }
                        return Ok(ProtocolResponse::new(received, command.clone()));
                    }
                    // The Python client treats an invalid TCP reply as a rejection, without retrying.
                    Ok(false) => {
                        if self.keep_alive {
                            self.tcp = Some(stream);
                        }
                        return Err(InverterError::RequestRejected(String::new()));
                    }
                    Err(InverterError::PartialResponse { .. }) => continue,
                    Err(e) => return Err(e),
                }
            }
        }
        Err(InverterError::RequestFailed(format!(
            "No valid response received even after {} retries",
            self.retries
        )))
    }
}

fn is_timeout(err: &std::io::Error) -> bool {
    matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn aa55_discovery_request_matches_python() {
        // Python: Aa55ProtocolCommand("010200", "0182") (discovery probe)
        let cmd = ProtocolCommand::aa55(&hex("010200"), Some(0x0182), 0);
        assert_eq!(cmd.request, hex("aa55c07f0102000241"));
    }

    #[test]
    fn aa55_read_request_matches_python() {
        // Python: Aa55ReadCommand(0x0701, 0x10)
        assert_eq!(
            ProtocolCommand::aa55_read(0x0701, 0x10).request,
            hex("AA55C07F011A030701100274")
        );
    }

    #[test]
    fn aa55_write_multi_request_matches_python() {
        // Python: Aa55WriteMultiCommand(0x0701, bytes.fromhex('08070605'))
        assert_eq!(
            ProtocolCommand::aa55_write_multi(0x0701, &hex("08070605")).request,
            hex("AA55C07F02390B0701040807060502AA")
        );
    }

    #[test]
    fn aa55_response_is_validated_and_trimmed() {
        // The inverter answers with header AA 55 7F C0, response type 01 9A, payload length 2.
        let mut raw = hex("aa557fc0019a02");
        raw.extend_from_slice(&hex("1234"));
        let sum: u32 = raw.iter().map(|&b| b as u32).sum();
        raw.extend_from_slice(&(sum as u16).to_be_bytes());

        let cmd = ProtocolCommand::aa55_read(0x0701, 1);
        assert!(cmd.validate(&raw).unwrap());
        assert_eq!(cmd.trim_response(&raw), &hex("1234")[..]);
    }

    #[test]
    fn aa55_response_with_wrong_type_is_invalid() {
        let mut raw = hex("aa557fc0029a02");
        raw.extend_from_slice(&hex("1234"));
        let sum: u32 = raw.iter().map(|&b| b as u32).sum();
        raw.extend_from_slice(&(sum as u16).to_be_bytes());
        assert!(!ProtocolCommand::aa55_read(0x0701, 1).validate(&raw).unwrap());
    }

    #[test]
    fn signed_and_unsigned_big_endian_decoding() {
        assert_eq!(be_unsigned(&[0xFF, 0xFE]), 0xFFFE);
        assert_eq!(be_signed(&[0xFF, 0xFE]), -2);
        assert_eq!(be_signed(&[0x7F]), 127);
        assert_eq!(be_signed(&[0x80]), -128);
        assert_eq!(be_signed(&[]), 0);
        assert_eq!(be_signed(&[0xFF; 8]), -1);
    }

    #[test]
    fn response_cursor_maps_register_addresses() {
        // Read of 4 registers starting at 0x0100: 8 payload bytes.
        let cmd = ProtocolCommand::modbus_rtu_read(0xF7, 0x0100, 4);
        let mut raw = vec![0xAA, 0x55, 0xF7, 0x03, 8];
        raw.extend_from_slice(&[0, 1, 0, 2, 0, 3, 0, 4]);
        raw.extend_from_slice(&[0, 0]); // CRC is not checked here
        let mut response = ProtocolResponse::new(raw, cmd);
        assert_eq!(response.response_data(), &[0, 1, 0, 2, 0, 3, 0, 4][..]);

        response.seek(0x0102);
        assert_eq!(response.read(2), &[0, 3]);
        assert_eq!(response.read(2), &[0, 4]);
        assert!(response.read(2).is_empty());
    }

    #[test]
    fn transport_is_udp_on_port_8899_and_tcp_otherwise() {
        assert_eq!(
            InverterProtocol::new("192.0.2.1", 8899, 0xF7, Duration::from_secs(1), 3).transport,
            Transport::Udp
        );
        assert_eq!(
            InverterProtocol::new("192.0.2.1", 502, 0xF7, Duration::from_secs(1), 3).transport,
            Transport::Tcp
        );
    }

    /// Fake inverter on loopback: answers Modbus RTU reads. When `drop_first` is set it
    /// ignores the first request, to exercise the retry path.
    fn spawn_fake_rtu_inverter(drop_first: bool) -> u16 {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut dropped = !drop_first;
            loop {
                let mut buf = [0u8; 256];
                let Ok((_, peer)) = socket.recv_from(&mut buf) else { return };
                if !dropped {
                    dropped = true;
                    continue;
                }
                let count = u16::from_be_bytes([buf[4], buf[5]]) as usize;
                let mut reply = vec![0xAA, 0x55, buf[0], buf[1], (count * 2) as u8];
                reply.extend((0..count).flat_map(|i| [0x00, i as u8 + 1]));
                let crc = crate::modbus::modbus_checksum(&reply[2..]);
                reply.push((crc & 0xFF) as u8);
                reply.push((crc >> 8) as u8);
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    #[test]
    fn udp_round_trip_against_loopback_inverter() {
        let port = spawn_fake_rtu_inverter(false);
        let mut proto = InverterProtocol::new("127.0.0.1", port, 0xF7, Duration::from_millis(500), 1)
            .with_transport(Transport::Udp);
        let cmd = proto.read_command(0x891C, 2);
        let mut response = proto.send(&cmd).unwrap();
        assert_eq!(response.read(4), &[0, 1, 0, 2]);
    }

    #[test]
    fn udp_retries_after_a_lost_request() {
        let port = spawn_fake_rtu_inverter(true);
        let mut proto = InverterProtocol::new("127.0.0.1", port, 0xF7, Duration::from_millis(300), 2)
            .with_transport(Transport::Udp);
        let cmd = proto.read_command(0x891C, 1);
        assert!(proto.send(&cmd).is_ok());
    }

    #[test]
    fn udp_gives_up_after_retries() {
        // Bound but never answering.
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let mut proto = InverterProtocol::new("127.0.0.1", port, 0xF7, Duration::from_millis(100), 1)
            .with_transport(Transport::Udp);
        let cmd = proto.read_command(0x891C, 1);
        match proto.send(&cmd) {
            Err(InverterError::RequestFailed(_)) => {}
            other => panic!("expected RequestFailed, got {other:?}"),
        }
    }

    /// Modbus TCP fake that answers every read with `payload`. It counts accepted connections, and
    /// closes each connection after one reply when `close_after_one` is set.
    fn spawn_tcp_modbus(payload: Vec<u8>, close_after_one: bool, accepted: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> u16 {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                accepted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let payload = payload.clone();
                std::thread::spawn(move || loop {
                    let mut req = [0u8; 12];
                    if stream.read_exact(&mut req).is_err() {
                        return;
                    }
                    let mut reply = vec![req[0], req[1], 0, 0];
                    reply.extend_from_slice(&((3 + payload.len()) as u16).to_be_bytes());
                    reply.extend_from_slice(&[req[6], req[7], payload.len() as u8]);
                    reply.extend_from_slice(&payload);
                    if stream.write_all(&reply).is_err() {
                        return;
                    }
                    if close_after_one {
                        return;
                    }
                });
            }
        });
        port
    }

    #[test]
    fn keep_alive_reuses_one_connection_and_the_default_opens_one_per_request() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let accepted = Arc::new(AtomicUsize::new(0));
        let port = spawn_tcp_modbus(vec![0x00, 0x2A], false, accepted.clone());
        let timeout = Duration::from_millis(500);

        let mut kept = InverterProtocol::new("127.0.0.1", port, 0xF7, timeout, 1).with_keep_alive(true);
        for _ in 0..3 {
            let mut response = kept.send(&ProtocolCommand::modbus_tcp_read(0xF7, 0x10, 1)).unwrap();
            assert_eq!(response.read(2), &[0x00, 0x2A]);
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 1);

        let accepted_default = Arc::new(AtomicUsize::new(0));
        let port = spawn_tcp_modbus(vec![0x00, 0x2A], false, accepted_default.clone());
        let mut default = InverterProtocol::new("127.0.0.1", port, 0xF7, timeout, 1);
        for _ in 0..3 {
            default.send(&ProtocolCommand::modbus_tcp_read(0xF7, 0x10, 1)).unwrap();
        }
        assert_eq!(accepted_default.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn keep_alive_reconnects_when_the_inverter_closed_the_connection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let accepted = Arc::new(AtomicUsize::new(0));
        // The fake closes each connection after one reply, so the second request finds it closed.
        let port = spawn_tcp_modbus(vec![0x00, 0x07], true, accepted.clone());
        let mut protocol = InverterProtocol::new("127.0.0.1", port, 0xF7, Duration::from_millis(500), 2)
            .with_keep_alive(true);
        for _ in 0..2 {
            let mut response = protocol.send(&ProtocolCommand::modbus_tcp_read(0xF7, 0x10, 1)).unwrap();
            assert_eq!(response.read(2), &[0x00, 0x07]);
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn tcp_transaction_ids_increment_and_wrap() {
        let mut proto = InverterProtocol::new("192.0.2.1", 502, 0xF7, Duration::from_secs(1), 0);
        let cmd = proto.read_command(0x891C, 0x7D);
        assert_eq!(&proto.framed_request(&cmd)[0..2], &[0x00, 0x01]);
        assert_eq!(&proto.framed_request(&cmd)[0..2], &[0x00, 0x02]);
        proto.tx_id = 0xFFFE;
        assert_eq!(&proto.framed_request(&cmd)[0..2], &[0x00, 0x01]);
    }

    /// Serve one Modbus RTU reply to each request after the first `skip` requests are ignored.
    fn spawn_rtu_server(skip: usize) -> u16 {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let mut seen = 0;
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else { return };
                seen += 1;
                if n < 8 || seen <= skip {
                    continue;
                }
                let mut reply = vec![0xAA, 0x55, buf[0], buf[1], 2, 0x00, 0x07];
                let crc = crate::modbus::modbus_checksum(&reply[2..]);
                reply.push((crc & 0xFF) as u8);
                reply.push((crc >> 8) as u8);
                socket.send_to(&reply, peer).unwrap();
            }
        });
        port
    }

    #[test]
    fn consecutive_failures_count_and_reset_on_success() {
        // Ignores the first request, answers the second.
        let port = spawn_rtu_server(1);
        let mut protocol = InverterProtocol::new("127.0.0.1", port, 0xF7, Duration::from_millis(100), 0)
            .with_transport(Transport::Udp);
        let cmd = ProtocolCommand::modbus_rtu_read(0xF7, 35101, 1);
        assert!(protocol.send(&cmd).is_err());
        assert_eq!(protocol.consecutive_failures(), 1);
        assert!(protocol.send(&cmd).is_ok());
        assert_eq!(protocol.consecutive_failures(), 0);
    }
}
