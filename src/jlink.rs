use libloading::{Library, Symbol};
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

type FlashProgressHandler = Box<dyn FnMut(FlashProgress)>;

thread_local! {
    static FLASH_PROGRESS_HANDLER: RefCell<Option<FlashProgressHandler>> = RefCell::new(None);
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum JlinkErrorDomain {
    Global,
    Erase,
    Flash,
    Read,
    Write,
    Rtt,
    Exec,
    Config,
}

#[derive(Debug, Clone)]
pub struct JlinkError {
    pub domain: JlinkErrorDomain,
    pub code: Option<i32>,
    pub message: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct FlashProgress {
    pub action: String,
    pub message: String,
    pub percent: i32,
}

impl JlinkError {
    fn new(domain: JlinkErrorDomain, code: Option<i32>, message: impl Into<String>) -> Self {
        Self {
            domain,
            code,
            message: message.into(),
        }
    }

    fn config(message: impl Into<String>) -> Self {
        Self::new(JlinkErrorDomain::Config, None, message)
    }

    fn exec(code: i32, message: impl Into<String>) -> Self {
        Self::new(JlinkErrorDomain::Exec, Some(code), message)
    }

    fn erase(code: i32) -> Self {
        Self::new(
            JlinkErrorDomain::Erase,
            Some(code),
            format!("{} (code {code})", erase_error_message(code)),
        )
    }

    fn flash(code: i32) -> Self {
        Self::new(
            JlinkErrorDomain::Flash,
            Some(code),
            format!("{} (code {code})", flash_error_message(code)),
        )
    }

    fn global(code: i32, op: &str) -> Self {
        Self::new(
            JlinkErrorDomain::Global,
            Some(code),
            format!("{op}: {} (code {code})", global_error_message(code)),
        )
    }

    fn read(code: i32, op: &str) -> Self {
        Self::new(
            JlinkErrorDomain::Read,
            Some(code),
            format!("{op}: {} (code {code})", global_error_message(code)),
        )
    }

    fn write(code: i32, op: &str) -> Self {
        Self::new(
            JlinkErrorDomain::Write,
            Some(code),
            format!("{op}: {} (code {code})", global_error_message(code)),
        )
    }

    fn rtt(code: i32, op: &str) -> Self {
        Self::new(
            JlinkErrorDomain::Rtt,
            Some(code),
            format!("{op}: {} (code {code})", global_error_message(code)),
        )
    }
}

impl std::fmt::Display for JlinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.code {
            Some(code) => write!(f, "{:?} error {}: {}", self.domain, code, self.message),
            None => write!(f, "{:?} error: {}", self.domain, self.message),
        }
    }
}

impl std::error::Error for JlinkError {}

pub type JlinkResult<T> = std::result::Result<T, JlinkError>;

fn global_error_message(code: i32) -> &'static str {
    match code {
        -256 => "No connection to emulator",
        -257 => "Emulator connection error",
        -258 => "DLL has not been opened",
        -259 => "Target system has no power",
        -260 => "Invalid handle",
        -261 => "Could not find supported CPU",
        -262 => "Emulator does not support selected feature",
        -263 => "Emulator out of memory",
        -264 => "Target interface error",
        -265 => "Programmed data differs from source data",
        -266 => "Programming error occurred",
        -267 => "Error while verifying programmed data",
        -268 => "Specified file could not be opened",
        -269 => "Unsupported file format",
        -270 => "Could not write target memory",
        -271 => "Feature not supported by connected device",
        -272 => "Wrong user configuration",
        -273 => "No target device selected",
        -274 => "Target CPU is in low power mode",
        -1 => "Unspecified error",
        _ => "Unknown J-Link error",
    }
}

fn erase_error_message(code: i32) -> &'static str {
    match code {
        -5 => "Failed to erase sector",
        _ => global_error_message(code),
    }
}

fn flash_error_message(code: i32) -> &'static str {
    match code {
        -2 => "Error comparing flash content to programming data",
        -3 => "Error during program/erase phase",
        -4 => "Error verifying programmed data",
        _ => global_error_message(code),
    }
}

type OpenExFn = unsafe extern "C" fn(
    Option<unsafe extern "C" fn(*const c_char)>,
    Option<unsafe extern "C" fn(*const c_char)>,
) -> *const c_char;
type OpenFn = unsafe extern "C" fn() -> *const c_char;
type CloseFn = unsafe extern "C" fn();
type ExecCommandFn = unsafe extern "C" fn(*const c_char, *mut c_char, i32) -> i32;
type SelectUsbFn = unsafe extern "C" fn(i32) -> i32;
type SelectBySnFn = unsafe extern "C" fn(u32) -> i32;
type SelectIpFn = unsafe extern "C" fn(*const c_char, i32) -> i32;
type SelectIpBySnFn = unsafe extern "C" fn(u32);
type GetDllVersionFn = unsafe extern "C" fn() -> i32;
type IsOpenFn = unsafe extern "C" fn() -> i32;
type EmuIsConnectedFn = unsafe extern "C" fn() -> i32;
type IsConnectedFn = unsafe extern "C" fn() -> i32;
type ConnectFn = unsafe extern "C" fn() -> i32;
type SetSpeedFn = unsafe extern "C" fn(i32);
type TifSelectFn = unsafe extern "C" fn(i32) -> i32;
type IsHaltedFn = unsafe extern "C" fn() -> i32;
type HaltFn = unsafe extern "C" fn() -> i32;
type SetResetDelayFn = unsafe extern "C" fn(i32);
type ResetFn = unsafe extern "C" fn() -> i32;
type GoFn = unsafe extern "C" fn();
type EmuGetListFn = unsafe extern "C" fn(u8, *mut JLinkConnectInfo, i32) -> i32;
type EraseChipFn = unsafe extern "C" fn() -> i32;
type DownloadFileFn = unsafe extern "C" fn(*const c_char, u32) -> i32;
type FlashProgressCb = unsafe extern "C" fn(*const c_char, *const c_char, i32);
type SetFlashProgressCallbackFn = unsafe extern "C" fn(Option<FlashProgressCb>);
type ReadMemExFn = unsafe extern "C" fn(u32, u32, *mut c_void, u32) -> i32;
type WriteMemExFn = unsafe extern "C" fn(u32, u32, *const c_void, u32) -> i32;
type RttControlFn = unsafe extern "C" fn(i32, *mut c_void) -> i32;
type RttReadFn = unsafe extern "C" fn(i32, *mut u8, i32) -> i32;
type RttWriteFn = unsafe extern "C" fn(i32, *const u8, i32) -> i32;
type DeviceGetIndexFn = unsafe extern "C" fn(*const c_char) -> i32;
type DeviceGetInfoFn = unsafe extern "C" fn(i32, *mut JLinkDeviceInfoRaw) -> i32;
type DeviceSelectDialogFn =
    unsafe extern "C" fn(*mut c_void, u32, *mut JLinkDeviceSelectInfoRaw) -> i32;

