use crate::jlink::{
    default_library_candidates, ConnectSpeed, FlashProgress, JLink, JlinkError, JlinkErrorDomain,
    JlinkResult, OpenOptions, TargetInterface,
};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

type Response<T> = oneshot::Sender<JlinkResult<T>>;

enum Command {
    DllVersionRaw(Response<i32>),
    Open {
        options: OpenOptions,
        reply: Response<()>,
    },
    Close {
        reply: Response<()>,
    },
    ConnectTarget {
        chip_name: String,
        speed: ConnectSpeed,
        interface: TargetInterface,
        verbose: bool,
        reply: Response<()>,
    },
    ResetTarget {
        delay_ms: u32,
        halt_after_reset: bool,
        reply: Response<()>,
    },
    FlashFile {
        path: PathBuf,
        addr: u32,
        progress: bool,
        progress_tx: Option<mpsc::UnboundedSender<FlashProgress>>,
        reply: Response<i32>,
    },
    EraseChip {
        reply: Response<i32>,
    },
    SetRttTelnetPort {
        port: u16,
        reply: Response<()>,
    },
    RttStart {
        block_address: Option<u32>,
        reply: Response<()>,
    },
    RttStop {
        reply: Response<()>,
    },
    RttRead {
        buffer_index: u32,
        num_bytes: usize,
        reply: Response<Vec<u8>>,
    },
    RttWrite {
        buffer_index: u32,
        data: Vec<u8>,
        reply: Response<usize>,
    },
    Shutdown {
        reply: Response<()>,
    },
}

/// Tokio-facing actor wrapper for the blocking SEGGER J-Link API.
///
/// `AsyncJLink` does not make the SEGGER DLL itself non-blocking. Instead it
/// owns a synchronous [`JLink`] inside a dedicated Tokio blocking worker and
/// serializes all operations through a bounded command channel.
pub struct AsyncJLink {
    tx: mpsc::Sender<Command>,
    join: tokio::task::JoinHandle<()>,
}

impl AsyncJLink {
    /// Loads the first matching J-Link library candidate and starts the worker.
    ///
    /// # Errors
    ///
    /// Returns an error when no J-Link library can be loaded, or when the
    /// worker cannot report its startup result.
    pub async fn from_candidates(candidates: Vec<PathBuf>) -> JlinkResult<(Self, PathBuf)> {
        let (tx, rx) = mpsc::channel(64);
        let (ready_tx, ready_rx) = oneshot::channel();

        let join = tokio::task::spawn_blocking(move || {
            let (mut jlink, loaded_from) = match JLink::from_candidates(&candidates) {
                Ok((jlink, loaded_from)) => (jlink, loaded_from),
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };

            let _ = ready_tx.send(Ok(loaded_from));
            run_worker(&mut jlink, rx);
            jlink.close();
        });

        let loaded_from = ready_rx
            .await
            .map_err(|_| config_error("J-Link worker exited before startup"))??;

        Ok((Self { tx, join }, loaded_from))
    }

    /// Loads J-Link using the default candidate search path.
    ///
    /// # Errors
    ///
    /// Returns an error when no J-Link library can be loaded.
    pub async fn from_default_candidates(
        explicit_lib: Option<PathBuf>,
    ) -> JlinkResult<(Self, PathBuf)> {
        Self::from_candidates(default_library_candidates(explicit_lib)).await
    }

    /// Returns the raw J-Link DLL version.
    ///
    /// # Errors
    ///
    /// Returns an error when the worker is no longer running.
    pub async fn dll_version_raw(&self) -> JlinkResult<i32> {
        self.request(Command::DllVersionRaw).await
    }

