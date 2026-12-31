//! Modbus framing used by GoodWe inverters: RTU over UDP and TCP over port 502.
//! Port of goodwe/modbus.py.

use crate::exceptions::{InverterError, Result};

pub const MODBUS_READ_CMD: u8 = 0x03;
pub const MODBUS_WRITE_CMD: u8 = 0x06;
pub const MODBUS_WRITE_MULTI_CMD: u8 = 0x10;

pub const ILLEGAL_DATA_ADDRESS: &str = "ILLEGAL DATA ADDRESS";

/// Human readable text for a Modbus exception code.
pub fn failure_text(code: u8) -> &'static str {
    match code {
        1 => "ILLEGAL FUNCTION",
        2 => ILLEGAL_DATA_ADDRESS,
        3 => "ILLEGAL DATA VALUE",
        4 => "SLAVE DEVICE FAILURE",
        5 => "ACKNOWLEDGE",
        6 => "SLAVE DEVICE BUSY",
        7 => "NEGATIVE ACKNOWLEDGEMENT",
        8 => "MEMORY PARITY ERROR",
        10 => "GATEWAY PATH UNAVAILABLE",
        11 => "GATEWAY TARGET DEVICE FAILED TO RESPOND",
        _ => "UNKNOWN",
    }
}

/// Modbus CRC-16 lookup table (polynomial 0xA001), built at compile time.
const CRC_16_TABLE: [u16; 256] = build_crc16_table();

const fn build_crc16_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut buffer: u32 = (i as u32) << 1;
        let mut crc: u32 = 0;
        let mut bit = 0;
        while bit < 8 {
            buffer >>= 1;
            if (buffer ^ crc) & 1 != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc as u16;
        i += 1;
    }
    table
}

/// Modbus CRC-16 checksum.
pub fn modbus_checksum(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &ch in data {
        crc = (crc >> 8) ^ CRC_16_TABLE[((crc ^ ch as u16) & 0xFF) as usize];
    }
    crc
}

/// Append the CRC-16 (low byte first, as on the wire) to `data`.
fn push_crc(data: &mut Vec<u8>) {
    let crc = modbus_checksum(data);
    data.push((crc & 0xFF) as u8);
    data.push((crc >> 8) as u8);
}

/// Modbus RTU single read/write request: address, command, offset, value, CRC.
pub fn create_rtu_request(comm_addr: u8, cmd: u8, offset: u16, value: u16) -> Vec<u8> {
    let mut data = vec![
        comm_addr,
        cmd,
        (offset >> 8) as u8,
        offset as u8,
        (value >> 8) as u8,
        value as u8,
    ];
    push_crc(&mut data);
    data
}

/// Modbus TCP single read/write request. `tx_id` is the transaction identifier.
pub fn create_tcp_request(tx_id: u16, comm_addr: u8, cmd: u8, offset: u16, value: u16) -> Vec<u8> {
    vec![
        (tx_id >> 8) as u8,
        tx_id as u8,
        0,
        0,
        0,
        6,
        comm_addr,
        cmd,
        (offset >> 8) as u8,
        offset as u8,
        (value >> 8) as u8,
        value as u8,
    ]
}

/// Modbus RTU write-multiple request. `values` is the raw big-endian register payload.
pub fn create_rtu_multi_request(comm_addr: u8, cmd: u8, offset: u16, values: &[u8]) -> Vec<u8> {
    let mut data = vec![
        comm_addr,
        cmd,
        (offset >> 8) as u8,
        offset as u8,
        0,
        (values.len() / 2) as u8,
        values.len() as u8,
    ];
    data.extend_from_slice(values);
    push_crc(&mut data);
    data
}

/// Modbus TCP write-multiple request. `values` is the raw big-endian register payload.
pub fn create_tcp_multi_request(
    tx_id: u16,
    comm_addr: u8,
    cmd: u8,
    offset: u16,
    values: &[u8],
) -> Vec<u8> {
    let mut data = vec![
        (tx_id >> 8) as u8,
        tx_id as u8,
        0,
        0,
        0,
        (7 + values.len()) as u8,
        comm_addr,
        cmd,
        (offset >> 8) as u8,
        offset as u8,
        0,
        (values.len() / 2) as u8,
        values.len() as u8,
    ];
    data.extend_from_slice(values);
    data
}

