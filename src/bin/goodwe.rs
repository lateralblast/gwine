//! Command line tool for GoodWe inverters. See README.md for the options and output shapes.

use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use goodwe::inverter::RuntimeData;
use goodwe::sensor::{Sensor, Value};
use goodwe::{connect, search_inverters, Inverter, GOODWE_UDP_PORT, VERSION};

const USAGE: &str = "\
Usage:
  goodwe read <host> [--port N] [--comm-addr N] [--timeout S] [--retries N] [--json]
  goodwe search [--timeout S] [--json]
  goodwe --version | --help

Options:
  --port N        UDP 8899 (default) or Modbus/TCP 502. Any other port uses Modbus/TCP.
  --comm-addr N   Inverter Modbus address; decimal or 0x-prefixed hex. 0 selects the ET default, 0xF7.
  --timeout S     Seconds to wait for each reply. Default: 1.
  --retries N     Retries after a lost request. Default: 3.
  --json          Print JSON instead of text.
";

#[derive(Debug)]
struct Options {
    host: Option<String>,
    port: u16,
    comm_addr: u8,
    timeout: Duration,
    retries: u32,
    json: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            host: None,
            port: GOODWE_UDP_PORT,
            comm_addr: 0,
            timeout: Duration::from_secs(1),
            retries: 3,
            json: false,
        }
    }
}

/// Print a line to stdout. A closed pipe (for example `goodwe read ... | head`) ends the
/// program quietly instead of panicking.
macro_rules! say_line {
    ($($arg:tt)*) => {{
        let mut stdout = std::io::stdout().lock();
        if writeln!(stdout, $($arg)*).is_err() || stdout.flush().is_err() {
            std::process::exit(0);
        }
    }};
}

/// Print text to stdout without a newline. See [`say_line!`].
macro_rules! say {
    ($($arg:tt)*) => {{
        let mut stdout = std::io::stdout().lock();
        if write!(stdout, $($arg)*).is_err() || stdout.flush().is_err() {
            std::process::exit(0);
        }
    }};
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(msg)) => {
            eprintln!("goodwe: {msg}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(CliError::Failed(msg)) => {
            eprintln!("goodwe: {msg}");
            ExitCode::from(1)
        }
    }
}

#[derive(Debug)]
enum CliError {
    Usage(String),
    Failed(String),
}

fn run(args: &[String]) -> Result<(), CliError> {
    let Some((command, rest)) = args.split_first() else {
        say!("{USAGE}");
        return Ok(());
    };
    match command.as_str() {
        "-h" | "--help" | "help" => {
            say!("{USAGE}");
            Ok(())
        }
        "--version" | "version" => {
            say_line!("goodwe {VERSION}");
            Ok(())
        }
        "read" => {
            let opts = parse_options(rest, true)?;
            cmd_read(&opts)
        }
        "search" => {
            let opts = parse_options(rest, false)?;
            cmd_search(&opts)
        }
        other => Err(CliError::Usage(format!("unknown command '{other}'"))),
    }
}

fn parse_options(args: &[String], needs_host: bool) -> Result<Options, CliError> {
    let mut opts = Options::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| -> Result<String, CliError> {
            iter.next()
                .cloned()
                .ok_or_else(|| CliError::Usage(format!("{name} needs a value")))
        };
        match arg.as_str() {
            "--port" => opts.port = parse_num(&value("--port")?, "--port")?,
            "--comm-addr" => opts.comm_addr = parse_comm_addr(&value("--comm-addr")?)?,
            "--timeout" => {
                let secs: f64 = parse_num(&value("--timeout")?, "--timeout")?;
                if !(secs > 0.0 && secs.is_finite()) {
                    return Err(CliError::Usage("--timeout must be a positive number".into()));
                }
                opts.timeout = Duration::from_secs_f64(secs);
            }
            "--retries" => opts.retries = parse_num(&value("--retries")?, "--retries")?,
            "--json" => opts.json = true,
            "-h" | "--help" => {
                say!("{USAGE}");
                std::process::exit(0);
            }
            flag if flag.starts_with('-') => {
                return Err(CliError::Usage(format!("unknown option '{flag}'")));
            }
            host => {
                if opts.host.is_some() {
                    return Err(CliError::Usage(format!("unexpected argument '{host}'")));
                }
                opts.host = Some(host.to_string());
            }
        }
    }
    if needs_host && opts.host.is_none() {
        return Err(CliError::Usage("a host is required".into()));
    }
    Ok(opts)
}

fn parse_num<T: std::str::FromStr>(text: &str, name: &str) -> Result<T, CliError> {
    text.parse()
        .map_err(|_| CliError::Usage(format!("{name} needs a number, got '{text}'")))
}

fn parse_comm_addr(text: &str) -> Result<u8, CliError> {
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.map_err(|_| CliError::Usage(format!("--comm-addr needs a byte value, got '{text}'")))
}