#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    pub serial_no: Option<u32>,
    pub ip_addr: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum TargetInterface {
    Jtag = 0,
    Swd = 1,
}

#[derive(Debug, Clone, Copy)]
pub enum ConnectSpeed {
    Auto,
    Adaptive,
    Khz(u32),
}

#[derive(Debug, Clone, Copy)]
pub enum JLinkHost {
    Usb = 1,
    Ip = 2,
    UsbOrIp = 3,
}

#[derive(Debug, Clone, Copy)]
pub enum RttCommand {
    Start = 0,
    Stop = 1,
    GetDesc = 2,
    GetNumBuf = 3,
    GetStat = 4,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct JLinkConnectInfo {
    pub serial_number: u32,
    pub connection: u8,
    pub usb_addr: u32,
    pub ip_addr: [u8; 16],
    pub time_ms: i32,
    pub time_us: u64,
    pub hw_version: u32,
    pub mac_addr: [u8; 6],
    pub product: [u8; 32],
    pub nickname: [u8; 32],
    pub fw_string: [u8; 112],
    pub is_dhcp_assigned_ip: i8,
    pub is_dhcp_assigned_ip_valid: i8,
    pub num_ip_connections: i8,
    pub num_ip_connections_valid: i8,
    pub padding: [u8; 34],
}

impl std::fmt::Debug for JLinkConnectInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JLinkConnectInfo")
            .field("serial_number", &self.serial_number)
            .field("connection", &self.connection)
            .field("product", &self.product_string())
            .field("fw_string", &self.fw_string())
            .finish()
    }
}

impl JLinkConnectInfo {
    pub fn product_string(&self) -> String {
        zstr_to_string(&self.product)
    }

