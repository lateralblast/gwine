# Changelog

All notable changes to this project are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project uses the versioning rules described in the repository conventions.

## [Unreleased]

## [0.3.7] - 2026-12-31

### Added

- Credential check that blocks keys, tokens and passwords in the repo.
- `.gitignore` entries for credential file names, so they are not committed.
- `gwine-release.sh` refuses to commit a file that matches the same checks.

### Changed

- The version test also checks that the README's git examples name the tag for the current version, and that every CHANGELOG version is one rule step after the previous one.

## [0.3.6] - 2026-12-31

### Added

- Opt-in TCP keep-alive for Modbus TCP clients, off by default. With `with_keep_alive(true)`, requests reuse one open connection, as Python `keep_alive` does. A dropped connection is reopened on the next attempt.
- The OS keep-alive socket option is not set, because the standard library cannot set it without a dependency. Python sets it when keep-alive is on.

## [0.3.5] - 2026-12-31

### Added

- ES operation modes: `operation_modes`, `get_operation_mode` and `set_operation_mode` for general, off-grid, backup, eco, and the emulated eco charge and eco discharge. The AA55 steps and the ARM firmware 7 branches are the Python ones. Peak shaving is refused with `Unsupported`, and self use does nothing, as in Python.
- ES `get_ems_mode` and `set_ems_mode` return `Unsupported`, as the Python ES class raises for them.

## [0.3.4] - 2026-12-31

### Added

- ET operation modes: `operation_modes`, `get_operation_mode` and `set_operation_mode` for general, off-grid, backup, eco, peak shaving, self use, and the emulated eco charge and eco discharge modes. Eco charge and discharge rewrite the first eco-mode group and switch groups 2 to 4 off. The modes are listed as Python lists them, depending on the model.
- ET `get_ems_mode` and `set_ems_mode`. A zero power limit is not written, as in Python.
- `EcoGroup::blank` and `EcoGroup::set_schedule_type`, which Python's eco-mode sensors use before encoding a group.

## [0.3.3] - 2026-12-31

### Added

- ET `get_grid_export_limit` and `set_grid_export_limit` (register 47510, written with `write_setting`). A negative limit is ignored, as in Python.
- ET `get_ongrid_battery_dod` and `set_ongrid_battery_dod`, from `battery_discharge_depth` (register 45356). The depth is 100 minus the stored value, and values outside 0 to 100 are ignored, as in Python.

## [0.3.2] - 2026-12-31

### Added

- `Es::reset_inverter` restarts the inverter with the AA55 command `03 1D 00`. Python keeps this method private. The inverter is offline while it restarts.

## [0.3.1] - 2026-12-31

### Added

- ES `get_grid_export_limit` and `set_grid_export_limit` (AA55 command `03 35 02`). A negative limit is ignored and a limit above 65535 is an `InvalidValue`, as the Python hex format would otherwise send a longer value.
- ES `get_ongrid_battery_dod` and `set_ongrid_battery_dod`. The inverter stores 100 minus the depth at register `0x560`. Values outside 0 to 100 are ignored, as in Python.

## [0.3.0] - 2026-12-31

### Added

- ES `write_setting` for the base settings and the eco-mode and fast charging settings. Registers below 30000 are written with AA55 single or multi-register writes, and registers above 30000 with Modbus. A one-byte setting reads its register first so the other byte is kept.
- ES `write_setting("time", Value::Timestamp(...))` sets the inverter clock with the AA55 `03 02 06` command. The value is written as given, so the caller must supply UTC.
- `Inverter::write_setting` now writes ES settings, as well as ET and DT settings.

## [0.2.9] - 2026-12-31

### Added

- ES eco-mode settings: `eco_mode_1` to `eco_mode_4` for ES/EM/BP inverters. Groups 1 to 4 are 8-byte groups at registers 1793 to 1808, read over AA55. On ARM firmware 14 and later, the 12-byte schedules at 47547 and up replace them, read over Modbus, with the firmware gate from the Python library. The eco switches are settings too.
- ES `fast_charging` and `fast_charging_soc` settings, on ARM firmware 19 and later.
- `Es::read_setting` reads these from their own register, so a single eco group does not need the base settings reply.

