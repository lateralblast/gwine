# TODO

Status: `[ ]` open, `[~]` in progress, `[x]` done.

## Open

- [ ] Test the ES/EM/BP family against a real ES, EM or BP inverter. It has only been tested against fake dongles.
- [ ] Test the DT/MS/D-NS/XS family against a real DT inverter. It has only been tested against a fake inverter.
- [ ] Test every write on a bench inverter: `write_setting`, export limit, battery DoD, operation mode, EMS mode, and the ES restart (`reset_inverter`). The byte sequences come from Python, but no device has confirmed them.
- [ ] Check ES eco-mode reads at registers 1793 to 1808. The port decodes each group from its own AA55 reply, where Python seeks past the reply. Compare against the inverter's app.
- [ ] Decide whether `read_settings_data` on ES should list eco-mode entries as `null`, or leave them out as the Python reply does.
- [ ] Decide whether the `time` setting should be written in local time, as Python does, or in UTC as the read returns.
- [ ] Set the OS keep-alive option on TCP connections. The standard library cannot do this without a dependency, so this needs a decision on adding one.
- [ ] `connect()` on the default port 8899 fails at 192.168.11.16: UDP gets "connection refused", although the dongle's search reply advertises port 8899. It works on `--port 502`. Decide whether `connect()` should fall back to 502 automatically.
- [ ] Check the rated power of 192.168.11.16 (reads 16384 W, serial `59999NAH25AL2723`, model `GWGWGW`). Confirm against the inverter label.

## Done

- [x] Credential check: `no_credentials_in_the_repo` test, credential file names in `.gitignore`, and the release script refuses credentials (0.3.7).
- [x] `set_operation_mode` and `set_ems_mode` with the eco-mode and schedule encodings, for ET and ES (0.3.4, 0.3.5).
- [x] TCP keep-alive for Modbus TCP, opt-in with `with_keep_alive` (0.3.6). The OS keep-alive option is not set (std has no API for it).
- [x] Blocking API kept; no async feature (decision recorded in RESEARCH.md).
- [x] ES operation modes, and the EMS mode refusal that Python raises (0.3.5). All write operations are now ported.
- [x] ET operation mode, eco charge and discharge, and EMS mode writes (0.3.4).
- [x] ET export limit and battery DoD writes (0.3.3).
- [x] ES inverter restart (`reset_inverter`, 0.3.2).
- [x] ES export limit and battery DoD writes (0.3.1).
- [x] ES `write_setting` for settings and the clock, AA55 and Modbus writes (0.3.0).
- [x] ES eco-mode settings (`eco_mode_1` to `eco_mode_4`, switches), `fast_charging` and `fast_charging_soc`, and the ES comm address default `0xF7` (0.2.9).
- [x] ET eco-mode settings and peak-shaving mode, and the 47547 and 47589 firmware probes that add them (0.2.8).
- [x] Eco-mode group and schedule codec (`eco` module, `EcoGroup`): parsing, range checks, encoders, day and month names (0.2.7).
- [x] DT/MS/D-NS/XS family: device info, running and meter data, settings, export limit (0.2.5, 0.2.6).
- [x] `Sensor::encode` for the writable codecs, and `ET::write_setting` for ET settings (0.2.3, 0.2.4).
- [x] Consecutive failure counter (`consecutive_failures`) to match the Python `RequestFailedException` count (0.2.2).
- [x] ES settings reads: `read_setting` (base settings, `time`, `modbusN`) and the `Inverter` wrappers (0.2.1).
- [x] ET settings reads: base, ARM firmware 19 and 22 settings, `read_setting` and `read_settings_data` (0.2.0).
- [x] Single-sensor reads (`read_sensor`, `modbusN`) for ET and ES (0.1.8, 0.1.9). Sensor byte sizes are in the sensor definitions.
- [x] Port the ET meter (plain and extended blocks), battery 2 (plus extended) and MPPT blocks, with the model flags and fallbacks from `et.py` (0.1.6). Duplicate ids keep the last value (0.1.7).
- [x] Port the operation, EMS and schedule enums (`OperationMode`, `EmsMode`, `ScheduleType`) (0.1.5).
- [x] Document how to use the crate from git, a path, or `cargo add`, add `examples/read.rs` and crate docs (0.1.4). Still not published to crates.io.
- [x] Port the ES/EM/BP family, read only: device info, running data, base settings and the calculated values, plus `connect()` and `read` for ES inverters (0.0.9 to 0.1.1). README.md documents the ES family as untested on real hardware (0.1.2).
- [x] Check `read` against a real ET inverter at 192.168.11.16 over Modbus/TCP (port 502). Found and fixed the NUL-padded text bug (0.0.7) and the cell voltage scaling (0.0.8).
- [x] Add `LICENSE.md` with the MIT licence from the original package, and state MIT in `Cargo.toml` and the README (0.0.6).
- [x] Add a `goodwe read --json` and `goodwe search --json` output shape and document both in README.md (0.0.5).
- [x] Add the `goodwe` command line tool with `read` and `search` (0.0.5).
- [x] Port discovery: AA55 probe on port 8899, family detection from serial number tags, `connect()`, and `search_inverters()` broadcast (0.0.4).
- [x] Port device info (`read_device_info`) and the ET running-data block 35100 plus battery block 37000, with model-specific sensor filtering (0.0.3).
- [x] Port the sensor framework from `sensor.py` and the label tables from `const.py`, with model tags from `model.py` (0.0.2).
- [x] Port the protocol layer: Modbus RTU/TCP framing, CRC-16, AA55 framing, response validation, UDP and TCP transports with retries (0.0.1).
