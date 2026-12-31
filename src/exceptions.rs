//! Error types. Port of goodwe/exceptions.py.

use std::fmt;
use std::io;

/// Errors raised while talking to an inverter.
#[derive(Debug)]
pub enum InverterError {
    /// The inverter answered with a protocol rejection (Modbus exception or invalid reply).
    /// The string is the failure text, e.g. `ILLEGAL DATA ADDRESS`.
    RequestRejected(String),
    /// No valid response was received, even after all retries.
    RequestFailed(String),
    /// The inverter was found but its family is not ported yet (ES/EM/BP or DT/MS/D-NS/XS).
    Unsupported(String),
    /// The response is only a fragment; `length` of `expected` bytes have arrived.
    /// Used internally by the protocol layer to reassemble responses.
    PartialResponse { length: usize, expected: usize },
    /// A value cannot be written: out of range for the register, or of the wrong type.
    InvalidValue(String),
    /// Socket level error.
    Io(io::Error),
}

/// Convenience alias used throughout the crate.
pub type Result<T> = std::result::Result<T, InverterError>;

impl fmt::Display for InverterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InverterError::RequestRejected(msg) => write!(f, "request rejected: {msg}"),
            InverterError::RequestFailed(msg) => write!(f, "request failed: {msg}"),
            InverterError::Unsupported(msg) => write!(f, "unsupported inverter: {msg}"),
            InverterError::InvalidValue(msg) => write!(f, "invalid value: {msg}"),
            InverterError::PartialResponse { length, expected } => {
                write!(f, "partial response: {length} of {expected} bytes")
            }
            InverterError::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for InverterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            InverterError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for InverterError {
    fn from(err: io::Error) -> Self {
        InverterError::Io(err)
    }
}