### Changed

- `Es::new` takes a Modbus comm address. `0` means `0xF7`, the default in the Python library. Before, ES Modbus reads sent address `0`.
- `read_settings_data` on ES includes the eco-mode entries, which read as `null` because they are not in the base settings reply.

### Fixed

- AA55 responses now map offsets from the command's first register, so a read that starts at another register decodes its own reply. Before, the offset was the absolute register number. The base settings reply is unchanged because it starts at register 0.
- The Python library seeks an AA55 eco read to the absolute register, which lies past the reply. The port reads the group from its own reply instead. This is not checked against real hardware.

## [0.2.8] - 2026-12-31

### Added

- ET eco-mode settings: `eco_mode_1` to `eco_mode_4` (8-byte groups at registers 47515 to 47530, and 12-byte schedules at 47547 to 47567 on ARM firmware 19 and later) and `peak_shaving_mode` (ARM firmware 22 and later). `read_setting` returns them as `Value::Eco`, and `write_setting` writes them with a multi-register write.
- `Value::Eco` holds a parsed `EcoGroup`. `Codec::EcoV1` and `Codec::Schedule` read and encode it, with the same range checks as Python.
- The `goodwe read --json` output shows eco-mode values as text, such as `"7:0-18:30 Mon,Tue,Wed,Thu,Fri,Sat -50% On"`.

### Changed

- The ET firmware probes at 47547 and 47589 now add the eco-mode settings they gate, as Python does. Before this they only added the non-eco settings.

## [0.2.7] - 2026-12-31

### Added

- `eco` module: `EcoGroup` parses and builds the eco-mode group (8 bytes, `EcoModeV1`) and the schedule (12 bytes, `Schedule`, `EcoModeV2`, `PeakShavingMode`) from `goodwe/sensor.py`. It checks the same ranges as Python and gives the same text form.
- `EcoGroup::encode_charge`, `encode_discharge` and `encode_off` return the register bytes Python writes, and `to_bytes` returns the raw form of a parsed group.
- `decode_day_of_week` and `decode_months` (in `eco`) name the days and months in a bitmap as Python does.

## [0.2.6] - 2026-12-31

### Added

- DT settings: `Dt::settings`, `Dt::read_setting`, `Dt::read_settings_data`, `Dt::write_setting`, for the base settings and the single-phase or three-phase export limit. Like the Python library, `read_settings_data` stops at the first rejected setting and returns that error.
- `Dt::get_grid_export_limit` and `Dt::set_grid_export_limit`. A negative limit is ignored without an error, as in Python.
- `Dt::get_operation_mode`, `set_operation_mode`, `get_ems_mode`, `set_ems_mode`, `get_ongrid_battery_dod`, `set_ongrid_battery_dod` return `Unsupported`, as the Python DT class does. `operation_modes` is empty.
- `Inverter::write_setting` now writes DT settings as well as ET settings.

## [0.2.5] - 2026-12-31

### Added

- DT family (MS, D-NS, XS and GE PSB/PSC): `Dt` client on Modbus with default address 0x7F, ported from `goodwe/dt.py`. It reads device info (serial, firmware as `dsp1.dsp2.arm`, model name, with the Python fallback block), running data, the meter block and meter info, and `read_sensor`.
- DT running data includes the calculated PV and grid power values, and `house_consumption` as the absolute difference between PV and meter power. The meter block is switched off after the inverter rejects it.
- Single-phase models keep phase 1 sensors and use the watt export limit. Three-phase models use the percentage limit. MPPT models drop PV inputs they do not have.
- `dt_sensors` module, generated from `goodwe/dt.py` by `tools/gen_tables.py`.
- Discovery connects DT inverters instead of reporting them as unsupported.

### Changed

- The ET read and write helpers moved to `inverter.rs` (`read_sensor_value`, `write_sensor_value`, `read_register`, `write_register`) so that DT uses the same code.

