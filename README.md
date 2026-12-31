# gwine

Version: 0.3.7

Rust port of the Python [`goodwe`](https://pypi.org/project/goodwe/) library for reading GoodWe solar inverters over the local network.

## Contents

- [Status](#status)
- [Tested with](#tested-with)
- [Caveats](#caveats)
- [Quick start](#quick-start)
- [Command line](#command-line)
- [Library](#library)
- [Protocols](#protocols)
- [Testing](#testing)
- [Attribution](#attribution)
- [Licence](#licence)

## Status

This is a port in progress. Each row says what is ported and whether it has been run on a real inverter. The version in the last column is when the feature was added. The full history is in [CHANGELOG.md](CHANGELOG.md), and open work is in [TODO.md](TODO.md).

| Area | Status | Added in |
| --- | --- | --- |
| Protocol framing: Modbus RTU and TCP, AA55, CRC-16 and response checks | Ported | 0.0.1 |
| UDP (port 8899) and Modbus/TCP (port 502) transports, with retries | Ported | 0.0.1 |
| Sensor types and label tables | Ported | 0.0.2 |
| ET family: device info and running data | Ported. Tested on one unit | 0.0.3 |
| Discovery, `connect()` and broadcast search | Ported | 0.0.4 |
| Command line (`read`, `search`) | Added. Not in the Python library | 0.0.5 |
| ES, EM and BP family: device info, running data and base settings | Ported. Untested on hardware | 0.0.9 |
| ET meter, battery 2 and MPPT blocks | Ported. Untested on hardware | 0.1.6 |
| ET settings, including eco mode and peak shaving | Ported. Eco mode untested on hardware | 0.2.0 |
| ES settings, including eco mode and fast charging | Ported. Untested on hardware | 0.2.1 |
| DT, MS, D-NS and XS family | Ported. Untested on hardware | 0.2.5 |
| Writes: settings, clock, export limit, battery DoD, operation and EMS modes, ES restart | Ported. Untested on hardware | 0.2.4 |
| TCP keep-alive | Opt-in. No OS keep-alive option | 0.3.6 |
| Credential check (`cargo test` and the release script) | Added | 0.3.7 |

## Tested with

- **ET family:** tested against one real inverter, a GoodWe ET-family unit with model code `GWGWGW` (serial tag `NAH`, platform 745 HV), reached over Modbus/TCP on port 502. The device info and running data were read from it, and the example output below comes from it. Discovery and writes were not tried on it. Other ET models have not been tested.
- **ES, EM and BP family:** written from the Python source. Tested only against a fake dongle in the unit tests. It has **not** been run on a real ES, EM or BP inverter, so expect differences until someone does.
- **DT, MS, D-NS and XS family:** written from the Python source. Tested only against a fake inverter in the unit tests. It has **not** been run on a real DT inverter.

The `goodwe read` and `goodwe search` commands only read from the inverter. Writing is only possible through the library (see [Writing settings](#writing-settings)), so the command line never changes an inverter's settings.

## Caveats

Read these before using the crate on a real inverter.

- **Writes have not been tested on hardware.** Every write (`write_setting`, export limit, battery DoD, operation mode, EMS mode and the ES restart) is tested only against fake inverters on the local machine. The byte sequences follow the Python library, but no device has confirmed them. Try writes on a spare unit first. Writes change how the inverter feeds power to the grid and charges its battery.
- **The ES restart (`Es::reset_inverter`) restarts the inverter.** It is offline while it restarts. Python keeps this method private. This crate makes it public on purpose.
- **ES eco-mode reads differ from Python.** For the 8-byte groups at registers 1793 to 1808, read over AA55, Python reads past the end of the reply. This crate reads each group from its own reply. Check the values against the inverter's app before you rely on them.
- **ES base settings show eco-mode entries as `null`.** `read_settings_data` lists them, but they are not in the AA55 base reply. Use `read_setting` to read them.
- **ES EMS mode is not supported.** `get_ems_mode` and `set_ems_mode` return `Unsupported`, as the Python library does.
- **The ES clock is written as given, with no time-zone conversion.** `write_setting("time", ...)` sends the `Timestamp` unchanged. Python writes local time, and `read_setting("time")` returns UTC. Pass UTC to keep them consistent.
- **TCP keep-alive does not set the OS keep-alive option.** The standard library cannot set it without a dependency. A dead connection is found by the next request.
- **`connect()` on port 8899 fails at the tested ET unit.** UDP gets "connection refused", although the search reply advertises port 8899. Use `--port 502` for that unit. The crate does not fall back to port 502 automatically yet.
- **The rated power of the tested unit is unconfirmed.** It reads 16384 W. Check it against the label.
- **Some blocks are untested on hardware:** the ES, DT and ET meter, battery 2 and MPPT blocks. See [Tested with](#tested-with).
- **Calls block the thread.** There is no async client. See [Blocking calls](#blocking-calls).
- **Not on crates.io.** Depend on the crate from git or from a local path. See [Adding the crate](#adding-the-crate).

## Quick start

You need a recent stable Rust toolchain.

```sh
cargo build --release
./target/release/goodwe search
./target/release/goodwe read 192.168.1.14 --port 502
```

Use `--port 502` for ET inverters whose dongle does not answer on UDP port 8899. Use the default port for ES inverters.

## Command line

```text
goodwe read <host> [--port N] [--comm-addr N] [--timeout S] [--retries N] [--json]
goodwe search [--timeout S] [--json]
goodwe --version | --help
```

| Flag | Applies to | Meaning | Default |
| --- | --- | --- | --- |
| `<host>` | `read` | Inverter IP address or host name. Required. | none |
| `--port N` | `read` | Port 8899 uses UDP. Any other port uses Modbus/TCP (use 502 for the LAN+WiFi V2.0 dongle). | `8899` |
| `--comm-addr N` | `read` | Modbus address for ET inverters, decimal or `0x` hex. `0` means `0xF7`. ES inverters ignore it. | `0` |
| `--timeout S` | `read`, `search` | Seconds to wait for each reply. Accepts fractions, such as `0.5`. | `1` |
| `--retries N` | `read` | Retries after a lost request. | `3` |
| `--json` | `read`, `search` | Print JSON instead of text. | off |
| `--version` | all | Print `goodwe <version>`. | |
| `--help`, `-h` | all | Print usage. | |

Exit codes: `0` on success, `1` if the inverter could not be read or searched, and `2` for a usage error.

On port 8899, `read` first sends the AA55 probe to identify the family, then reads the device. ET and ES inverters are read. DT, MS, D-NS and XS inverters are read with the DT client.

### Example output

Text output from `goodwe read` against an ET-family inverter. The serial number and firmware versions are obfuscated, and the middle of the list is cut short:

```text
Model:         GWGWGW
Serial number: XXXXXXXXNAHXXXXX
Rated power:   16384 W
Firmware:      XXXXX-XX-XXXX
ARM firmware:  XXXXX-XX-XXXX

Timestamp (timestamp)                         2026-12-31 16:25:15
PV1 Voltage (vpv1)                                          180.0 V
PV1 Current (ipv1)                                            2.1 A
PV1 Power (ppv1)                                              375 W
PV2 Voltage (vpv2)                                          242.3 V
PV2 Current (ipv2)                                            2.1 A
...
On-grid L1 Voltage (vgrid)                                  234.0 V
Work Mode code (work_mode)                                      1
Work Mode (work_mode_label)                      Normal (On-Grid)
Diag Status Code (diagnose_result)                       17039360
Diag Status (diagnose_result_label)      BMS: Charge disabled, Export power limit set
House Consumption (house_consumption)                         894 W
...
```

Each sensor line shows the name and the id in brackets, then the value (`-` when the inverter has no value), then the unit. Values appear in the order the sensors are defined. Battery values appear only when the inverter reports a battery.

### `read --json` output

```json
{
  "device": {
    "model_name": "GW10K-ET",
    "serial_number": "ETU123456789ABCD",
    "rated_power": 10000,
    "ac_output_type": 1,
    "modbus_version": 11,
    "firmware": "...",
    "arm_firmware": "...",
    "dsp1_version": 0,
    "dsp2_version": 0,
    "dsp_svn_version": 0,
    "arm_version": 0,
    "arm_svn_version": 0
  },
  "sensors": [
    {"id": "vpv1", "name": "PV1 Voltage", "unit": "V", "value": 300.0},
    {"id": "battery_mode_label", "name": "Battery Mode", "unit": "", "value": "Charge"},
    {"id": "temperature_air", "name": "Inverter Temperature (Air)", "unit": "C", "value": null}
  ]
}
```

- `value` is a number (integer or float), a string, or `null`. Labels and bitmaps are strings. Timestamps are strings in the form `YYYY-MM-DD HH:MM:SS`. `null` means the register is undefined or the label is unknown.
- `sensors` lists the values in the order they were read.
- ES inverters do not report `rated_power`, `modbus_version`, `ac_output_type`, or the DSP and ARM fields. Those fields are `0`, except the versions parsed from the firmware string.

### `search --json` output

```json
{"replies": ["dongle@sn,dtls_port:8899,XXXXXXXXXXXXXXXX", "..."]}
```

Each reply is the Wi-Fi dongle's own text, which includes its serial number and port. Every reply received within `--timeout` is listed. The Python library returns only the first one.

## Library

The library is named `goodwe`, so code imports `goodwe::...`.

### Adding the crate

The crate is not on crates.io yet. Depend on it from git or from a local path.

From git, pinned to a release tag:

```toml
[dependencies]
gwine = { git = "https://github.com/lateralblast/gwine", tag = "v0.3.7" }
```

The release script names each tag `v` plus the version, so the tag for this release is `v0.3.7`. A tag exists only once its release is committed. If the tag you want does not exist yet, pin a commit instead:

```toml
[dependencies]
gwine = { git = "https://github.com/lateralblast/gwine", rev = "<commit-sha>" }
```

From a local checkout, for example while you work on a copy:

```toml
[dependencies]
gwine = { path = "../gwine" }
```

`cargo add` writes the git entry for you:

```sh
cargo add gwine --git https://github.com/lateralblast/gwine --tag v0.3.7
```

The crate has no dependencies of its own. Nothing is behind a feature flag. To check that it works with your inverter, run the example:

```sh
cargo run --example read -- 192.168.1.14 8899
```

Use port 502 for ET inverters whose dongle does not answer on UDP port 8899. `cargo doc --open` shows the API documentation.

### Reading an ET inverter

This reads the device information and a few running values from an ET inverter on Modbus/TCP port 502. The example uses the unit at `192.168.11.16`. Use the address of your own inverter.

```rust
use std::time::Duration;
use goodwe::{connect, Value};

fn main() -> goodwe::Result<()> {
    // ET inverters answer Modbus/TCP on port 502.
    let mut inverter = connect("192.168.11.16", 502, 0, Duration::from_secs(1), 3)?;
    let info = inverter.device_info();
    println!("serial {}, model {}", info.serial_number, info.model_name);

    let data = inverter.read_runtime_data()?;
    for id in ["vpv1", "vgrid", "fgrid", "battery_soc"] {
        match data.get(id) {
            Some(Value::Null) | None => println!("{id}: -"),
            Some(value) => println!("{id}: {value}"),
        }
    }
    Ok(())
}
```

Output from one run against the tested unit. The values change as the inverter runs:

```text
serial 59999NAH25AL2723, model GWGWGW
vpv1: 176.2
vgrid: 235.7
fgrid: 49.96
battery_soc: 100
```

`connect` chooses the transport from the port. Port 8899 uses UDP, and any other port uses Modbus/TCP. A comm address of `0` means the default for the family. `read_runtime_data` returns every running value, and `data.get(id)` looks one up by its id.

`connect` returns an `Inverter`, which is either the ET or the ES client, or the DT client. Use `Inverter::family()` to tell them apart.

### Connections

For Modbus/TCP (port 502), `Et::with_keep_alive(true)` and `Dt::with_keep_alive(true)` keep one connection open between requests, instead of opening a new one for each request. It is off by default. If the inverter closes the connection, the next request opens a new one. The standard library cannot set the OS keep-alive option, so a dead connection is found by the next request, not by the operating system.

### Blocking calls

Every call in this crate blocks. `connect`, `read_runtime_data`, `read_setting`, `write_setting` and the other methods send a request, wait for the inverter, and return when it has answered or the retries have run out. The calling thread waits in the meantime.

- **How long a call can take.** Each attempt waits up to the `timeout` you pass to `connect`, and a call makes `retries + 1` attempts. A dead address can therefore block for roughly `timeout × (retries + 1)`, plus the TCP connect timeout on Modbus/TCP. The example above, with a 1-second timeout and 3 retries, gives up after about 4 seconds.
- **No `async`/`await`.** The crate has no async API and no runtime dependency. The Python library's asyncio calls are not mirrored.
- **One request at a time per client.** Methods take `&mut self`, so a client cannot run two requests at once. Use one client per thread, or wrap a client in a `Mutex` to share it.
- **Several inverters at once.** Give each inverter its own thread, or use one thread that reads them in turn.
- **Writes wait too.** A write returns `Ok` only after the inverter has replied, so an `Ok` means the change reached the inverter.

### Writing settings

> **Warning:** `write_setting` changes the inverter's configuration. Some settings change how the inverter feeds power to the grid or charges its battery. ET, DT and ES settings can be written. Eco-mode groups are written as a whole, 8 or 12 bytes. Read the current value first, and check the GoodWe documentation before you write.

Other write methods are `set_grid_export_limit`, `set_ongrid_battery_dod`, `set_operation_mode` and `set_ems_mode`. Each one follows the Python library's steps. None of them has been run on real hardware (see [Caveats](#caveats)).

### Errors

Errors are `goodwe::InverterError`. `goodwe::Result<T>` is an alias for `Result<T, InverterError>`.

### Modules

- `goodwe::discovery`: `connect`, `probe`, `family_of`, `search_inverters`.
- `goodwe::inverter`: `Inverter`, `DeviceInfo`, `RuntimeData`, and identification string decoding.
- `goodwe::et`: `Et`, the ET family client.
- `goodwe::es`: `Es`, the ES, EM and BP family client.
- `goodwe::dt`: `Dt`, the DT, MS, D-NS and XS family client.
- `goodwe::sensor`: `Sensor`, `Codec`, `Kind`, `Value`, `Timestamp`.
- `goodwe::eco`: `EcoGroup`, the eco-mode groups and schedules.
- `goodwe::modes`: `OperationMode`, `EmsMode` and `ScheduleType`.
- `goodwe::protocol`: `ProtocolCommand`, `ProtocolResponse`, `InverterProtocol` (transports and retries).
- `goodwe::modbus`: Modbus CRC-16, request builders and response checks.
- `goodwe::model`: model tags and serial-number detection.
- `goodwe::tables`: label tables from the Python `const.py`.
- `goodwe::exceptions`: `InverterError`.

## Protocols

- **UDP port 8899**: Modbus RTU frames (address, command, offset, value, CRC-16) inside UDP datagrams. Most ET dongles use this. ES inverters use AA55 framing on the same port.
- **Modbus/TCP port 502**: standard Modbus/TCP with a transaction id that goes up by one for each request. Used by the V2.0 LAN+WiFi dongle (WLA0000-01-00P) and by the ET unit in the tests.
- **AA55**: framing with a plain byte-sum checksum. Used for discovery (`01 02 00`, reply `0182`), the ES device info (`01 02 00`), running data (`01 06 00`, reply `0186`) and base settings (`01 09 00`, reply `0189`).
- **Broadcast search**: the text `WIFIKIT-214028-READ` sent to UDP port 48899.

Each request opens a new connection, unless keep-alive is turned on (see [Connections](#connections)). A timed-out or invalid reply is retried up to `--retries` times. An error reply from the inverter is returned straight away and is not retried.

## Testing

```sh
cargo test
```

The unit tests check request bytes against the output of the Python library for the same inputs. They check that the generated sensor tables have the same number of entries as `et.py`, `dt.py` and `es.py`. Other tests cover response checks, sensor decoding, register mapping, retries, and the UDP and TCP round trips. Fake inverters run on the local machine for these tests: an ET unit (device info, running data, battery, meter and settings), an ES dongle (device info, running data, settings, eco mode and writes), a DT inverter (device info, running data, meter and settings) and a Modbus/TCP server for keep-alive. No real inverter is needed to run `cargo test`.

`tools/gen_tables.py` regenerates `src/tables.rs`, `src/et_sensors.rs`, `src/dt_sensors.rs` and `src/es_sensors.rs` from a copy of the Python package:

```sh
python3 tools/gen_tables.py /path/to/goodwe-0.4.10/goodwe
```

## Attribution

This crate is a port of the Python `goodwe` library by Marcel Blijleven. Both are released under the MIT licence, and the full text is in [LICENSE.md](LICENSE.md). Protocol details come from that library and from the unofficial protocol notes at <https://github.com/tkubec/GoodWe>.

## Licence

MIT. See [LICENSE.md](LICENSE.md). The licence text is copied unchanged from the Python `goodwe` package, version 0.4.10.