    /// Opens the selected J-Link probe.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn open(&self, options: OpenOptions) -> JlinkResult<()> {
        self.request(|reply| Command::Open { options, reply }).await
    }

    /// Closes one open reference on the J-Link probe.
    ///
    /// # Errors
    ///
    /// Returns an error when the worker is no longer running.
    pub async fn close(&self) -> JlinkResult<()> {
        self.request(|reply| Command::Close { reply }).await
    }

    /// Connects to a target device.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn connect_target(
        &self,
        chip_name: impl Into<String>,
        speed: ConnectSpeed,
        interface: TargetInterface,
        verbose: bool,
    ) -> JlinkResult<()> {
        self.request(|reply| Command::ConnectTarget {
            chip_name: chip_name.into(),
            speed,
            interface,
            verbose,
            reply,
        })
        .await
    }

    /// Resets the target.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn reset_target(&self, delay_ms: u32, halt_after_reset: bool) -> JlinkResult<()> {
        self.request(|reply| Command::ResetTarget {
            delay_ms,
            halt_after_reset,
            reply,
        })
        .await
    }

    /// Flashes a file using SEGGER's download API.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn flash_file(
        &self,
        path: impl Into<PathBuf>,
        addr: u32,
        progress: bool,
    ) -> JlinkResult<i32> {
        self.request(|reply| Command::FlashFile {
            path: path.into(),
            addr,
            progress,
            progress_tx: None,
            reply,
        })
        .await
    }

    /// Flashes a file and forwards SEGGER progress callbacks to `progress_tx`.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn flash_file_with_progress_events(
        &self,
        path: impl Into<PathBuf>,
        addr: u32,
        progress_tx: mpsc::UnboundedSender<FlashProgress>,
    ) -> JlinkResult<i32> {
        self.request(|reply| Command::FlashFile {
            path: path.into(),
            addr,
            progress: true,
            progress_tx: Some(progress_tx),
            reply,
        })
        .await
    }

    /// Erases the target chip.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn erase_chip(&self) -> JlinkResult<i32> {
        self.request(|reply| Command::EraseChip { reply }).await
    }

    /// Configures the J-Link DLL RTT Telnet server port.
    ///
    /// # Errors
    ///
    /// Returns any error reported by `JLINKARM_ExecCommand`.
    pub async fn set_rtt_telnet_port(&self, port: u16) -> JlinkResult<()> {
        self.request(|reply| Command::SetRttTelnetPort { port, reply })
            .await
    }

    /// Starts RTT.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn rtt_start(&self, block_address: Option<u32>) -> JlinkResult<()> {
        self.request(|reply| Command::RttStart {
            block_address,
            reply,
        })
        .await
    }

    /// Stops RTT.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn rtt_stop(&self) -> JlinkResult<()> {
        self.request(|reply| Command::RttStop { reply }).await
    }

    /// Reads bytes from an RTT up buffer.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn rtt_read(&self, buffer_index: u32, num_bytes: usize) -> JlinkResult<Vec<u8>> {
        self.request(|reply| Command::RttRead {
            buffer_index,
            num_bytes,
            reply,
        })
        .await
    }

    /// Writes bytes to an RTT down buffer.
    ///
    /// # Errors
    ///
    /// Returns any error reported by the synchronous J-Link API.
    pub async fn rtt_write(&self, buffer_index: u32, data: Vec<u8>) -> JlinkResult<usize> {
        self.request(|reply| Command::RttWrite {
            buffer_index,
            data,
            reply,
        })
        .await
    }

    /// Requests worker shutdown and waits for the blocking worker to exit.
    ///
    /// # Errors
    ///
    /// Returns an error if the worker is already gone or panicked.
    pub async fn shutdown(self) -> JlinkResult<()> {
        self.request(|reply| Command::Shutdown { reply }).await?;
        self.join
            .await
            .map_err(|e| config_error(format!("J-Link worker join failed: {e}")))?;
        Ok(())
    }

    async fn request<T>(&self, build: impl FnOnce(Response<T>) -> Command) -> JlinkResult<T> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(build(reply))
            .await
            .map_err(|_| config_error("J-Link worker is not running"))?;
        rx.await
            .map_err(|_| config_error("J-Link worker dropped command response"))?
    }
}

fn run_worker(jlink: &mut JLink, mut rx: mpsc::Receiver<Command>) {
    while let Some(command) = rx.blocking_recv() {
        match command {
            Command::DllVersionRaw(reply) => {
                let _ = reply.send(Ok(jlink.dll_version_raw()));
            }
            Command::Open { options, reply } => {
                let _ = reply.send(jlink.open(options));
            }
            Command::Close { reply } => {
                jlink.close();
                let _ = reply.send(Ok(()));
            }
            Command::ConnectTarget {
                chip_name,
                speed,
                interface,
                verbose,
                reply,
            } => {
                let _ = reply.send(jlink.connect_target(&chip_name, speed, interface, verbose));
            }
            Command::ResetTarget {
                delay_ms,
                halt_after_reset,
                reply,
            } => {
                let _ = reply.send(jlink.reset_target(delay_ms, halt_after_reset));
            }
            Command::FlashFile {
                path,
                addr,
                progress,
                progress_tx,
                reply,
            } => {
                let result = if let Some(progress_tx) = progress_tx {
                    jlink.flash_file_with_progress_handler(path, addr, move |progress| {
                        let _ = progress_tx.send(progress);
                    })
                } else if progress {
                    jlink.flash_file_with_progress(path, addr)
                } else {
                    jlink.flash_file(path, addr)
                };
                let _ = reply.send(result);
            }
            Command::EraseChip { reply } => {
                let _ = reply.send(jlink.erase_chip());
            }
            Command::SetRttTelnetPort { port, reply } => {
                let _ = reply.send(jlink.set_rtt_telnet_port(port));
            }
            Command::RttStart {
                block_address,
                reply,
            } => {
                let _ = reply.send(jlink.rtt_start(block_address));
            }
            Command::RttStop { reply } => {
                let _ = reply.send(jlink.rtt_stop());
            }
            Command::RttRead {
                buffer_index,
                num_bytes,
                reply,
            } => {
                let _ = reply.send(jlink.rtt_read(buffer_index, num_bytes));
            }
            Command::RttWrite {
                buffer_index,
                data,
                reply,
            } => {
                let _ = reply.send(jlink.rtt_write(buffer_index, &data));
            }
            Command::Shutdown { reply } => {
                let _ = reply.send(Ok(()));
                break;
            }
        }
    }
}

fn config_error(message: impl Into<String>) -> JlinkError {
    JlinkError {
        domain: JlinkErrorDomain::Config,
        code: None,
        message: message.into(),
    }
}