## [0.2.4] - 2026-12-31

### Added

- `ET::write_setting` writes one ET setting by id or a raw `modbusN` register. A one-byte setting reads its register first so the other byte is kept. Writes change the inverter's configuration. Only ET settings are writable so far.
- Not yet ported: ES writes, the eco-mode settings for both families, and the export limit, operation mode, EMS mode and battery DoD operations.

## [0.2.3] - 2026-12-31

### Added

- `Sensor::encode` turns a value into the raw bytes for a sensor, as the Python `encode_value` does. Voltage and current are scaled by 10 and truncated toward zero. Integers and decimals are range-checked. `ByteH` and `ByteL` change one byte of the current register. Timestamps take six bytes from a `Timestamp` value or from `YYYY-MM-DD HH:MM[:SS]` text. Codecs without an encoder (enums, cell voltage, power) are `Unsupported`, as in Python.
- `InverterError::InvalidValue`, for a value that is out of range or of the wrong type for its register.

## [0.2.2] - 2026-12-31

### Added

- `consecutive_failures()` on `Et`, `Es`, `Inverter` and `InverterProtocol`. It counts requests in a row that got no valid reply, and resets on the next success. This is the Python `_consecutive_failures_count`. Rejections from the inverter do not count.
- Python's `MaxRetriesException` is defined in `goodwe/exceptions.py` but never raised in 0.4.10. Retries that run out are reported as `RequestFailed`, as in Python, so no variant was added for it.

## [0.2.1] - 2026-12-31

### Added

- ES settings: `Es::read_setting` reads one base setting, and `Es::read_settings_data` (already present) reads them all. `time` returns the current time in UTC. Python returns local time, which the standard library cannot provide. `modbusN` reads a raw register.
- `Inverter::settings`, `Inverter::read_setting` and `Inverter::read_settings_data`, for both families.
- Not yet ported for ES: the eco-mode settings (`eco_mode_1` to `eco_mode_4`) and `fast_charging` and `fast_charging_soc`. They are listed in `src/es_sensors.rs`.

## [0.2.0] - 2026-12-31

### Added

- ET settings: `ET::settings`, `ET::read_setting` and `ET::read_settings_data`, ported from `et.py`. These cover the base settings (Modbus 45127 and up) and the settings for ARM firmware 19 and 22. The firmware settings are added only when the inverter answers their registers, as in the Python library. A setting the inverter rejects is removed from the list.
- `ET::read_setting` also reads raw registers with `modbusN`.
- Not yet ported for ET: the eco-mode settings (`eco_mode_1` to `eco_mode_4`, `eco_mode_1_switch` etc. in `EcoModeV1`/`EcoModeV2` form) and the peak-shaving mode setting. The generator lists them in the header of `src/et_sensors.rs`.

## [0.1.9] - 2026-12-31

### Added

- `ET::read_sensor` and `Es::read_sensor` (and `Inverter::read_sensor`) read one value by id, as the Python `read_sensor` does. ET reads only that sensor's registers. A sensor the inverter rejects reads as `null`, and an unknown id is an error. ES reads the running data and takes the id.
- `modbusN` ids read one raw holding register as a signed 16-bit value, for example `modbus35101`.
- Calculated sensors (such as `ppv`) are read through the running data, since they have no registers of their own.

## [0.1.8] - 2026-12-31

### Added

- `Sensor::size`: the number of bytes each sensor reads, from the Python sensor class (`size_`). 0 for calculated sensors. `Apparent4` and `Reactive4` keep Python's declared size of 2, although they read 4 bytes.

## [0.1.7] - 2026-12-31

### Fixed

- When one read returns the same sensor id twice, such as `meter_e_total_exp` in the plain and extended meter blocks, the value is now the last one read, as in the Python library. Before, the first value was kept.

## [0.1.6] - 2026-12-31

### Added