fn cmd_read(opts: &Options) -> Result<(), CliError> {
    let host = opts.host.as_deref().unwrap_or_default();
    let mut inverter = connect(host, opts.port, opts.comm_addr, opts.timeout, opts.retries)
        .map_err(|e| CliError::Failed(e.to_string()))?;
    let data = inverter
        .read_runtime_data()
        .map_err(|e| CliError::Failed(e.to_string()))?;

    if opts.json {
        say_line!("{}", read_json(&inverter, &data));
    } else {
        print_read_text(&inverter, &data);
    }
    Ok(())
}

fn cmd_search(opts: &Options) -> Result<(), CliError> {
    let replies = search_inverters(opts.timeout).map_err(|e| CliError::Failed(e.to_string()))?;
    if opts.json {
        let items: Vec<String> = replies
            .iter()
            .map(|r| json_string(&String::from_utf8_lossy(r)))
            .collect();
        say_line!("{{\"replies\": [{}]}}", items.join(", "));
    } else {
        for reply in &replies {
            say_line!("{}", String::from_utf8_lossy(reply));
        }
    }
    Ok(())
}

fn print_read_text(inverter: &Inverter, data: &RuntimeData) {
    let info = inverter.device_info();
    say_line!("Model:         {}", info.model_name);
    say_line!("Serial number: {}", info.serial_number);
    say_line!("Rated power:   {} W", info.rated_power);
    say_line!("Firmware:      {}", info.firmware);
    say_line!("ARM firmware:  {}", info.arm_firmware);
    say_line!();
    for (id, value) in data.iter() {
        let (name, unit) = sensor_meta(inverter, id);
        let shown = match value {
            Value::Null => "-".to_string(),
            other => other.to_string(),
        };
        if unit.is_empty() {
            say_line!("{:<40} {:>24}", format!("{name} ({id})"), shown);
        } else {
            say_line!("{:<40} {:>24} {}", format!("{name} ({id})"), shown, unit);
        }
    }
}

fn sensor_meta(inverter: &Inverter, id: &str) -> (&'static str, &'static str) {
    inverter
        .sensors()
        .into_iter()
        .find(|s: &&Sensor| s.id == id)
        .map(|s| (s.name, s.unit))
        .unwrap_or(("unknown", ""))
}

/// Full JSON document for `read --json`. Shape is documented in README.md.
fn read_json(inverter: &Inverter, data: &RuntimeData) -> String {
    let info = inverter.device_info();
    let device = [
        ("model_name", json_string(&info.model_name)),
        ("serial_number", json_string(&info.serial_number)),
        ("rated_power", info.rated_power.to_string()),
        ("ac_output_type", info.ac_output_type.to_string()),
        ("modbus_version", info.modbus_version.to_string()),
        ("firmware", json_string(&info.firmware)),
        ("arm_firmware", json_string(&info.arm_firmware)),
        ("dsp1_version", info.dsp1_version.to_string()),
        ("dsp2_version", info.dsp2_version.to_string()),
        ("dsp_svn_version", info.dsp_svn_version.to_string()),
        ("arm_version", info.arm_version.to_string()),
        ("arm_svn_version", info.arm_svn_version.to_string()),
    ]
    .iter()
    .map(|(k, v)| format!("{}: {}", json_string(k), v))
    .collect::<Vec<_>>()
    .join(", ");

    let sensors: Vec<String> = data
        .iter()
        .map(|(id, value)| {
            let (name, unit) = sensor_meta(inverter, id);
            format!(
                "{{\"id\": {}, \"name\": {}, \"unit\": {}, \"value\": {}}}",
                json_string(id),
                json_string(name),
                json_string(unit),
                json_value(value)
            )
        })
        .collect();

    format!(
        "{{\"device\": {{{device}}}, \"sensors\": [{}]}}",
        sensors.join(", ")
    )
}

fn json_value(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Int(v) => v.to_string(),
        Value::Float(v) if v.is_finite() => format!("{v:?}"),
        Value::Float(_) => "null".into(),
        Value::Text(v) => json_string(v),
        Value::Timestamp(v) => json_string(&v.to_string()),
        Value::Eco(v) => json_string(&v.to_string()),
    }
}

fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(json_string("a\"b\\c\nd\u{1}"), "\"a\\\"b\\\\c\\nd\\u0001\"");
    }

    #[test]
    fn json_values_map_null_and_numbers() {
        assert_eq!(json_value(&Value::Null), "null");
        assert_eq!(json_value(&Value::Int(-3)), "-3");
        assert_eq!(json_value(&Value::Float(230.5)), "230.5");
        assert_eq!(json_value(&Value::Float(300.0)), "300.0");
        assert_eq!(json_value(&Value::Float(f64::NAN)), "null");
        assert_eq!(json_value(&Value::Text("Charge".into())), "\"Charge\"");
    }

    #[test]
    fn comm_addr_accepts_decimal_and_hex() {
        assert_eq!(parse_comm_addr("247").unwrap(), 0xF7);
        assert_eq!(parse_comm_addr("0xF7").unwrap(), 0xF7);
        assert!(parse_comm_addr("300").is_err());
    }
}
