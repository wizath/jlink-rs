use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use jlink_rs::jlink::{
    default_library_candidates, ConnectSpeed, JLink, JLinkDeviceInfo, JLinkHost, OpenOptions,
    TargetInterface,
};
#[cfg(feature = "tokio")]
use jlink_rs::AsyncJLink;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "jlink-cli")]
#[command(about = "Example CLI for jlink-rs (list/connect/flash/erase/reset/rtt)")]
struct Cli {
    #[arg(long)]
    lib: Option<PathBuf>,
    #[arg(long)]
    sn: Option<u32>,
    #[arg(long)]
    ip: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    List,
    Devices {
        filter: Option<String>,
    },
    DeviceInfo {
        name: String,
    },
    PickDevice,
    Connect {
        #[arg(long)]
        chip: String,
        #[arg(long, value_enum, default_value_t = IfaceArg::Swd)]
        iface: IfaceArg,
        #[arg(long, default_value = "4000")]
        speed: String,
    },
    #[cfg(feature = "tokio")]
    AsyncConnect {
        #[arg(long)]
        chip: String,
        #[arg(long, value_enum, default_value_t = IfaceArg::Swd)]
        iface: IfaceArg,
        #[arg(long, default_value = "4000")]
        speed: String,
    },
    Erase {
        #[arg(long)]
        chip: String,
    },
    Flash {
        #[arg(long)]
        chip: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long, default_value = "0x0", value_parser = parse_u32)]
        addr: u32,
        #[arg(long, default_value_t = false)]
        verify: bool,
        #[arg(long, default_value_t = false)]
        no_progress: bool,
    },
    Verify {
        #[arg(long)]
        chip: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long, default_value = "0x0", value_parser = parse_u32)]
        addr: u32,
    },
    Reset {
        #[arg(long)]
        chip: String,
        #[arg(long, default_value_t = 0)]
        delay_ms: u32,
        #[arg(long, default_value_t = true)]
        halt: bool,
    },
    Rtt {
        #[arg(long)]
        chip: String,
        #[arg(long, default_value_t = 0)]
        channel: u32,
        #[arg(long, default_value_t = 64)]
        chunk: usize,
        #[arg(long, default_value_t = 250)]
        poll_ms: u64,
        #[arg(long, default_value_t = 0)]
        seconds: u64,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum IfaceArg {
    Swd,
    Jtag,
}

impl IfaceArg {
    fn to_target(self) -> TargetInterface {
        match self {
            Self::Swd => TargetInterface::Swd,
            Self::Jtag => TargetInterface::Jtag,
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    #[cfg(feature = "tokio")]
    if let Command::AsyncConnect { chip, iface, speed } = &cli.command {
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        runtime.block_on(async {
            let (jlink, loaded_from) =
                AsyncJLink::from_candidates(default_library_candidates(cli.lib.clone())).await?;
            println!("Loaded {}", loaded_from.display());
            println!("DLL version raw: {}", jlink.dll_version_raw().await?);
            jlink
                .open(OpenOptions {
                    serial_no: cli.sn,
                    ip_addr: cli.ip.clone(),
                })
                .await?;
            jlink
                .connect_target(chip, parse_speed(speed)?, iface.to_target(), true)
                .await?;
            println!("Async connected to {}", chip);
            jlink.shutdown().await?;
            anyhow::Ok(())
        })?;
        return Ok(());
    }

    let candidates = default_library_candidates(cli.lib.clone());
    let (mut jlink, loaded_from) = JLink::from_candidates(&candidates)?;
    println!("Loaded {}", loaded_from.display());
    println!("DLL version raw: {}", jlink.dll_version_raw());

    match &cli.command {
        Command::List => {
            // Always enumerate first; filtering by SN is done client-side so a bad SN
            // does not prevent probe discovery.
            jlink.open(OpenOptions::default())?;
            let host = if cli.ip.is_some() {
                JLinkHost::Ip
            } else {
                JLinkHost::UsbOrIp
            };
            let mut emus = jlink.list_connected_emulators(host)?;
            if let Some(sn) = cli.sn {
                emus.retain(|e| e.serial_number == sn);
            }
            if emus.is_empty() {
                println!("No J-Links found");
            } else {
                for e in emus {
                    println!(
                        "SN={} Product={} FW={}",
                        e.serial_number,
                        e.product_string(),
                        e.fw_string()
                    );
                }
            }
            jlink.close();
        }
        Command::Devices { filter } => {
            let devices = if let Some(filter) = filter {
                jlink.find_devices(filter)?
            } else {
                jlink.list_devices()?
            };
            for device in devices {
                println!(
                    "{}\t{}\tflash=0x{:08x}/{}\tram=0x{:08x}/{}",
                    device.name,
                    device.manufacturer.as_deref().unwrap_or("-"),
                    device.flash_addr,
                    device.flash_size,
                    device.ram_addr,
                    device.ram_size
                );
            }
        }
        Command::DeviceInfo { name } => {
            let device = jlink.device_info_by_name(name)?;
            print_device_info(&device);
        }
        Command::PickDevice => {
            let device = jlink.select_device_dialog()?;
            print_device_info(&device);
        }
        Command::Connect { chip, iface, speed } => {
            open_selected(&mut jlink, &cli)?;
            connect_common(&jlink, chip, *iface, speed)?;
            println!("Connected to {}", chip);
            jlink.close();
        }
        #[cfg(feature = "tokio")]
        Command::AsyncConnect { .. } => unreachable!(),
        Command::Erase { chip } => {
            open_selected(&mut jlink, &cli)?;
            connect_common(&jlink, chip, IfaceArg::Swd, "4000")?;
            let res = jlink.erase_chip()?;
            println!("Erase done: {}", res);
            jlink.close();
        }
        Command::Flash {
            chip,
            file,
            addr,
            verify,
            no_progress,
        } => {
            open_selected(&mut jlink, &cli)?;
            connect_common(&jlink, chip, IfaceArg::Swd, "4000")?;
            let bytes = if *no_progress {
                jlink.flash_file(file, *addr)?
            } else {
                jlink.flash_file_with_progress(file, *addr)?
            };
            println!("Flash done, bytes reported: {}", bytes);
            if *verify {
                verify_file(&jlink, file, *addr)?;
                println!("Verify done.");
            }
            jlink.close();
        }
        Command::Verify { chip, file, addr } => {
            open_selected(&mut jlink, &cli)?;
            connect_common(&jlink, chip, IfaceArg::Swd, "4000")?;
            verify_file(&jlink, file, *addr)?;
            println!("Verify done.");
            jlink.close();
        }
        Command::Reset {
            chip,
            delay_ms,
            halt,
        } => {
            open_selected(&mut jlink, &cli)?;
            connect_common(&jlink, chip, IfaceArg::Swd, "4000")?;
            jlink.reset_target(*delay_ms, *halt)?;
            println!("Reset done (halt_after_reset={})", halt);
            jlink.close();
        }
        Command::Rtt {
            chip,
            channel,
            chunk,
            poll_ms,
            seconds,
        } => {
            open_selected(&mut jlink, &cli)?;
            connect_common(&jlink, chip, IfaceArg::Swd, "4000")?;
            jlink.rtt_start(None)?;
            let follow = *seconds == 0;
            println!(
                "RTT started. Reading channel {} {}...",
                channel,
                if follow {
                    "(follow mode, Ctrl+C to stop)"
                } else {
                    "for fixed duration"
                }
            );

            let running = Arc::new(AtomicBool::new(true));
            if follow {
                let flag = Arc::clone(&running);
                ctrlc::set_handler(move || {
                    flag.store(false, Ordering::SeqCst);
                })?;
            }

            let loops = if follow || *poll_ms == 0 {
                u64::MAX
            } else {
                ((*seconds * 1000) / *poll_ms).max(1)
            };
            for _ in 0..loops {
                if follow && !running.load(Ordering::SeqCst) {
                    break;
                }
                let data = jlink.rtt_read(*channel, *chunk)?;
                if !data.is_empty() {
                    print!("{}", String::from_utf8_lossy(&data));
                    io::stdout().flush()?;
                }
                thread::sleep(Duration::from_millis(*poll_ms));
            }

            jlink.rtt_stop()?;
            println!("\nRTT stopped.");
            jlink.close();
        }
    }

    Ok(())
}

fn verify_file(jlink: &JLink, file: &PathBuf, addr: u32) -> Result<()> {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "bin" {
        jlink.verify_file_segger(file, Some(addr))?;
        return Ok(());
    }

    if ext == "hex" {
        jlink.verify_file_segger(file, None)?;
        return Ok(());
    }

    let _ = fs::metadata(file)?;
    anyhow::bail!(
        "Verify supports .bin and .hex only. Unsupported file: {}",
        file.display()
    );
}

fn print_device_info(device: &JLinkDeviceInfo) {
    println!("Index: {}", device.index);
    println!("Name: {}", device.name);
    println!(
        "Manufacturer: {}",
        device.manufacturer.as_deref().unwrap_or("-")
    );
    println!("Core: {} (id=0x{:08x})", device.core, device.core_id);
    println!(
        "Flash: addr=0x{:08x} size={}",
        device.flash_addr, device.flash_size
    );
    println!(
        "RAM: addr=0x{:08x} size={}",
        device.ram_addr, device.ram_size
    );
    if !device.flash_areas.is_empty() {
        println!("Flash areas:");
        for area in &device.flash_areas {
            println!("  0x{:08x} {}", area.addr, area.size);
        }
    }
    if !device.ram_areas.is_empty() {
        println!("RAM areas:");
        for area in &device.ram_areas {
            println!("  0x{:08x} {}", area.addr, area.size);
        }
    }
}

fn open_selected(jlink: &mut JLink, cli: &Cli) -> Result<()> {
    jlink.open(OpenOptions {
        serial_no: cli.sn,
        ip_addr: cli.ip.clone(),
    })?;
    Ok(())
}

fn connect_common(jlink: &JLink, chip: &str, iface: IfaceArg, speed: &str) -> Result<()> {
    let tif = match iface {
        IfaceArg::Swd => TargetInterface::Swd,
        IfaceArg::Jtag => TargetInterface::Jtag,
    };
    let speed = parse_speed(speed)?;
    jlink.connect_target(chip, speed, tif, true)?;
    Ok(())
}

fn parse_speed(s: &str) -> Result<ConnectSpeed> {
    let s = s.trim().to_ascii_lowercase();
    if s == "auto" {
        return Ok(ConnectSpeed::Auto);
    }
    if s == "adaptive" {
        return Ok(ConnectSpeed::Adaptive);
    }
    let khz: u32 = s.parse()?;
    Ok(ConnectSpeed::Khz(khz))
}

fn parse_u32(s: &str) -> Result<u32, String> {
    let st = s.trim();
    if let Some(hex) = st.strip_prefix("0x").or_else(|| st.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).map_err(|e| e.to_string())
    } else {
        st.parse::<u32>().map_err(|e| e.to_string())
    }
}