- ET meter blocks: `ET::meter_sensors` and the meter read on block 0x8CA0. Extended meter blocks are read on 745 platform and 15 kW and larger models. Single-phase models keep only the L1 meter values. Rejected blocks are dropped and not tried again.
- ET second battery blocks (0x9858 and 0x89BE): `ET::battery2_sensors` and `ET::battery2_extended_sensors`. Read on models with two batteries or 25 kW and larger.
- ET MPPT block (0x89E5): `ET::mppt_sensors`. Read on 745 platform and 15 kW and larger models.
- `Codec::Apparent4`, `Codec::Reactive4` (signed 4 bytes) and `Codec::Float4(scale)` (IEEE float divided by the scale), used by the meter sensors.
- `Inverter::sensors` lists all ET blocks, so the CLI can name meter and MPPT values.

## [0.1.5] - 2026-12-31

### Added

- `modes` module with `OperationMode`, `EmsMode` and `ScheduleType`, ported from the Python enums. They have `from_code`/`code` (or `detect`) and the schedule power conversions and range checks.

## [0.1.4] - 2026-12-31

### Added

- `examples/read.rs`: a runnable example that reads runtime values (`cargo run --example read -- <host> [port]`).
- Crate documentation with a usage example, shown by `cargo doc`.
- README.md section "Using the crate" on depending on it from git, from a local path, or with `cargo add`.
- `Cargo.toml` names the repository and adds keywords and categories. The crate is still not published to crates.io.

## [0.1.3] - 2026-12-31

### Fixed

- `goodwe read` and `goodwe search` panicked with "Broken pipe" when their output was piped into a command that exits early, such as `head`. A closed pipe now ends the program quietly.

## [0.1.2] - 2026-12-31

### Changed

- README.md now states what has been tested. The ET family has been tested against one real inverter (model `GWGWGW`) over Modbus/TCP. The ES family has only been tested against fake dongles. DT is not implemented.
- README.md has an obfuscated example of `goodwe read` output, taken from the real ET inverter.
- README.md library and CLI sections describe `connect()` returning `Inverter`, and ES support.

## [0.1.1] - 2026-12-31

### Added

- Tests for `Es::read_settings_data` against the fake ES dongle. The base settings were implemented in 0.0.9 but not covered by a test until now.

## [0.1.0] - 2026-12-31

### Added

- `Inverter` enum with an `Et` or `Es` client. It has `family`, `device_info`, `sensors` (runtime and battery) and `read_runtime_data`.
- The `goodwe read` and `goodwe read --json` commands work for ES inverters too.

### Changed

- `connect()` returns an `Inverter` rather than an `Et`. ES inverters are now connected and read rather than reported as unsupported. DT inverters are still reported as unsupported.

## [0.0.9] - 2026-12-31

### Added

- `es` module: `Es` client for ES/EM/BP inverters (platform 105). It uses AA55 framing over UDP, not Modbus. `read_device_info` reads the model, serial number and firmware (DSP and ARM versions). `read_runtime_data` reads the 57 running-data sensors. The calculated values `ppv1`, `ppv2`, `ppv`, `ibattery1`, `pbattery1`, `pgrid`, `plant_power` and `house_consumption` are computed as in the Python library.
- `es_sensors` module: the ES running-data definitions and base settings definitions, generated from `goodwe/es.py` by `tools/gen_tables.py`. The generator also now emits `Decimal` sensors.
- `Sensor` codec `Decimal`: a signed 2-byte value divided by a scale.
- `DeviceInfo` is shared by the ET and ES clients (`goodwe::inverter::DeviceInfo`).
- `Es::read_settings_data` reads the base settings (AA55 command `01 09 00`), such as capacity, charge voltage and export limit.
- Not yet ported for ES: the eco-mode and schedule settings (Modbus registers 1793+ and 47547+) and all write operations.

## [0.0.8] - 2026-12-31

### Fixed

- Battery cell voltages (`battery_max_cell_voltage`, `battery_min_cell_voltage`) were computed as two divisions and showed float noise, such as `3.3539999999999996 V`. They are now scaled once, so 3354 reads as `3.354 V`.