/// Validate a Modbus RTU response.
///
/// Layout: `data[0..2]` header (AA 55), `data[2]` source address, `data[3]` command,
/// `data[4]` payload length (reads) or failure code, last two bytes CRC-16.
///
/// Returns `Ok(true)` for a valid response, `Ok(false)` for an invalid one (the caller
/// should retry), `Err(PartialResponse)` for a fragment and `Err(RequestRejected)` for
/// an inverter exception response.
pub fn validate_rtu_response(data: &[u8], cmd: u8, offset: u16, value: u16) -> Result<bool> {
    if data.len() <= 4 {
        return Ok(false);
    }
    let expected_length = if data[3] == MODBUS_READ_CMD {
        if data[4] as usize != value as usize * 2 {
            return Ok(false);
        }
        let expected = data[4] as usize + 7;
        if data.len() < expected {
            return Err(InverterError::PartialResponse {
                length: data.len(),
                expected,
            });
        }
        expected
    } else if data[3] == MODBUS_WRITE_CMD || data[3] == MODBUS_WRITE_MULTI_CMD {
        if data.len() < 10 {
            return Ok(false);
        }
        let response_offset = u16::from_be_bytes([data[4], data[5]]);
        if response_offset != offset {
            return Ok(false);
        }
        let response_value = i16::from_be_bytes([data[6], data[7]]);
        if response_value as i64 != value as i64 {
            return Ok(false);
        }
        10
    } else {
        data.len()
    };

    let checksum_offset = expected_length - 2;
    let received = u16::from_le_bytes([data[checksum_offset], data[checksum_offset + 1]]);
    if modbus_checksum(&data[2..checksum_offset]) != received {
        return Ok(false);
    }

    if data[3] != cmd {
        return Err(InverterError::RequestRejected(
            failure_text(data[4]).to_string(),
        ));
    }
    Ok(true)
}