    pub fn fw_string(&self) -> String {
        zstr_to_string(&self.fw_string)
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct JLinkRtTerminalStart {
    config_block_address: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct JLinkMemoryArea {
    pub addr: u32,
    pub size: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct JLinkDeviceInfoRaw {
    sizeof_struct: u32,
    name: *const c_char,
    core_id: u32,
    flash_addr: u32,
    ram_addr: u32,
    endian_mode: c_char,
    flash_size: u32,
    ram_size: u32,
    manufacturer: *const c_char,
    flash_areas: [JLinkMemoryArea; 32],
    ram_areas: [JLinkMemoryArea; 32],
    core: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct JLinkDeviceSelectInfoRaw {
    sizeof_struct: u32,
    core_index: u32,
}

impl Default for JLinkDeviceSelectInfoRaw {
    fn default() -> Self {
        Self {
            sizeof_struct: std::mem::size_of::<Self>() as u32,
            core_index: 0,
        }
    }
}

impl Default for JLinkDeviceInfoRaw {
    fn default() -> Self {
        Self {
            sizeof_struct: std::mem::size_of::<Self>() as u32,
            name: std::ptr::null(),
            core_id: 0,
            flash_addr: 0,
            ram_addr: 0,
            endian_mode: 0,
            flash_size: 0,
            ram_size: 0,
            manufacturer: std::ptr::null(),
            flash_areas: [JLinkMemoryArea::default(); 32],
            ram_areas: [JLinkMemoryArea::default(); 32],
            core: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct JLinkDeviceInfo {
    pub index: i32,
    pub name: String,
    pub manufacturer: Option<String>,
    pub core_id: u32,
    pub core: u32,
    pub flash_addr: u32,
    pub flash_size: u32,
    pub ram_addr: u32,
    pub ram_size: u32,
    pub endian_mode: i32,
    pub flash_areas: Vec<JLinkMemoryArea>,
    pub ram_areas: Vec<JLinkMemoryArea>,
}

pub struct JLink {
    _library: Library,
    open_ex: Option<OpenExFn>,
    open: Option<OpenFn>,
    close: CloseFn,
    exec_command: ExecCommandFn,
    select_usb: Option<SelectUsbFn>,
    select_by_sn: Option<SelectBySnFn>,
    select_ip: Option<SelectIpFn>,
    select_ip_by_sn: Option<SelectIpBySnFn>,
    get_dll_version: GetDllVersionFn,
    is_open: Option<IsOpenFn>,
    emu_is_connected: Option<EmuIsConnectedFn>,
    is_connected: Option<IsConnectedFn>,
    connect: Option<ConnectFn>,
    set_speed: Option<SetSpeedFn>,
    tif_select: Option<TifSelectFn>,
    is_halted: Option<IsHaltedFn>,
    halt: Option<HaltFn>,
    set_reset_delay: Option<SetResetDelayFn>,
    reset: Option<ResetFn>,
    go: Option<GoFn>,
    emu_get_list: Option<EmuGetListFn>,
    erase_chip: Option<EraseChipFn>,
    download_file: Option<DownloadFileFn>,
    set_flash_progress_callback: Option<SetFlashProgressCallbackFn>,
    read_mem_ex: Option<ReadMemExFn>,
    write_mem_ex: Option<WriteMemExFn>,
    rtt_control: Option<RttControlFn>,
    rtt_read: Option<RttReadFn>,
    rtt_write: Option<RttWriteFn>,
    device_get_index: Option<DeviceGetIndexFn>,
    device_get_info: Option<DeviceGetInfoFn>,
    device_select_dialog: Option<DeviceSelectDialogFn>,
    open_refcount: usize,
}

impl JLink {
    pub fn from_path(path: &Path) -> JlinkResult<Self> {
        let library = unsafe { Library::new(path) }.map_err(|e| {
            JlinkError::config(format!(
                "Failed to load J-Link library at {}: {e}",
                path.display()
            ))
        })?;
        Self::from_library(library)
    }

    pub fn from_candidates(candidates: &[PathBuf]) -> JlinkResult<(Self, PathBuf)> {
        let mut errors = Vec::new();

        for path in candidates {
            match Self::from_path(path) {
                Ok(jlink) => return Ok((jlink, path.clone())),
                Err(err) => errors.push(format!("{}: {}", path.display(), err)),
            }
        }

        let details = if errors.is_empty() {
            "no candidate paths generated".to_string()
        } else {
            errors.join("\n")
        };

        Err(JlinkError::config(format!(
            "Failed to load any J-Link library.\n\
             Pass an explicit path or set JLINK_LIB.\n\
             Attempt details:\n{}",
            details
        )))
    }

    pub fn dll_version_raw(&self) -> i32 {
        unsafe { (self.get_dll_version)() }
    }

    pub fn open(&mut self, options: OpenOptions) -> JlinkResult<()> {
        if self.open_refcount > 0 {
            self.open_refcount += 1;
            return Ok(());
        }

        unsafe { (self.close)() };

        self.select_emulator(options.serial_no, options.ip_addr.as_deref())?;
        self.open_impl()?;
        self.open_refcount = 1;
        Ok(())
    }

    pub fn close(&mut self) {
        if self.open_refcount == 0 {
            return;
        }

        self.open_refcount -= 1;
        if self.open_refcount > 0 {
            return;
        }

        unsafe { (self.close)() };
    }

    pub fn exec_command(&self, cmd: &str) -> JlinkResult<i32> {
        let c_cmd = CString::new(cmd)
            .map_err(|e| JlinkError::config(format!("Invalid command string: {e}")))?;
        let mut err_buf = vec![0u8; 512];

        let code = unsafe {
            (self.exec_command)(
                c_cmd.as_ptr(),
                err_buf.as_mut_ptr().cast::<c_char>(),
                err_buf.len() as i32,
            )
        };

        let err = c_buf_to_string(&err_buf);
        if !err.is_empty() {
            return Err(JlinkError::exec(code, err));
        }

        Ok(code)
    }

    pub fn set_rtt_telnet_port(&self, port: u16) -> JlinkResult<()> {
        self.exec_command(&rtt_telnet_port_command(port))?;
        Ok(())
    }

    pub fn opened(&self) -> bool {
        self.is_open
            .map(|f| unsafe { f() != 0 })
            .unwrap_or(self.open_refcount > 0)
    }

    pub fn connected(&self) -> bool {
        self.opened()
            && self
                .emu_is_connected
                .map(|f| unsafe { f() != 0 })
                .unwrap_or(false)
    }

    pub fn target_connected(&self) -> bool {
        self.connected()
            && self
                .is_connected
                .map(|f| unsafe { f() != 0 })
                .unwrap_or(false)
    }

    pub fn set_tif(&self, interface: TargetInterface) -> JlinkResult<()> {
        let tif_select = self
            .tif_select
            .ok_or_else(|| JlinkError::config("JLINKARM_TIF_Select symbol missing"))?;
        let res = unsafe { tif_select(interface as i32) };
        if res != 0 {
            return Err(JlinkError::global(
                res,
                &format!("JLINKARM_TIF_Select({interface:?}) failed"),
            ));
        }
        Ok(())
    }

    pub fn set_speed(&self, speed: ConnectSpeed) -> JlinkResult<()> {
        const AUTO_JTAG_SPEED: i32 = 0xFFFF;
        const ADAPTIVE_JTAG_SPEED: i32 = 0xFFFE;

        let set_speed = self
            .set_speed
            .ok_or_else(|| JlinkError::config("JLINKARM_SetSpeed symbol missing"))?;
        let value = match speed {
            ConnectSpeed::Auto => AUTO_JTAG_SPEED,
            ConnectSpeed::Adaptive => ADAPTIVE_JTAG_SPEED,
            ConnectSpeed::Khz(v) => {
                i32::try_from(v).map_err(|_| JlinkError::config("speed too large"))?
            }
        };
        unsafe { set_speed(value) };
        Ok(())
    }

    pub fn connect_target(
        &self,
        chip_name: &str,
        speed: ConnectSpeed,
        interface: TargetInterface,
        verbose: bool,
    ) -> JlinkResult<()> {
        if verbose {
            let _ = self.exec_command("EnableRemarks = 1");
        }

        self.set_tif(interface)?;
        self.exec_command(&format!("Device = {}", chip_name))?;
        self.set_speed(speed)?;

        if !self.target_connected() {
            let connect = self
                .connect
                .ok_or_else(|| JlinkError::config("JLINKARM_Connect symbol missing"))?;
            let res = unsafe { connect() };
            if res < 0 {
                return Err(JlinkError::global(res, "JLINKARM_Connect failed"));
            }
        }

        let _ = self.halted();
        Ok(())
    }

    pub fn halted(&self) -> JlinkResult<bool> {
        let is_halted = self
            .is_halted
            .ok_or_else(|| JlinkError::config("JLINKARM_IsHalted symbol missing"))?;
        let res = unsafe { is_halted() };
        if res < 0 {
            return Err(JlinkError::global(res, "JLINKARM_IsHalted failed"));
        }
        Ok(res != 0)
    }

    pub fn halt(&self) -> JlinkResult<()> {
        let halt = self
            .halt
            .ok_or_else(|| JlinkError::config("JLINKARM_Halt symbol missing"))?;
        let res = unsafe { halt() };
        if res < 0 {
            return Err(JlinkError::global(res, "JLINKARM_Halt failed"));
        }
        Ok(())
    }

    pub fn reset_target(&self, delay_ms: u32, halt_after_reset: bool) -> JlinkResult<()> {
        let set_reset_delay = self
            .set_reset_delay
            .ok_or_else(|| JlinkError::config("JLINKARM_SetResetDelay symbol missing"))?;
        let reset = self
            .reset
            .ok_or_else(|| JlinkError::config("JLINKARM_Reset symbol missing"))?;
        let go = self
            .go
            .ok_or_else(|| JlinkError::config("JLINKARM_Go symbol missing"))?;

        unsafe {
            set_reset_delay(
                i32::try_from(delay_ms).map_err(|_| JlinkError::config("delay out of range"))?,
            )
        };
        let res = unsafe { reset() };
        if res < 0 {
            return Err(JlinkError::global(res, "JLINKARM_Reset failed"));
        }
        if !halt_after_reset {
            unsafe { go() };
        }
        Ok(())
    }

    pub fn list_connected_emulators(&self, host: JLinkHost) -> JlinkResult<Vec<JLinkConnectInfo>> {
        let get_list = self
            .emu_get_list
            .ok_or_else(|| JlinkError::config("JLINKARM_EMU_GetList symbol missing"))?;

        let count = unsafe { get_list(host as u8, std::ptr::null_mut(), 0) };
        if count < 0 {
            return Err(JlinkError::global(
                count,
                "JLINKARM_EMU_GetList(count) failed",
            ));
        }
        if count == 0 {
            return Ok(Vec::new());
        }

        let mut infos = vec![
            JLinkConnectInfo {
                serial_number: 0,
                connection: 0,
                usb_addr: 0,
                ip_addr: [0; 16],
                time_ms: 0,
                time_us: 0,
                hw_version: 0,
                mac_addr: [0; 6],
                product: [0; 32],
                nickname: [0; 32],
                fw_string: [0; 112],
                is_dhcp_assigned_ip: 0,
                is_dhcp_assigned_ip_valid: 0,
                num_ip_connections: 0,
                num_ip_connections_valid: 0,
                padding: [0; 34],
            };
            usize::try_from(count)
                .map_err(|_| JlinkError::config("invalid device count"))?
        ];

        let found = unsafe { get_list(host as u8, infos.as_mut_ptr(), count) };
        if found < 0 {
            return Err(JlinkError::global(
                found,
                "JLINKARM_EMU_GetList(data) failed",
            ));
        }
        infos.truncate(
            usize::try_from(found).map_err(|_| JlinkError::config("invalid found count"))?,
        );
        Ok(infos)
    }

    pub fn device_info(&self, index: i32) -> JlinkResult<JLinkDeviceInfo> {
        let get_info = self
            .device_get_info
            .ok_or_else(|| JlinkError::config("JLINK_DEVICE_GetInfo symbol missing"))?;
        let mut raw = JLinkDeviceInfoRaw::default();
        let res = unsafe { get_info(index, &mut raw) };
        if res < 0 {
            return Err(JlinkError::global(res, "JLINK_DEVICE_GetInfo failed"));
        }
        jlink_device_info_from_raw(index, &raw)
    }

    pub fn device_index(&self, name: &str) -> JlinkResult<i32> {
        let get_index = self
            .device_get_index
            .ok_or_else(|| JlinkError::config("JLINK_DEVICE_GetIndex symbol missing"))?;
        let name = CString::new(name)
            .map_err(|e| JlinkError::config(format!("invalid device name: {e}")))?;
        let index = unsafe { get_index(name.as_ptr()) };
        if index < 0 {
            return Err(JlinkError::global(index, "JLINK_DEVICE_GetIndex failed"));
        }
        Ok(index)
    }

    pub fn device_info_by_name(&self, name: &str) -> JlinkResult<JLinkDeviceInfo> {
        self.device_info(self.device_index(name)?)
    }

    pub fn list_devices(&self) -> JlinkResult<Vec<JLinkDeviceInfo>> {
        let get_info = self
            .device_get_info
            .ok_or_else(|| JlinkError::config("JLINK_DEVICE_GetInfo symbol missing"))?;
        let count = unsafe { get_info(-1, std::ptr::null_mut()) };
        if count < 0 {
            return Err(JlinkError::global(
                count,
                "JLINK_DEVICE_GetInfo(count) failed",
            ));
        }
        let mut devices = Vec::new();
        for index in 0..count {
            let mut raw = JLinkDeviceInfoRaw::default();
            let res = unsafe { get_info(index, &mut raw) };
            if res < 0 {
                return Err(JlinkError::global(res, "JLINK_DEVICE_GetInfo(data) failed"));
            }
            devices.push(jlink_device_info_from_raw(index, &raw)?);
        }
        Ok(devices)
    }

    pub fn find_devices(&self, filter: &str) -> JlinkResult<Vec<JLinkDeviceInfo>> {
        let needle = filter.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.list_devices();
        }
        Ok(self
            .list_devices()?
            .into_iter()
            .filter(|device| {
                device.name.to_ascii_lowercase().contains(&needle)
                    || device
                        .manufacturer
                        .as_deref()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains(&needle)
            })
            .collect())
    }

    pub fn select_device_dialog(&self) -> JlinkResult<JLinkDeviceInfo> {
        let select_dialog = self
            .device_select_dialog
            .ok_or_else(|| JlinkError::config("JLINK_DEVICE_SelectDialog symbol missing"))?;
        let mut info = JLinkDeviceSelectInfoRaw::default();
        let index = unsafe { select_dialog(std::ptr::null_mut(), 0, &mut info) };
        if index < 0 {
            return Err(JlinkError::global(
                index,
                "JLINK_DEVICE_SelectDialog failed",
            ));
        }
        self.device_info(index)
    }

    pub fn memory_read32(&self, addr: u32, num_words: usize) -> JlinkResult<Vec<u32>> {
        let read_mem_ex = self
            .read_mem_ex
            .ok_or_else(|| JlinkError::config("JLINKARM_ReadMemEx symbol missing"))?;

        let mut buf = vec![0u32; num_words];
        let num_bytes = u32::try_from(
            num_words
                .checked_mul(4)
                .ok_or_else(|| JlinkError::config("size overflow"))?,
        )
        .map_err(|_| JlinkError::config("size too large"))?;

        let units_read =
            unsafe { read_mem_ex(addr, num_bytes, buf.as_mut_ptr().cast::<c_void>(), 4) };
        if units_read < 0 {
            return Err(JlinkError::read(units_read, "JLINKARM_ReadMemEx failed"));
        }

        let units =
            usize::try_from(units_read).map_err(|_| JlinkError::config("negative unit count"))?;
        buf.truncate(units);
        Ok(buf)
    }

    pub fn memory_read8(&self, addr: u32, num_bytes: usize) -> JlinkResult<Vec<u8>> {
        let read_mem_ex = self
            .read_mem_ex
            .ok_or_else(|| JlinkError::config("JLINKARM_ReadMemEx symbol missing"))?;

        let mut buf = vec![0u8; num_bytes];
        let req = u32::try_from(num_bytes).map_err(|_| JlinkError::config("size too large"))?;
        let units_read = unsafe { read_mem_ex(addr, req, buf.as_mut_ptr().cast::<c_void>(), 1) };
        if units_read < 0 {
            return Err(JlinkError::read(units_read, "JLINKARM_ReadMemEx failed"));
        }

        let units =
            usize::try_from(units_read).map_err(|_| JlinkError::config("negative unit count"))?;
        buf.truncate(units);
        Ok(buf)
    }

    pub fn memory_write32(&self, addr: u32, data: &[u32]) -> JlinkResult<usize> {
        let write_mem_ex = self
            .write_mem_ex
            .ok_or_else(|| JlinkError::config("JLINKARM_WriteMemEx symbol missing"))?;

        let num_bytes = u32::try_from(
            data.len()
                .checked_mul(4)
                .ok_or_else(|| JlinkError::config("size overflow"))?,
        )
        .map_err(|_| JlinkError::config("size too large"))?;

        let units_written =
            unsafe { write_mem_ex(addr, num_bytes, data.as_ptr().cast::<c_void>(), 4) };
        if units_written < 0 {
            return Err(JlinkError::write(
                units_written,
                "JLINKARM_WriteMemEx failed",
            ));
        }

        usize::try_from(units_written).map_err(|_| JlinkError::config("invalid write count"))
    }

    pub fn erase_chip(&self) -> JlinkResult<i32> {
        let erase_chip = self
            .erase_chip
            .ok_or_else(|| JlinkError::config("JLINK_EraseChip symbol missing"))?;
        // Keep behavior aligned with pylink: try to halt first, but do not fail erase on halt errors.
        let _ = self.halt();
        let res = unsafe { erase_chip() };
        if res < 0 {
            return Err(JlinkError::erase(res));
        }
        Ok(res)
    }

    pub fn flash_file<P: AsRef<Path>>(&self, path: P, addr: u32) -> JlinkResult<i32> {
        let download_file = self
            .download_file
            .ok_or_else(|| JlinkError::config("JLINK_DownloadFile symbol missing"))?;
        // Keep behavior aligned with pylink: try to halt first, but do not fail flash on halt errors.
        let _ = self.halt();
        let path_str = path
            .as_ref()
            .to_str()
            .ok_or_else(|| JlinkError::config("path must be valid UTF-8"))?;
        let c_path =
            CString::new(path_str).map_err(|e| JlinkError::config(format!("invalid path: {e}")))?;
        let written = unsafe { download_file(c_path.as_ptr(), addr) };
        if written < 0 {
            return Err(JlinkError::flash(written));
        }
        Ok(written)
    }

    pub fn flash_file_with_progress<P: AsRef<Path>>(&self, path: P, addr: u32) -> JlinkResult<i32> {
        self.set_progress_callback(true);
        let res = self.flash_file(path, addr);
        self.set_progress_callback(false);
        res
    }

    pub fn flash_file_with_progress_handler<P, F>(
        &self,
        path: P,
        addr: u32,
        handler: F,
    ) -> JlinkResult<i32>
    where
        P: AsRef<Path>,
        F: FnMut(FlashProgress) + 'static,
    {
        FLASH_PROGRESS_HANDLER.with(|progress_handler| {
            *progress_handler.borrow_mut() = Some(Box::new(handler));
        });
        self.set_progress_callback(true);
        let res = self.flash_file(path, addr);
        self.set_progress_callback(false);
        FLASH_PROGRESS_HANDLER.with(|progress_handler| {
            *progress_handler.borrow_mut() = None;
        });
        res
    }

    pub fn verify_file_segger<P: AsRef<Path>>(
        &self,
        path: P,
        addr: Option<u32>,
    ) -> JlinkResult<()> {
        let path_ref = path.as_ref();
        let path_str = path_ref
            .to_str()
            .ok_or_else(|| JlinkError::config("path must be valid UTF-8"))?;

        let ext = path_ref
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        let mut cmds: Vec<String> = Vec::new();
        if ext == "bin" {
            let addr =
                addr.ok_or_else(|| JlinkError::config("address is required for .bin verify"))?;
            cmds.push(format!("VerifyBin \"{}\", 0x{:08X}", path_str, addr));
            cmds.push(format!("VerifyBin {}, 0x{:08X}", path_str, addr));
            cmds.push(format!("VerifyBin \"{}\" 0x{:08X}", path_str, addr));
        } else {
            cmds.push(format!("VerifyFile \"{}\"", path_str));
            cmds.push(format!("VerifyFile {}", path_str));
            cmds.push(format!("Verify \"{}\"", path_str));
            cmds.push(format!("Verify {}", path_str));
        }

        let mut errors = Vec::new();
        for cmd in cmds {
            match self.exec_command(&cmd) {
                Ok(_) => return Ok(()),
                Err(e) => errors.push(format!("{cmd}: {e}")),
            }
        }

        Err(JlinkError::new(
            JlinkErrorDomain::Exec,
            None,
            format!(
                "SEGGER verify command failed for {}.\nAttempt details:\n{}",
                path_ref.display(),
                errors.join("\n")
            ),
        ))
    }

    pub fn rtt_start(&self, block_address: Option<u32>) -> JlinkResult<()> {
        let rtt_control = self
            .rtt_control
            .ok_or_else(|| JlinkError::config("JLINK_RTTERMINAL_Control symbol missing"))?;
        let mut start_cfg = JLinkRtTerminalStart {
            config_block_address: block_address.unwrap_or(0),
            reserved: [0; 3],
        };
        let ptr = (&mut start_cfg as *mut JLinkRtTerminalStart).cast::<c_void>();
        let res = unsafe { rtt_control(RttCommand::Start as i32, ptr) };
        if res < 0 {
            return Err(JlinkError::rtt(
                res,
                "JLINK_RTTERMINAL_Control(START) failed",
            ));
        }
        Ok(())
    }

    pub fn rtt_stop(&self) -> JlinkResult<()> {
        let rtt_control = self
            .rtt_control
            .ok_or_else(|| JlinkError::config("JLINK_RTTERMINAL_Control symbol missing"))?;
        let res = unsafe { rtt_control(RttCommand::Stop as i32, std::ptr::null_mut()) };
        if res < 0 {
            return Err(JlinkError::rtt(
                res,
                "JLINK_RTTERMINAL_Control(STOP) failed",
            ));
        }
        Ok(())
    }

    pub fn rtt_read(&self, buffer_index: u32, num_bytes: usize) -> JlinkResult<Vec<u8>> {
        let rtt_read = self
            .rtt_read
            .ok_or_else(|| JlinkError::config("JLINK_RTTERMINAL_Read symbol missing"))?;
        let mut buf = vec![0u8; num_bytes];
        let read = unsafe {
            rtt_read(
                i32::try_from(buffer_index)
                    .map_err(|_| JlinkError::config("buffer index too large"))?,
                buf.as_mut_ptr(),
                i32::try_from(num_bytes).map_err(|_| JlinkError::config("num_bytes too large"))?,
            )
        };
        if read < 0 {
            return Err(JlinkError::rtt(read, "JLINK_RTTERMINAL_Read failed"));
        }
        buf.truncate(usize::try_from(read).map_err(|_| JlinkError::config("invalid read count"))?);
        Ok(buf)
    }

    pub fn rtt_write(&self, buffer_index: u32, data: &[u8]) -> JlinkResult<usize> {
        let rtt_write = self
            .rtt_write
            .ok_or_else(|| JlinkError::config("JLINK_RTTERMINAL_Write symbol missing"))?;
        let written = unsafe {
            rtt_write(
                i32::try_from(buffer_index)
                    .map_err(|_| JlinkError::config("buffer index too large"))?,
                data.as_ptr(),
                i32::try_from(data.len()).map_err(|_| JlinkError::config("data too large"))?,
            )
        };
        if written < 0 {
            return Err(JlinkError::rtt(written, "JLINK_RTTERMINAL_Write failed"));
        }
        usize::try_from(written).map_err(|_| JlinkError::config("invalid write count"))
    }

    fn select_emulator(&self, serial_no: Option<u32>, ip_addr: Option<&str>) -> JlinkResult<()> {
        match (serial_no, ip_addr) {
            (Some(sn), Some(_)) => {
                let select_ip_by_sn = self.select_ip_by_sn.ok_or_else(|| {
                    JlinkError::config("JLINKARM_EMU_SelectIPBySN symbol missing")
                })?;
                unsafe { select_ip_by_sn(sn) };
                Ok(())
            }
            (None, Some(ip_addr)) => {
                let select_ip = self
                    .select_ip
                    .ok_or_else(|| JlinkError::config("JLINKARM_SelectIP symbol missing"))?;
                let (host, port) = parse_ip_addr(ip_addr)?;
                let c_host = CString::new(host)
                    .map_err(|e| JlinkError::config(format!("invalid IP address: {e}")))?;
                let res = unsafe { select_ip(c_host.as_ptr(), port) };
                if res != 0 {
                    return Err(JlinkError::global(
                        res,
                        &format!("JLINKARM_SelectIP({ip_addr}) failed"),
                    ));
                }
                Ok(())
            }
            (Some(sn), None) => {
                let select_by_sn = self.select_by_sn.ok_or_else(|| {
                    JlinkError::config("JLINKARM_EMU_SelectByUSBSN symbol missing")
                })?;
                let res = unsafe { select_by_sn(sn) };
                if res < 0 {
                    return Err(JlinkError::global(
                        res,
                        &format!("JLINKARM_EMU_SelectByUSBSN({sn}) failed"),
                    ));
                }
                Ok(())
            }
            (None, None) => {
                let select_usb = self
                    .select_usb
                    .ok_or_else(|| JlinkError::config("JLINKARM_SelectUSB symbol missing"))?;
                let res = unsafe { select_usb(0) };
                if res != 0 {
                    return Err(JlinkError::global(res, "JLINKARM_SelectUSB(0) failed"));
                }
                Ok(())
            }
        }
    }

    fn open_impl(&self) -> JlinkResult<()> {
        let log_enabled = std::env::var("JLINK_RS_LOG")
            .map(|v| v != "0" && v != "false" && v != "off")
            .unwrap_or(false);
        let log_cb = if log_enabled {
            Some(log_cb as unsafe extern "C" fn(*const c_char))
        } else {
            None
        };

        let open_error_ptr = if let Some(open_ex) = self.open_ex {
            unsafe { open_ex(log_cb, log_cb) }
        } else if let Some(open) = self.open {
            unsafe { open() }
        } else {
            return Err(JlinkError::config(
                "Neither JLINKARM_OpenEx nor JLINKARM_Open found",
            ));
        };

        if !open_error_ptr.is_null() {
            let err = unsafe { CStr::from_ptr(open_error_ptr) }
                .to_string_lossy()
                .trim()
                .to_string();
            if !err.is_empty() {
                return Err(JlinkError::config(format!("J-Link open failed: {err}")));
            }
        }

        Ok(())
    }

    fn from_library(library: Library) -> JlinkResult<Self> {
        let open_ex = load_optional::<OpenExFn>(&library, b"JLINKARM_OpenEx\0");
        let open = load_optional::<OpenFn>(&library, b"JLINKARM_Open\0");
        let close = load_required::<CloseFn>(&library, b"JLINKARM_Close\0", "JLINKARM_Close")?;
        let exec_command = load_required::<ExecCommandFn>(
            &library,
            b"JLINKARM_ExecCommand\0",
            "JLINKARM_ExecCommand",
        )?;
        let select_usb = load_optional::<SelectUsbFn>(&library, b"JLINKARM_SelectUSB\0");
        let select_by_sn = load_optional::<SelectBySnFn>(&library, b"JLINKARM_EMU_SelectByUSBSN\0");
        let select_ip = load_optional::<SelectIpFn>(&library, b"JLINKARM_SelectIP\0");
        let select_ip_by_sn =
            load_optional::<SelectIpBySnFn>(&library, b"JLINKARM_EMU_SelectIPBySN\0");
        let get_dll_version = load_required::<GetDllVersionFn>(
            &library,
            b"JLINKARM_GetDLLVersion\0",
            "JLINKARM_GetDLLVersion",
        )?;
        let is_open = load_optional::<IsOpenFn>(&library, b"JLINKARM_IsOpen\0");
        let emu_is_connected =
            load_optional::<EmuIsConnectedFn>(&library, b"JLINKARM_EMU_IsConnected\0");
        let is_connected = load_optional::<IsConnectedFn>(&library, b"JLINKARM_IsConnected\0");
        let connect = load_optional::<ConnectFn>(&library, b"JLINKARM_Connect\0");
        let set_speed = load_optional::<SetSpeedFn>(&library, b"JLINKARM_SetSpeed\0");
        let tif_select = load_optional::<TifSelectFn>(&library, b"JLINKARM_TIF_Select\0");
        let is_halted = load_optional::<IsHaltedFn>(&library, b"JLINKARM_IsHalted\0");
        let halt = load_optional::<HaltFn>(&library, b"JLINKARM_Halt\0");
        let set_reset_delay =
            load_optional::<SetResetDelayFn>(&library, b"JLINKARM_SetResetDelay\0");
        let reset = load_optional::<ResetFn>(&library, b"JLINKARM_Reset\0");
        let go = load_optional::<GoFn>(&library, b"JLINKARM_Go\0");
        let emu_get_list = load_optional::<EmuGetListFn>(&library, b"JLINKARM_EMU_GetList\0");
        let erase_chip = load_optional::<EraseChipFn>(&library, b"JLINK_EraseChip\0");
        let download_file = load_optional::<DownloadFileFn>(&library, b"JLINK_DownloadFile\0");
        let set_flash_progress_callback = load_optional::<SetFlashProgressCallbackFn>(
            &library,
            b"JLINK_SetFlashProgProgressCallback\0",
        );
        let read_mem_ex = load_optional::<ReadMemExFn>(&library, b"JLINKARM_ReadMemEx\0");
        let write_mem_ex = load_optional::<WriteMemExFn>(&library, b"JLINKARM_WriteMemEx\0");
        let rtt_control = load_optional::<RttControlFn>(&library, b"JLINK_RTTERMINAL_Control\0");
        let rtt_read = load_optional::<RttReadFn>(&library, b"JLINK_RTTERMINAL_Read\0");
        let rtt_write = load_optional::<RttWriteFn>(&library, b"JLINK_RTTERMINAL_Write\0");
        let device_get_index =
            load_optional::<DeviceGetIndexFn>(&library, b"JLINKARM_DEVICE_GetIndex\0").or_else(
                || load_optional::<DeviceGetIndexFn>(&library, b"JLINK_DEVICE_GetIndex\0"),
            );
        let device_get_info =
            load_optional::<DeviceGetInfoFn>(&library, b"JLINKARM_DEVICE_GetInfo\0")
                .or_else(|| load_optional::<DeviceGetInfoFn>(&library, b"JLINK_DEVICE_GetInfo\0"));
        let device_select_dialog =
            load_optional::<DeviceSelectDialogFn>(&library, b"JLINKARM_DEVICE_SelectDialog\0")
                .or_else(|| {
                    load_optional::<DeviceSelectDialogFn>(&library, b"JLINK_DEVICE_SelectDialog\0")
                });

        Ok(Self {
            _library: library,
            open_ex,
            open,
            close,
            exec_command,
            select_usb,
            select_by_sn,
            select_ip,
            select_ip_by_sn,
            get_dll_version,
            is_open,
            emu_is_connected,
            is_connected,
            connect,
            set_speed,
            tif_select,
            is_halted,
            halt,
            set_reset_delay,
            reset,
            go,
            emu_get_list,
            erase_chip,
            download_file,
            set_flash_progress_callback,
            read_mem_ex,
            write_mem_ex,
            rtt_control,
            rtt_read,
            rtt_write,
            device_get_index,
            device_get_info,
            device_select_dialog,
            open_refcount: 0,
        })
    }

    fn set_progress_callback(&self, enable: bool) {
        if let Some(setter) = self.set_flash_progress_callback {
            unsafe {
                if enable {
                    setter(Some(flash_progress_cb));
                } else {
                    setter(None);
                }
            }
        }
    }
}

impl Drop for JLink {
    fn drop(&mut self) {
        self.close();
    }
}

unsafe extern "C" fn log_cb(msg: *const c_char) {
    if msg.is_null() {
        return;
    }

    if let Ok(text) = unsafe { CStr::from_ptr(msg) }.to_str() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            print!("\r[JLink] {}\r\n", trimmed);
            let _ = std::io::Write::flush(&mut std::io::stdout());
        }
    }
}

fn load_required<T: Copy>(library: &Library, symbol: &[u8], symbol_name: &str) -> JlinkResult<T> {
    let s: Symbol<T> = unsafe { library.get(symbol) }
        .map_err(|e| JlinkError::config(format!("Missing symbol {symbol_name}: {e}")))?;
    Ok(*s)
}

fn load_optional<T: Copy>(library: &Library, symbol: &[u8]) -> Option<T> {
    let s: Symbol<T> = unsafe { library.get(symbol).ok()? };
    Some(*s)
}

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

fn zstr_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

fn c_ptr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .trim()
        .to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn memory_areas_until_end(areas: &[JLinkMemoryArea; 32]) -> Vec<JLinkMemoryArea> {
    areas
        .iter()
        .copied()
        .take_while(|area| area.size != 0)
        .collect()
}

fn jlink_device_info_from_raw(
    index: i32,
    raw: &JLinkDeviceInfoRaw,
) -> JlinkResult<JLinkDeviceInfo> {
    let name = c_ptr_to_string(raw.name)
        .ok_or_else(|| JlinkError::config(format!("device {index} has no name")))?;
    Ok(JLinkDeviceInfo {
        index,
        name,
        manufacturer: c_ptr_to_string(raw.manufacturer),
        core_id: raw.core_id,
        core: raw.core,
        flash_addr: raw.flash_addr,
        flash_size: raw.flash_size,
        ram_addr: raw.ram_addr,
        ram_size: raw.ram_size,
        endian_mode: raw.endian_mode as i32,
        flash_areas: memory_areas_until_end(&raw.flash_areas),
        ram_areas: memory_areas_until_end(&raw.ram_areas),
    })
}

fn parse_ip_addr(input: &str) -> JlinkResult<(&str, i32)> {
    const DEFAULT_JLINK_IP_PORT: i32 = 19020;

    let input = input.trim();
    if input.is_empty() {
        return Err(JlinkError::config("IP address must not be empty"));
    }

    if let Some(rest) = input.strip_prefix('[') {
        let Some((host, after_host)) = rest.split_once(']') else {
            return Err(JlinkError::config("invalid bracketed IP address"));
        };
        if host.is_empty() {
            return Err(JlinkError::config("IP address host must not be empty"));
        }
        let port = if let Some(port) = after_host.strip_prefix(':') {
            parse_ip_port(port)?
        } else if after_host.is_empty() {
            DEFAULT_JLINK_IP_PORT
        } else {
            return Err(JlinkError::config("invalid bracketed IP address"));
        };
        return Ok((host, port));
    }

    match input.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            if host.is_empty() {
                return Err(JlinkError::config("IP address host must not be empty"));
            }
            Ok((host, parse_ip_port(port)?))
        }
        _ => Ok((input, DEFAULT_JLINK_IP_PORT)),
    }
}

fn parse_ip_port(input: &str) -> JlinkResult<i32> {
    let port = input
        .parse::<u16>()
        .map_err(|e| JlinkError::config(format!("invalid IP port: {e}")))?;
    Ok(i32::from(port))
}

fn rtt_telnet_port_command(port: u16) -> String {
    format!("SetRTTTelnetPort {}", port)
}

unsafe extern "C" fn flash_progress_cb(
    action: *const c_char,
    message: *const c_char,
    percent: i32,
) {
    let action = if action.is_null() {
        "Unknown".to_string()
    } else {
        unsafe { CStr::from_ptr(action) }
            .to_string_lossy()
            .trim()
            .to_string()
    };
    let message = if message.is_null() {
        "".to_string()
    } else {
        unsafe { CStr::from_ptr(message) }
            .to_string_lossy()
            .trim()
            .to_string()
    };
    let progress = FlashProgress {
        action,
        message,
        percent,
    };
    let handled = FLASH_PROGRESS_HANDLER.with(|progress_handler| {
        let mut progress_handler = progress_handler.borrow_mut();
        if let Some(handler) = progress_handler.as_mut() {
            handler(progress.clone());
            true
        } else {
            false
        }
    });
    if handled {
        return;
    }
    if progress.message.is_empty() {
        println!("[flash] {}: {}%", progress.action, progress.percent);
    } else {
        println!(
            "[flash] {}: {}% ({})",
            progress.action, progress.percent, progress.message
        );
    }
}

pub fn default_library_candidates(explicit_path: Option<PathBuf>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(path) = explicit_path {
        candidates.push(path);
    }

    if let Ok(path) = std::env::var("JLINK_LIB") {
        candidates.push(PathBuf::from(path));
    }

    #[cfg(target_os = "macos")]
    {
        // Known absolute install locations and discovered SEGGER app bundles first.
        candidates.push(PathBuf::from(
            "/Applications/SEGGER/JLink/libjlinkarm.dylib",
        ));
        candidates.push(PathBuf::from("/usr/local/lib/libjlinkarm.dylib"));
        candidates.extend(find_library_darwin());
        // Relative/cwd lookup is opt-in to avoid dylib hijacking.
        if allow_relative_library_lookup() {
            candidates.push(PathBuf::from("libjlinkarm.dylib"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        candidates.push(PathBuf::from("/usr/lib/libjlinkarm.so"));
        candidates.push(PathBuf::from("/usr/local/lib/libjlinkarm.so"));
        candidates.extend(find_library_linux());
        // Relative/cwd lookup is opt-in to avoid .so hijacking.
        if allow_relative_library_lookup() {
            candidates.push(PathBuf::from("libjlinkarm.so"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        candidates.extend(find_library_windows());
        // Relative/cwd lookup is opt-in to avoid DLL hijacking.
        if allow_relative_library_lookup() {
            candidates.push(PathBuf::from("JLink_x64.dll"));
            candidates.push(PathBuf::from("JLinkARM.dll"));
        }
    }

    dedup_paths(candidates)
}

fn allow_relative_library_lookup() -> bool {
    std::env::var("JLINK_ALLOW_RELATIVE_LIB")
        .map(|v| relative_library_lookup_enabled_for(&v))
        .unwrap_or(false)
}

fn relative_library_lookup_enabled_for(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    normalized == "1" || normalized == "true" || normalized == "yes"
}

fn dedup_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        let k = p.to_string_lossy().to_string();
        if seen.insert(k) {
            out.push(p);
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn find_library_darwin() -> Vec<PathBuf> {
    let root = PathBuf::from("/Applications/SEGGER");
    let mut result = Vec::new();
    let mut versioned = Vec::new();

    let Ok(entries) = fs::read_dir(root) else {
        return result;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("JLink") || !path.is_dir() {
            continue;
        }

        let canonical = path.join("libjlinkarm.dylib");
        if canonical.is_file() {
            result.push(canonical);
        }

        if let Ok(files) = fs::read_dir(&path) {
            for file in files.flatten() {
                let fpath = file.path();
                let Some(fname) = fpath.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if fpath.is_file() && fname.starts_with("libjlinkarm") {
                    versioned.push(fpath);
                }
            }
        }
    }

    versioned.sort();
    versioned.reverse();
    result.extend(versioned);
    result
}

#[cfg(target_os = "linux")]
fn find_library_linux() -> Vec<PathBuf> {
    let root = PathBuf::from("/opt/SEGGER");
    let mut all = Vec::new();
    walk_collect_jlink_libs(&root, &mut all);

    let is_64 = std::mem::size_of::<usize>() == 8;
    if is_64 {
        all.sort_by_key(|p| {
            let s = p.to_string_lossy();
            if s.contains("_x86") {
                1
            } else {
                0
            }
        });
    } else {
        all.sort_by_key(|p| {
            let s = p.to_string_lossy();
            if s.contains("_x86") {
                0
            } else {
                1
            }
        });
    }

    all
}

#[cfg(target_os = "linux")]
fn walk_collect_jlink_libs(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_collect_jlink_libs(&path, out);
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("libjlinkarm") {
            out.push(path);
        }
    }
}

#[cfg(target_os = "windows")]
fn find_library_windows() -> Vec<PathBuf> {
    let mut result = Vec::new();
    let dll = if std::mem::size_of::<usize>() == 8 {
        "JLink_x64.dll"
    } else {
        "JLinkARM.dll"
    };

    let root = PathBuf::from("C:\\");
    let Ok(entries) = fs::read_dir(root) else {
        return result;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("Program Files") || !path.is_dir() {
            continue;
        }

        let segger = path.join("SEGGER");
        if !segger.is_dir() {
            continue;
        }

        if let Ok(segger_entries) = fs::read_dir(segger) {
            for se in segger_entries.flatten() {
                let spath = se.path();
                let Some(sname) = spath.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if sname.starts_with("JLink") {
                    let candidate = spath.join(dll);
                    if candidate.is_file() {
                        result.push(candidate);
                    }
                }
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ip_addr_defaults_to_jlink_remote_port() {
        assert_eq!(
            parse_ip_addr("192.168.1.10").unwrap(),
            ("192.168.1.10", 19020)
        );
    }

    #[test]
    fn parse_ip_addr_accepts_explicit_port() {
        assert_eq!(
            parse_ip_addr("192.168.1.10:19021").unwrap(),
            ("192.168.1.10", 19021)
        );
        assert_eq!(
            parse_ip_addr("[fe80::1]:19021").unwrap(),
            ("fe80::1", 19021)
        );
    }

    #[test]
    fn parse_ip_addr_rejects_invalid_values() {
        assert!(parse_ip_addr("").is_err());
        assert!(parse_ip_addr(":19020").is_err());
        assert!(parse_ip_addr("192.168.1.10:not-a-port").is_err());
    }

    #[test]
    fn rtt_telnet_port_command_matches_jlink_dll_syntax() {
        assert_eq!(rtt_telnet_port_command(19031), "SetRTTTelnetPort 19031");
    }

    #[test]
    fn dedup_paths_keeps_first_occurrence() {
        let paths = dedup_paths(vec![
            PathBuf::from("/opt/SEGGER/libjlinkarm.so"),
            PathBuf::from("/opt/SEGGER/libjlinkarm.so"),
            PathBuf::from("/usr/lib/libjlinkarm.so"),
        ]);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/opt/SEGGER/libjlinkarm.so"),
                PathBuf::from("/usr/lib/libjlinkarm.so"),
            ]
        );
    }

    #[test]
    fn error_display_includes_domain_and_message() {
        let error = JlinkError::config("missing test symbol");
        assert_eq!(error.to_string(), "Config error: missing test symbol");

        let error = JlinkError::global(-258, "open failed");
        assert!(error.to_string().contains("Global error -258"));
        assert!(error.to_string().contains("DLL has not been opened"));
    }

    #[test]
    fn relative_library_lookup_env_parser_is_strict() {
        assert!(relative_library_lookup_enabled_for("1"));
        assert!(relative_library_lookup_enabled_for("true"));
        assert!(relative_library_lookup_enabled_for("yes"));
        assert!(relative_library_lookup_enabled_for(" TRUE "));
        assert!(!relative_library_lookup_enabled_for("0"));
        assert!(!relative_library_lookup_enabled_for("false"));
        assert!(!relative_library_lookup_enabled_for("anything"));
    }
}
