# jlink-rs

Lightweight Rust wrapper around the SEGGER J-Link shared library (`dylib`/`so`/`dll`).

Design goal: keep it small and practical for production flashing workflows.

## Stability

Current crate version: `0.3.x`.

The library is usable for local production tooling, but the Rust API is still
pre-1.0 and may change while the wrapper settles. Pin an exact version or git
revision in downstream tools. The current API surface intentionally exposes only
the J-Link operations needed by flashing, reset, memory helpers, RTT, and
J-Link Remote Server/IP workflows.

## Features

- Dynamic loading of SEGGER J-Link library
- J-Link probe discovery
- USB serial number and J-Link Remote Server/IP selection
- Open/close session and connect to target
- Flash/erase/reset operations
- Flash progress callback support
- Programmatic flash progress events for async users
- Memory read/write helpers
- RTT start/read/write/stop helpers
- RTT Telnet server port configuration through SEGGER DLL command support
- Optional Tokio actor wrapper behind the `tokio` feature
- CLI tool (`jlink_cli`) for everyday usage

## Requirements

- SEGGER J-Link software installed on host machine
- Access to J-Link hardware (USB permissions on Linux/macOS as needed)
- Rust toolchain (edition 2021 project)

## Library Loading

Library path resolution priority:

1. Explicit `--lib` / explicit path passed to API
2. `JLINK_LIB` environment variable
3. Platform-specific absolute candidates
4. Relative library names only if `JLINK_ALLOW_RELATIVE_LIB=1`

This keeps default behavior safer (avoids accidental cwd library loading).

## CLI Usage

Main binary:

```bash
cargo run --features cli --bin jlink_cli -- --help
```

Examples:

```bash
# List probes
cargo run --features cli --bin jlink_cli -- list

# List probes and filter by serial number
cargo run --features cli --bin jlink_cli -- --sn 1051274612 list

# Connect through J-Link Remote Server / IP tunnel
cargo run --features cli --bin jlink_cli -- --ip 192.168.1.10:19020 connect --chip NRF9151_XXCA

# Connect to target
cargo run --features cli --bin jlink_cli -- --sn 1051274612 connect --chip NRF9151_XXCA

# Erase
cargo run --features cli --bin jlink_cli -- --sn 1051274612 erase --chip NRF9151_XXCA

# Flash
cargo run --features cli --bin jlink_cli -- --sn 1051274612 flash --chip NRF9151_XXCA --file ./firmware.hex

# Flash with verify
cargo run --features cli --bin jlink_cli -- --sn 1051274612 flash --chip NRF9151_XXCA --file ./firmware.bin --verify --addr 0x0

# Standalone verify (.bin/.hex)
cargo run --features cli --bin jlink_cli -- --sn 1051274612 verify --chip NRF9151_XXCA --file ./firmware.bin --addr 0x0
cargo run --features cli --bin jlink_cli -- --sn 1051274612 verify --chip NRF9151_XXCA --file ./firmware.hex

# Reset (halts after reset by default)
cargo run --features cli --bin jlink_cli -- --sn 1051274612 reset --chip NRF9151_XXCA

# RTT follow mode (Ctrl+C to stop)
cargo run --features cli --bin jlink_cli -- --sn 1051274612 rtt --chip NRF9151_XXCA --channel 0
```

## Manual Smoke Tests

Run these before cutting a release that will be used by hardware-facing tools:

```bash
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings

# USB probe path
cargo run --features cli --bin jlink_cli -- list
cargo run --features cli --bin jlink_cli -- --sn <SN> connect --chip <CHIP>
cargo run --features cli --bin jlink_cli -- --sn <SN> rtt --chip <CHIP> --seconds 3

# J-Link Remote Server / IP path
cargo run --features cli --bin jlink_cli -- --ip <HOST:19020> connect --chip <CHIP>
cargo run --features cli,tokio --bin jlink_cli -- --ip <HOST:19020> async-connect --chip <CHIP>
```

Flash/erase/reset smoke tests are intentionally manual because they modify the
target.

## Rust API

Module:

```rust
use jlink_rs::jlink::*;
```

### Quick Start

```rust
use anyhow::Result;
use jlink_rs::jlink::{
    default_library_candidates, ConnectSpeed, JLink, OpenOptions, TargetInterface,
};

fn main() -> Result<()> {
    let candidates = default_library_candidates(None);
    let (mut jlink, loaded_from) = JLink::from_candidates(&candidates)?;
    println!("Loaded {}", loaded_from.display());

    jlink.open(OpenOptions {
        serial_no: Some(1051274612),
        ip_addr: None,
    })?;
    jlink.connect_target("NRF9151_XXCA", ConnectSpeed::Auto, TargetInterface::Swd, true)?;

    jlink.flash_file_with_progress("./firmware.hex", 0x0000_0000)?;
    jlink.reset_target(0, true)?;
    jlink.close();
    Ok(())
}
```

### Main Types

- `JLink`: session object and API entrypoint
- `OpenOptions { serial_no: Option<u32>, ip_addr: Option<String> }`
- `TargetInterface::{Swd, Jtag}`
- `ConnectSpeed::{Auto, Adaptive, Khz(u32)}`
- `JLinkHost::{Usb, Ip, UsbOrIp}`
- `JLinkConnectInfo`: probe descriptor returned by discovery

### Core Methods

Lifecycle and connection:

- `JLink::from_path(path)`
- `JLink::from_candidates(candidates)`
- `open(options)`
- `close()`
- `connect_target(chip, speed, interface, halt)`
- `opened()`, `connected()`, `target_connected()`

Probe listing:

- `list_connected_emulators(host)`

Flash and reset:

- `erase_chip()`
- `flash_file(path, addr)`
- `flash_file_with_progress(path, addr)`
- `verify_file_segger(path, addr)`
- `reset_target(delay_ms, halt_after_reset)`
- `set_rtt_telnet_port(port)`

Memory:

- `memory_read8(addr, len)`
- `memory_read32(addr, words)`
- `memory_write32(addr, data)`

RTT:

- `rtt_start(block_address)`
- `rtt_read(channel, chunk)`
- `rtt_write(channel, data)`
- `rtt_stop()`

Low-level command:

- `exec_command("...")`

## Async API

Enable the `tokio` feature to use `AsyncJLink`. It owns a synchronous `JLink`
inside one dedicated blocking worker and serializes commands through a bounded
channel. Call `shutdown().await` during clean shutdown when possible; dropping
the handle closes the command channel, but explicit shutdown gives the worker a
chance to close the J-Link session deterministically.

## Notes

- Verify uses SEGGER commands via `JLINKARM_ExecCommand`.
- Library API returns typed `JlinkResult<T>` / `JlinkError`.
- The wrapper assumes SEGGER's C ABI as exported by the installed J-Link shared
  library. Optional symbols are detected at load time and produce configuration
  errors when an unsupported operation is called.