/// Validate a Modbus TCP response.
///
/// Layout: `data[0..2]` transaction id, `data[2..4]` protocol id (0), `data[4..6]` length,
/// `data[6]` address, `data[7]` command, `data[8]` payload length (reads) or failure code.
///
/// The Modbus/TCP length field is ignored, as the Python library does, because of GoodWe bugs.
pub fn validate_tcp_response(data: &[u8], cmd: u8, offset: u16, value: u16) -> Result<bool> {
    if data.len() <= 8 {
        return Ok(false);
    }
    if data[7] == MODBUS_READ_CMD {
        let expected = data[8] as usize + 9;
        if data.len() < expected {
            return Err(InverterError::PartialResponse {
                length: data.len(),
                expected,
            });
        }
        if data[8] as usize != value as usize * 2 {
            return Ok(false);
        }
    } else if data[7] == MODBUS_WRITE_CMD || data[7] == MODBUS_WRITE_MULTI_CMD {
        if data.len() < 12 {
            return Ok(false);
        }
        if u16::from_be_bytes([data[8], data[9]]) != offset {
            return Ok(false);
        }
        if i16::from_be_bytes([data[10], data[11]]) as i64 != value as i64 {
            return Ok(false);
        }
    }

    if data[7] != cmd {
        return Err(InverterError::RequestRejected(
            failure_text(data[8]).to_string(),
        ));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an RTU response: AA 55 header, address, command, payload, CRC-16.
    fn rtu_response(addr: u8, cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0xAA, 0x55, addr, cmd];
        data.extend_from_slice(payload);
        let crc = modbus_checksum(&data[2..]);
        data.push((crc & 0xFF) as u8);
        data.push((crc >> 8) as u8);
        data
    }

    #[test]
    fn rtu_read_request_matches_python() {
        // goodwe/tests/test_protocol.py: ModbusRtuReadCommand(0xf7, 0x88b8, 0x21)
        assert_eq!(
            create_rtu_request(0xF7, MODBUS_READ_CMD, 0x88B8, 0x21),
            hex("f70388b800213ac1")
        );
        // Python: ModbusRtuReadCommand(0xf7, 0x891c, 0x7d)
        assert_eq!(
            create_rtu_request(0xF7, MODBUS_READ_CMD, 0x891C, 0x7D),
            hex("f703891c007d7ae7")
        );
    }

    #[test]
    fn rtu_write_multi_request_matches_python() {
        // Python: ModbusRtuWriteMultiCommand(0xf7, 0xb798, bytes.fromhex('08070605'))
        assert_eq!(
            create_rtu_multi_request(0xF7, MODBUS_WRITE_MULTI_CMD, 0xB798, &hex("08070605")),
            hex("f710b79800020408070605851b")
        );
    }

    #[test]
    fn tcp_requests_match_python() {
        // Python: ModbusTcpReadCommand(0xf7, 0x891c, 0x7d) with transaction id 1
        assert_eq!(
            create_tcp_request(1, 0xF7, MODBUS_READ_CMD, 0x891C, 0x7D),
            hex("000100000006f703891c007d")
        );
        // Python: ModbusTcpWriteMultiCommand(0xf7, 0xb798, bytes.fromhex('08070605'))
        assert_eq!(
            create_tcp_multi_request(1, 0xF7, MODBUS_WRITE_MULTI_CMD, 0xB798, &hex("08070605")),
            hex("00010000000bf710b79800020408070605")
        );
    }

    #[test]
    fn crc_matches_known_request() {
        // The CRC of a request is its last two bytes, low byte first.
        assert_eq!(modbus_checksum(&hex("f70388b80021")), 0xC13A);
    }

    #[test]
    fn valid_rtu_read_response() {
        let response = rtu_response(0xF7, MODBUS_READ_CMD, &[4, 0x12, 0x34, 0x56, 0x78]);
        assert!(validate_rtu_response(&response, MODBUS_READ_CMD, 0x891C, 2).unwrap());
    }

    #[test]
    fn rtu_response_with_bad_crc_is_invalid() {
        let mut response = rtu_response(0xF7, MODBUS_READ_CMD, &[4, 0x12, 0x34, 0x56, 0x78]);
        let last = response.len() - 1;
        response[last] ^= 0xFF;
        assert!(!validate_rtu_response(&response, MODBUS_READ_CMD, 0x891C, 2).unwrap());
    }

    #[test]
    fn rtu_read_response_with_wrong_length_is_invalid() {
        // Asked for 2 registers (4 bytes) but the inverter answered 6 bytes.
        let response = rtu_response(0xF7, MODBUS_READ_CMD, &[6, 0, 0, 0, 0, 0, 0]);
        assert!(!validate_rtu_response(&response, MODBUS_READ_CMD, 0x891C, 2).unwrap());
    }

    #[test]
    fn short_rtu_read_response_is_partial() {
        let response = rtu_response(0xF7, MODBUS_READ_CMD, &[4, 0x12, 0x34, 0x56, 0x78]);
        match validate_rtu_response(&response[..6], MODBUS_READ_CMD, 0x891C, 2) {
            Err(InverterError::PartialResponse { length, expected }) => {
                assert_eq!((length, expected), (6, 11));
            }
            other => panic!("expected partial response, got {other:?}"),
        }
    }

    #[test]
    fn rtu_exception_response_is_rejected() {
        // Function code with the high bit set (0x83) and exception code 2.
        let response = rtu_response(0xF7, 0x83, &[2]);
        match validate_rtu_response(&response, MODBUS_READ_CMD, 0x891C, 2) {
            Err(InverterError::RequestRejected(msg)) => assert_eq!(msg, ILLEGAL_DATA_ADDRESS),
            other => panic!("expected rejection, got {other:?}"),
        }
    }

    #[test]
    fn valid_tcp_read_response() {
        // tx id, protocol id, length, address, read command, 2 payload bytes, data
        let response = hex("000100000007f703021234");
        assert!(validate_tcp_response(&response, MODBUS_READ_CMD, 0x891C, 1).unwrap());
    }

    #[test]
    fn tcp_exception_response_is_rejected() {
        // tx id, protocol id, length, address, 0x83 (failed read), exception code 2
        let response = hex("000100000003f78302");
        match validate_tcp_response(&response, MODBUS_READ_CMD, 0x891C, 1) {
            Err(InverterError::RequestRejected(msg)) => assert_eq!(msg, ILLEGAL_DATA_ADDRESS),
            other => panic!("expected rejection, got {other:?}"),
        }
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }
}
