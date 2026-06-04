# Changelog

## 0.3.0 - 2026-06-04

### Added

- Async flash progress forwarding through
  `AsyncJLink::flash_file_with_progress_events`.
- Structured `FlashProgress` events exported from the library API.
- `JLink::set_rtt_telnet_port` and `AsyncJLink::set_rtt_telnet_port`, implemented
  through SEGGER `JLINKARM_ExecCommand("SetRTTTelnetPort <port>")`.
- `jlink_cli async-connect` for smoke testing the Tokio actor API and J-Link
  Remote Server/IP path used by downstream async tools.

### Changed

- Flash progress callbacks can now be handled programmatically instead of always
  printing directly to stdout.

## 0.2.0 - 2026-05-30

### Added

- J-Link device database helpers and native SEGGER target-device picker support.
- Additional CLI commands for listing and selecting known target devices.

## 0.1.0 - 2026-05-30

Initial public pre-1.0 release.

### Added

- Dynamic loading of the SEGGER J-Link shared library.
- USB J-Link probe discovery and probe selection by serial number.
- J-Link Remote Server/IP selection through `OpenOptions::ip_addr` and the
  `jlink_cli --ip` option.
- Target connection helpers for SWD/JTAG with automatic, adaptive, and fixed
  kHz speeds.
- Flash, verify, erase, and reset operations.
- Memory read/write helpers.
- RTT start/read/write/stop helpers.
- Optional Tokio actor API behind the `tokio` feature.
- `jlink_cli` command-line tool behind the `cli` feature.
- Safer library lookup defaults. Relative library names are only used when
  `JLINK_ALLOW_RELATIVE_LIB=1` is set.
- MIT license.

### Notes

- This is a `0.1.x` API. It is intended for local production tooling, but the
  Rust API can still change before `1.0`.
- Downstream tools should pin an exact crate version or git revision.
