//! Read the runtime data of a GoodWe inverter and print a few values.
//!
//! Run with: `cargo run --example read -- <host> [port]`
//! Use port 502 for ET inverters whose dongle does not answer on UDP 8899.

use std::time::Duration;

use goodwe::{connect, Value};

fn main() -> goodwe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let host = args.first().map(String::as_str).unwrap_or("192.168.1.14");
    let port: u16 = args.get(1).map_or(8899, |p| p.parse().expect("port must be a number"));

    let mut inverter = connect(host, port, 0, Duration::from_secs(1), 3)?;
    println!("{:?} inverter {}", inverter.family(), inverter.device_info().serial_number);

    let data = inverter.read_runtime_data()?;
    for id in ["vpv1", "vgrid", "fgrid", "battery_soc"] {
        match data.get(id) {
            Some(Value::Null) | None => println!("{id}: -"),
            Some(value) => println!("{id}: {value}"),
        }
    }
    Ok(())
}