## [0.0.7] - 2026-12-31

### Fixed

- Identification strings padded with NUL bytes, such as the model name `GWGWGW` reported by a real ET inverter, were decoded as UTF-16 and shown as CJK characters. ASCII text followed only by NUL padding is now decoded as ASCII. This also fixes the model name, serial number and firmware fields in `read`.

## [0.0.6] - 2026-12-31

### Added

- `LICENSE.md`: the MIT licence from the Python `goodwe` package (0.4.10), copied unchanged. The crate is licensed under MIT, and `Cargo.toml` and the README say so.

## [0.0.5] - 2026-12-31

### Added

- `goodwe` command line tool (`src/bin/goodwe.rs`):
  - `goodwe read <host>` prints the device details and every runtime sensor value, as text or with `--json`.
  - `goodwe search` broadcasts the discovery request and prints each reply, as text or with `--json`.
  - Options `--port`, `--comm-addr`, `--timeout`, `--retries`, `--json`, `--help` and `--version`.
- `Et::battery_sensors()` gives the battery sensor definitions alongside `Et::sensors()`.
- JSON output shapes are documented in README.md.

## [0.0.4] - 2026-12-31

### Added

- `discovery` module: `probe` runs the AA55 discovery command (`01 02 00`) and reads the model and serial number; `family_of` maps a serial number to ET, ES or DT.
- `connect(host, port, comm_addr, timeout, retries)` returns an `Et` client. On port 8899 it probes first. ES and DT inverters are reported as `InverterError::Unsupported`, since those families are not ported yet.
- `search_inverters(timeout)` broadcasts `WIFIKIT-214028-READ` to `255.255.255.255:48899` and returns every reply received within the timeout. The Python version returns only the first reply.
- `InverterError::Unsupported` for inverters whose family is not ported yet.

## [0.0.3] - 2026-12-31

### Added

- `et` module: `Et` client for ET/EH/BT/BH inverters (platforms 205, 745, 753) with `read_device_info` (identification, rated power, firmware), `read_runtime_data` (running block 35100 and, when the inverter reports a battery, battery block 37000) and `sensors()`.
- Sensors that do not apply to a model are removed as in the Python library: PV3 and PV4 below 15 kW (unless a 4-MPPT model), and L2/L3 sensors on single-phase models.
- `et_sensors` module: the 98 running and 26 battery sensor definitions, generated from `goodwe/et.py` by `tools/gen_tables.py`.
- Calculated ET values: `ppv` (total PV power), `grid_in_out` (import/export code and label) and `house_consumption`.

## [0.0.2] - 2026-12-31

### Added

- `sensor` module: `Sensor`, `Codec` (one variant per Python sensor class), `Kind`, `Value` and `Timestamp`, with decoders for voltage, current, frequency, power, energy, temperature, integers, timestamps, enum labels and bitmaps. Undefined register markers are handled as in the Python library.
- `tables` module: label tables from `goodwe/const.py`, generated by `tools/gen_tables.py`.
- `model` module: serial-number model tags and detection helpers from `goodwe/model.py`.
- `inverter` module: `RuntimeData`, `map_response` and `decode_text` (identification strings).
- `Sensor`, `Codec`, `Kind`, `Value` and `RuntimeData` are re-exported from the crate root.

## [0.0.1] - 2026-12-31

### Added

- Rust crate `gwine` (library `goodwe`), a port of the Python `goodwe` library, starting with its protocol layer.
- `modbus` module: Modbus CRC-16, RTU and TCP request builders for read, write and write-multiple, and response validation with partial-fragment detection and exception reporting.
- `protocol` module: AA55 framing, `ProtocolCommand` and `ProtocolResponse` (framing trim and register-address cursor), and `InverterProtocol` with a blocking UDP transport (port 8899) and Modbus/TCP transport (other ports), including retries and fragment reassembly.
- `exceptions` module: `InverterError` with `RequestRejected`, `RequestFailed`, `PartialResponse` and `Io` variants.
