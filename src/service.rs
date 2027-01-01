//! Optional, unattended Windows display service. No desktop, network or media
//! import path runs under the service account. Invoke dispatch before any UI.
use std::{
    ffi::{c_void, OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{
            GetLastError, LocalFree, ERROR_ALREADY_EXISTS, ERROR_CALL_NOT_IMPLEMENTED,
            ERROR_CANCELLED, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_SPECIFIC_ERROR,
            INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{
            CreateDirectoryW, GetDriveTypeW, DELETE, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        },
        System::{
            Com::CoTaskMemFree,
            Memory::{
                CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
                FILE_MAP_READ, FILE_MAP_WRITE, PAGE_READWRITE,
            },
            Services::*,
            Threading::{
                GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
            },
        },
        UI::Shell::{
            FOLDERID_ProgramFiles, IsUserAnAdmin, SHGetKnownFolderPath, ShellExecuteExW,
            SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        },
    },
};

type Res<T> = Result<T, String>;
use crate::i18n::tr;
type Play = fn(Option<&Path>, &AtomicBool) -> Res<()>;
const NAME: *const u16 = w!("LX800Studio");
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";
const EXE: &str = "LX800Service.exe";
const MEDIA: &str = "current.lxv";
const LOCALE: &str = "language.txt";
const LIMIT: u64 = 512 * 1024 * 1024;
static PLAYER: OnceLock<Play> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static SCM_STATUS: Mutex<usize> = Mutex::new(0);
static DIAG: OnceLock<OwnedHandle> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Install(Option<PathBuf>),
    Upgrade,
    Offline(crate::offline::Options, Option<PathBuf>),
    Start,
    Stop,
    Uninstall,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Missing,
    Stopped,
    Running,
    Pending,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn last() -> String {
    err(io::Error::last_os_error())
}
fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
// SAFETY: caller supplies the null-terminated UTF-16 field of a live Windows structure.
unsafe fn os_string(ptr: *const u16) -> OsString {
    let mut n = 0;
    if !ptr.is_null() {
        while *ptr.add(n) != 0 {
            n += 1;
        }
    }
    if n == 0 {
        OsString::new()
    } else {
        OsString::from_wide(std::slice::from_raw_parts(ptr, n))
    }
}
fn root() -> Res<PathBuf> {
    let mut p = null_mut();
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut p);
        if hr < 0 || p.is_null() {
            return Err(format!(
                "{} ({hr:#x})",
                tr("Program Files 不可用", "Program Files unavailable")
            ));
        }
        let dir = PathBuf::from(os_string(p)).join("LX800 Studio");
        CoTaskMemFree(p.cast());
        Ok(dir)
    }
}
fn image(root: &Path) -> String {
    format!("\"{}\" --service-run", root.join(EXE).display())
}

struct Sc(SC_HANDLE);
impl Drop for Sc {
    fn drop(&mut self) {
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}
impl Sc {
    fn manager(create: bool) -> Res<Self> {
        let access = SC_MANAGER_CONNECT | if create { SC_MANAGER_CREATE_SERVICE } else { 0 };
        let h = unsafe { OpenSCManagerW(null(), null(), access) };
        if h.is_null() {
            Err(last())
        } else {
            Ok(Self(h))
        }
    }
    fn find(&self, access: u32) -> Res<Option<Self>> {
        let h = unsafe { OpenServiceW(self.0, NAME, SERVICE_QUERY_STATUS | access) };
        if !h.is_null() {
            Ok(Some(Self(h)))
        } else if unsafe { GetLastError() } == ERROR_SERVICE_DOES_NOT_EXIST {
            Ok(None)
        } else {
            Err(last())
        }
    }
    fn version(&self) -> Res<Option<String>> {
        let mut words = [0usize; 1024];
        let mut needed = 0;
        let p = words.as_mut_ptr().cast::<u8>();
        unsafe {
            if QueryServiceConfig2W(
                self.0,
                SERVICE_CONFIG_DESCRIPTION,
                p,
                size_of::<[usize; 1024]>() as u32,
                &mut needed,
            ) == 0
            {
                return Err(last());
            }
            let desc = os_string((*p.cast::<SERVICE_DESCRIPTIONW>()).lpDescription);
            Ok(desc
                .to_string_lossy()
                .strip_prefix("LumaArc v")
                .map(str::to_owned))
        }
    }
    fn stamp(&self) -> Res<()> {
        let mut text = wide(format!("LumaArc v{}", env!("CARGO_PKG_VERSION")));
        let desc = SERVICE_DESCRIPTIONW {
            lpDescription: text.as_mut_ptr(),
        };
        if unsafe {
            ChangeServiceConfig2W(
                self.0,
                SERVICE_CONFIG_DESCRIPTION,
                (&desc as *const SERVICE_DESCRIPTIONW).cast(),
            )
        } == 0
        {
            return Err(last());
        }
        Ok(())
    }
    fn register(&self, dir: &Path) -> Res<Self> {
        let h = unsafe {
            CreateServiceW(
                self.0,
                NAME,
                w!("LumaArc · TCOMAS LX800 Display"),
                SERVICE_START
                    | SERVICE_STOP
                    | SERVICE_QUERY_STATUS
                    | SERVICE_CHANGE_CONFIG
                    | DELETE,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                wide(image(dir)).as_ptr(),
                null(),
                null_mut(),
                null(),
                wide(ACCOUNT).as_ptr(),
                null(),
            )
        };
        if h.is_null() {
            Err(last())
        } else {
            Ok(Self(h))
        }
    }
    fn check_owner(&self, dir: &Path) -> Res<()> {
        // QueryServiceConfig caps the response at 8 KiB. Use aligned backing storage.
        let mut buf = [0usize; 8192 / size_of::<usize>()];
        let mut used = 0;
        let p = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        unsafe {
            if QueryServiceConfigW(self.0, p, 8192, &mut used) == 0 {
                return Err(last());
            }
            let cfg = &*p;
            if cfg.dwServiceType != SERVICE_WIN32_OWN_PROCESS
                || !os_string(cfg.lpBinaryPathName).eq_ignore_ascii_case(OsStr::new(&image(dir)))
                || !os_string(cfg.lpServiceStartName).eq_ignore_ascii_case(OsStr::new(ACCOUNT))
            {
                return Err(tr(
                    "同名 Windows 服务不属于此程序，已取消操作",
                    "A different Windows service already uses this name.",
                )
                .into());
            }
        }
        Ok(())
    }
    fn info(&self) -> Res<SERVICE_STATUS_PROCESS> {
        let mut s = SERVICE_STATUS_PROCESS::default();
        let mut used = 0;
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&mut s as *mut SERVICE_STATUS_PROCESS).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut used,
            )
        } == 0
        {
            Err(last())
        } else {
            Ok(s)
        }
    }
    fn wait(&self, goal: u32) -> Res<()> {
        let start = Instant::now();
        loop {
            let s = self.info()?;
            if s.dwCurrentState == goal {
                return Ok(());
            }
            if goal == SERVICE_RUNNING && s.dwCurrentState == SERVICE_STOPPED {
                return Err(format!(
                    "{} ({}/{})",
                    tr("服务启动失败", "Service failed to start"),
                    s.dwWin32ExitCode,
                    s.dwServiceSpecificExitCode
                ));
            }
            if start.elapsed() >= Duration::from_secs(20) {
                return Err(
                    tr("等待服务切换状态超时", "Timed out waiting for the service.").into(),
                );
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    fn start(&self) -> Res<()> {
        match self.info()?.dwCurrentState {
            SERVICE_RUNNING => return Ok(()),
            SERVICE_START_PENDING => return self.wait(SERVICE_RUNNING),
            SERVICE_STOP_PENDING => self.wait(SERVICE_STOPPED)?,
            SERVICE_STOPPED => (),
            _ => {
                return Err(tr(
                    "服务状态异常，无法启动",
                    "Cannot start the service in its current state.",
                )
                .into())
            }
        }
        if unsafe { StartServiceW(self.0, 0, null()) } == 0 {
            return Err(last());
        }
        self.wait(SERVICE_RUNNING)?;
        thread::sleep(Duration::from_millis(400));
        self.wait(SERVICE_RUNNING)
    }
    fn stop(&self) -> Res<()> {
        let mut s = self.info()?;
        if s.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if s.dwCurrentState == SERVICE_START_PENDING {
            self.wait(SERVICE_RUNNING)?;
            s = self.info()?;
        }
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, s.dwProcessId) };
        let process = (!h.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(h) });
        if s.dwCurrentState != SERVICE_STOP_PENDING
            && unsafe {
                ControlService(self.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default())
            } == 0
        {
            return Err(last());
        }
        self.wait(SERVICE_STOPPED)?;
        if let Some(h) = process {
            if unsafe { WaitForSingleObject(h.as_raw_handle(), 5000) } != WAIT_OBJECT_0 {
                return Err(tr(
                    "服务进程退出超时",
                    "Timed out waiting for the service to exit.",
                )
                .into());
            }
        }
        Ok(())
    }
    fn remove(&self) -> Res<()> {
        if unsafe { DeleteService(self.0) } == 0 {
            Err(last())
        } else {
            Ok(())
        }
    }
}

fn info() -> Res<Option<SERVICE_STATUS_PROCESS>> {
    Sc::manager(false)?.find(0)?.map(|s| s.info()).transpose()
}
pub fn status() -> Res<Status> {
    Ok(match info()?.map(|s| s.dwCurrentState) {
        None => Status::Missing,
        Some(SERVICE_RUNNING) => Status::Running,
        Some(SERVICE_STOPPED) => Status::Stopped,
        _ => Status::Pending,
    })
}

// No user-writable control channel. The small diagnostic ring is read-only for
// interactive users and goes away with the service process.
pub const MIN_LIGHT: u8 = 25;
const LIGHT_FILE: &str = "brightness.dat";
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Light {
    pub level: u8,
    pub off: bool,
    pub shutdown: bool,
}
impl Default for Light {
    fn default() -> Self {
        Self {
            level: 100,
            off: false,
            shutdown: false,
        }
    }
}
static SCREEN_OFF: AtomicBool = AtomicBool::new(false);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
impl Light {
    fn bytes(self) -> [u8; 4] {
        [
            self.level.clamp(MIN_LIGHT, 100),
            self.off as u8,
            self.shutdown as u8,
            1,
        ]
    }
    fn decode(b: [u8; 4]) -> Option<Self> {
        (b[0] <= 100 && b[1] <= 1 && b[2] <= 1 && b[3] == 1).then_some(Self {
            level: b[0].max(MIN_LIGHT),
            off: b[1] != 0,
            shutdown: b[2] != 0,
        })
    }
    fn effective(self, off: bool, shutdown: bool) -> u8 {
        if (off && self.off) || (shutdown && self.shutdown) {
            MIN_LIGHT
        } else {
            self.level.max(MIN_LIGHT)
        }
    }
    pub fn target(self) -> u8 {
        self.effective(
            SCREEN_OFF.load(Ordering::Acquire),
            SHUTTING_DOWN.load(Ordering::Acquire),
        )
    }
    pub fn load() -> Option<Self> {
        use std::io::Read;
        let mut bytes = [0; 4];
        File::open(root().ok()?.join(LIGHT_FILE))
            .ok()?
            .read_exact(&mut bytes)
            .ok()?;
        Self::decode(bytes)
    }
    pub fn save(self) -> Res<()> {
        OpenOptions::new()
            .access_mode(0x100002)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root()?.join(LIGHT_FILE))
            .map_err(err)?
            .write_all(&self.bytes())
            .map_err(err)
    }
}
// The first two words hold the live and offline light options.
const RATE_OFFSET: u64 = 8;
pub fn monitor_rate() -> Option<u32> {
    use std::os::windows::fs::FileExt;
    if cfg!(test) {
        return None;
    }
    let mut b = [0u8; 1];
    File::open(root().ok()?.join(LIGHT_FILE))
        .ok()?
        .seek_read(&mut b, RATE_OFFSET)
        .ok()?;
    let rate = u32::from(b[0]);
    (1..=crate::clock::HZ as u32)
        .contains(&rate)
        .then_some(rate)
}
pub fn set_monitor_rate(rate: u32) -> Res<()> {
    use std::os::windows::fs::FileExt;
    if !(1..=crate::clock::HZ as u32).contains(&rate) {
        return Err("Invalid refresh rate".into());
    }
    if cfg!(test) {
        return Ok(());
    }
    let file = OpenOptions::new()
        .access_mode(0x100002)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root()?.join(LIGHT_FILE))
        .map_err(err)?;
    if file.seek_write(&[rate as u8], RATE_OFFSET).map_err(err)? != 1 {
        return Err("Refresh rate write failed".into());
    }
    Ok(())
}
pub fn shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::Acquire)
}
pub fn offline_options() -> Option<crate::offline::Options> {
    use std::io::Read;
    let mut b = [0; 8];
    File::open(root().ok()?.join(LIGHT_FILE))
        .ok()?
        .read_exact(&mut b)
        .ok()?;
    crate::offline::Options::parse(u32::from_le_bytes(b[4..].try_into().ok()?)).ok()
}
pub fn exit_brightness(light: Option<Light>) -> Option<u8> {
    if shutting_down() && light.is_some_and(|v| v.shutdown) {
        return Some(MIN_LIGHT);
    }
    offline_options()
        .map(|v| if v.mode == 2 { 0 } else { v.level })
        .or_else(|| light.map(|v| v.target()))
}
fn init_light(dir: &Path) -> Res<()> {
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL};
    let path = dir.join(LIGHT_FILE);
    if path.try_exists().map_err(err)? {
        return Ok(());
    }
    // Only the four-byte settings file is writable by the interactive desktop.
    secure(
        "D:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FR;;;LS)(A;;0x12008b;;;IU)",
        |sa| {
            let h = unsafe {
                CreateFileW(
                    wide(&path).as_ptr(),
                    0x40000000,
                    FILE_SHARE_READ,
                    sa,
                    CREATE_NEW,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return Err(last());
            }
            let mut f = File::from(unsafe { OwnedHandle::from_raw_handle(h) });
            f.write_all(&Light::default().bytes()).map_err(err)
        },
    )
}
fn secure<T>(acl: &str, create: impl FnOnce(&SECURITY_ATTRIBUTES) -> Res<T>) -> Res<T> {
    unsafe {
        let mut sd = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(acl).as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return Err(last());
        }
        let result = create(&SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        });
        LocalFree(sd);
        result
    }
}
const SLOT: usize = 64;
const SLOT_COUNT: usize = 8;
const SIZE: usize = (1 + SLOT_COUNT * SLOT) * size_of::<u32>();
fn diag_name(pid: u32) -> Vec<u16> {
    wide(format!(r"Global\LX800Studio.Diag.{pid}"))
}
fn create_ring(name: &[u16]) -> Res<OwnedHandle> {
    secure(
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;LS)(A;;GR;;;AU)",
        |sa| {
            let h = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    sa,
                    PAGE_READWRITE,
                    0,
                    SIZE as u32,
                    name.as_ptr(),
                )
            };
            if h.is_null() {
                return Err(last());
            }
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let handle = unsafe { OwnedHandle::from_raw_handle(h) };
            if exists {
                return Err(tr("诊断通道已存在", "Diagnostic channel is already in use.").into());
            }
            Ok(handle)
        },
    )
}
fn mapped<T>(file: &OwnedHandle, access: u32, op: impl FnOnce(&[AtomicU32]) -> T) -> Res<T> {
    let view = unsafe { MapViewOfFile(file.as_raw_handle(), access, 0, 0, SIZE) };
    if view.Value.is_null() {
        return Err(last());
    }
    // Mapping starts on a page boundary. Each reader copies atomic words before unmapping.
    let output = op(unsafe { std::slice::from_raw_parts(view.Value.cast(), SIZE / 4) });
    unsafe {
        UnmapViewOfFile(view);
    }
    Ok(output)
}
fn publish(file: &OwnedHandle, msg: &str) -> Res<()> {
    mapped(file, FILE_MAP_WRITE, |mem| {
        let n = mem[0].load(Ordering::Relaxed);
        let k = 1 + (n as usize % SLOT_COUNT) * SLOT;
        let mut data = [0u8; SLOT * 4];
        let len = msg.floor_char_boundary(data.len() - 1);
        data[..len].copy_from_slice(&msg.as_bytes()[..len]);
        mem[0].store(n | 0x80000000, Ordering::SeqCst);
        for (i, word) in data.as_chunks::<4>().0.iter().enumerate() {
            mem[k + i].store(u32::from_le_bytes(*word), Ordering::SeqCst);
        }
        mem[0].store((n + 1) & 0x7fffffff, Ordering::SeqCst);
    })
}
fn recent(file: &OwnedHandle) -> Res<Vec<String>> {
    mapped(file, FILE_MAP_READ, |mem| {
        for _ in 0..5 {
            let n = mem[0].load(Ordering::SeqCst) as usize;
            if n >= 0x80000000 {
                thread::yield_now();
                continue;
            }
            let mut lines = Vec::new();
            for i in n.saturating_sub(SLOT_COUNT)..n {
                let k = 1 + (i % SLOT_COUNT) * SLOT;
                let bytes: Vec<u8> = mem[k..k + SLOT]
                    .iter()
                    .flat_map(|w| w.load(Ordering::SeqCst).to_le_bytes())
                    .take_while(|&b| b != 0)
                    .collect();
                lines.push(String::from_utf8_lossy(&bytes).into_owned());
            }
            if mem[0].load(Ordering::SeqCst) as usize == n {
                return lines;
            }
        }
        Vec::new()
    })
}
/// The single display worker publishes connection state and bounded cadence summaries.
/// Use short public status messages without media paths or personal data.
pub fn report(message: &str) {
    if let Some(h) = DIAG.get() {
        let _ = publish(h, message);
    }
}
pub fn diagnostics() -> Res<Vec<String>> {
    let Some(s) = info()? else {
        return Ok(Vec::new());
    };
    if s.dwCurrentState != SERVICE_RUNNING {
        if s.dwWin32ExitCode != 0 {
            return Ok(vec![format!(
                "{} {}/{}",
                tr("服务已停止，错误", "Service stopped, error"),
                s.dwWin32ExitCode,
                s.dwServiceSpecificExitCode
            )]);
        }
        return Ok(vec![]);
    }
    let h = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, diag_name(s.dwProcessId).as_ptr()) };
    if h.is_null() {
        return Err(tr(
            "服务已启动，未取得屏幕连接状态",
            "Service running. Display status is unavailable.",
        )
        .into());
    }
    recent(&unsafe { OwnedHandle::from_raw_handle(h) })
}

// Reject remote shares, alternate data streams and reparse points. Installer
// copies bytes into newly created files, never source permissions.
fn local(path: &Path) -> Res<()> {
    let s = path
        .to_str()
        .ok_or(tr("文件路径编码无效", "Invalid path encoding."))?;
    let b = s.as_bytes();
    if b.len() < 4
        || !b[0].is_ascii_alphabetic()
        || b[1] != b':'
        || !matches!(b[2], b'\\' | b'/')
        || s[3..].contains([':', '"', '\0'])
        || s[3..].split(['\\', '/']).any(|x| x.ends_with([' ', '.']))
    {
        return Err(tr(
            "服务文件必须位于本机固定磁盘",
            "Use a local fixed disk for service files.",
        )
        .into());
    }
    let drive = wide(format!("{}:\\", b[0] as char));
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
        return Err(tr(
            "服务文件不能使用网络盘或移动盘",
            "Network and removable drives are unsupported.",
        )
        .into());
    }
    let mut parts: Vec<_> = path.ancestors().collect();
    parts.reverse();
    for item in parts {
        if fs::symlink_metadata(item).map_err(err)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(tr(
                "服务路径不能包含重解析点",
                "Service paths must not contain reparse points.",
            )
            .into());
        }
    }
    Ok(())
}
fn copy_local(src: &Path, dst: &Path, max: u64) -> Res<()> {
    local(src)?;
    let mut from = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(src)
        .map_err(err)?;
    let meta = from.metadata().map_err(err)?;
    if !meta.is_file()
        || meta.len() == 0
        || meta.len() > max
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(tr(
            "服务文件无效或超出大小限制",
            "Invalid or oversized service file.",
        )
        .into());
    }
    let mut out = File::create_new(dst).map_err(err)?;
    let n = io::copy(&mut from, &mut out).map_err(err)?;
    if n != meta.len() {
        return Err(tr("服务文件复制不完整", "Incomplete service file copy.").into());
    }
    out.sync_all().map_err(err)
}
fn discard(path: &Path) -> Res<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(e)),
    }
}
fn valid_lxv(path: &Path) -> Res<()> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lxv"))
    {
        return Err(tr("仅接受转换后的 .lxv 文件", "Select a prepared .lxv file.").into());
    }
    local(path)
}
fn stage(dir: &Path, source: Option<&Path>) -> Res<()> {
    let exe = std::env::current_exe().map_err(err)?;
    copy_local(&exe, &dir.join("next.exe"), 128 * 1024 * 1024)?;
    let mut lang = File::create_new(dir.join("next.lang")).map_err(err)?;
    lang.write_all(tr("zh-CN", "en").as_bytes()).map_err(err)?;
    lang.sync_all().map_err(err)?;
    if let Some(path) = source {
        valid_lxv(path)?;
        let copy = dir.join("next.lxv");
        copy_local(path, &copy, LIMIT)?;
        let mut clip = crate::media::Clip::open(&copy)?;
        let mut frame = Vec::new();
        for _ in 0..clip.count {
            clip.next(&mut frame)?;
        }
    }
    Ok(())
}

fn swap(dir: &Path, go: impl FnOnce() -> Res<()>) -> Res<()> {
    replace_files(dir, false, go)
}
fn replace_files(dir: &Path, engine_only: bool, go: impl FnOnce() -> Res<()>) -> Res<()> {
    let mut moved = Vec::new();
    let mut placed = Vec::new();
    let result = (|| {
        for (name, next, old) in [
            (EXE, "next.exe", "prior.exe"),
            (MEDIA, "next.lxv", "prior.lxv"),
            (LOCALE, "next.lang", "prior.lang"),
        ] {
            if engine_only && name != EXE {
                continue;
            }
            let (live, temp, backup) = (dir.join(name), dir.join(next), dir.join(old));
            if backup.try_exists().map_err(err)? {
                return Err(tr(
                    "存在上次未恢复的服务备份，原文件已保留",
                    "Unrestored service backup found. Original files preserved.",
                )
                .into());
            }
            if live.try_exists().map_err(err)? {
                fs::rename(&live, &backup).map_err(err)?;
                moved.push((backup, live.clone()));
            }
            if temp.try_exists().map_err(err)? {
                fs::rename(&temp, &live).map_err(err)?;
                placed.push(live);
            }
        }
        go()
    })();
    if let Err(problem) = result {
        for path in placed {
            discard(&path)?;
        }
        for (backup, live) in moved {
            fs::rename(backup, live)
                .map_err(|e| format!("{problem} · {} {e}", tr("回退失败", "Rollback failed")))?;
        }
        return Err(problem);
    }
    for (backup, _) in moved {
        discard(&backup)?;
    }
    Ok(())
}
fn install(scm: &Sc, existing: Option<&Sc>, dir: &Path, source: Option<&Path>) -> Res<()> {
    if existing.is_none() {
        secure(
            "D:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)(A;OICI;0x1200a9;;;LS)",
            |sa| {
                if unsafe { CreateDirectoryW(wide(dir).as_ptr(), sa) } == 0 {
                    return Err(format!(
                        "{} {}",
                        tr("不能创建独立服务目录。", "Cannot create service directory."),
                        last()
                    ));
                }
                Ok(())
            },
        )?;
    }
    local(dir)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join("update.lock"))
        .map_err(err)?;
    let mut created = None;
    let result = (|| {
        for n in ["next.exe", "next.lxv", "next.lang"] {
            discard(&dir.join(n))?;
        }
        init_light(dir)?;
        stage(dir, source)?;
        let mut restart = false;
        if let Some(s) = existing {
            restart = s.info()?.dwCurrentState == SERVICE_RUNNING;
            s.stop()?;
        }
        let result = swap(dir, || {
            let s = if let Some(s) = existing {
                s
            } else {
                created.insert(scm.register(dir)?)
            };
            if let Err(e) = s.start().and_then(|_| s.stamp()) {
                let _ = s.stop();
                if existing.is_none() {
                    s.remove()?;
                }
                return Err(e);
            }
            Ok(())
        });
        if result.is_err() && restart {
            if let Some(s) = existing {
                s.start().map_err(|e| {
                    format!(
                        "{} {e}",
                        tr(
                            "原服务恢复启动失败",
                            "Could not restart the original service."
                        )
                    )
                })?;
            }
        }
        result
    })();
    for n in ["next.exe", "next.lxv", "next.lang"] {
        let _ = discard(&dir.join(n));
    }
    drop(lock);
    if result.is_err() && existing.is_none() {
        let _ = discard(&dir.join("update.lock"));
        let _ = discard(&dir.join(LIGHT_FILE));
        let _ = fs::remove_dir(dir);
    }
    result
}
pub fn installed_version() -> Res<Option<String>> {
    match Sc::manager(false)?.find(SERVICE_QUERY_CONFIG)? {
        Some(s) => {
            s.check_owner(&root()?)?;
            s.version()
        }
        None => Ok(None),
    }
}
pub fn sync_service() -> Res<()> {
    if status()? == Status::Missing
        || installed_version()?.as_deref() == Some(env!("CARGO_PKG_VERSION"))
    {
        return Ok(());
    }
    elevate(Action::Upgrade)?;
    if installed_version()?.as_deref() != Some(env!("CARGO_PKG_VERSION")) {
        return Err("Service version mismatch".into());
    }
    Ok(())
}
fn migrate_levels(path: &Path) -> Res<()> {
    use std::os::windows::fs::FileExt;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(err)?;
    for offset in [0, 6] {
        let mut level = [0u8];
        if f.seek_read(&mut level, offset).map_err(err)? == 1
            && level[0] < MIN_LIGHT
            && f.seek_write(&[MIN_LIGHT], offset).map_err(err)? != 1
        {
            return Err("LCD migration failed".into());
        }
    }
    f.sync_all().map_err(err)
}
fn await_playback(s: &Sc) -> Res<()> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        if s.info()?.dwCurrentState != SERVICE_RUNNING {
            break;
        }
        if diagnostics().is_ok_and(|lines| lines.iter().any(|line| line == "已连接，正在播放"))
        {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(120));
    }
    Err("LCD handshake or first frame failed".into())
}
// Called under update.lock. Keep the existing clip, locale and start mode.
fn upgrade(s: &Sc, dir: &Path) -> Res<()> {
    if s.version()?.as_deref() == Some(env!("CARGO_PKG_VERSION")) {
        return Ok(());
    }
    let running = match s.info()?.dwCurrentState {
        SERVICE_RUNNING => true,
        SERVICE_STOPPED => false,
        _ => return Err("Service transition pending".into()),
    };
    let next = dir.join("next.exe");
    discard(&next)?;
    copy_local(
        &std::env::current_exe().map_err(err)?,
        &next,
        128 * 1024 * 1024,
    )?;
    if running {
        s.stop()?
    }
    let result = replace_files(dir, true, || {
        migrate_levels(&dir.join(LIGHT_FILE))?;
        if running {
            if let Err(e) = s.start().and_then(|_| await_playback(s)) {
                s.stop()?;
                return Err(e);
            }
        }
        if let Err(e) = s.stamp() {
            if running {
                s.stop()?
            }
            return Err(e);
        }
        Ok(())
    });
    if result.is_err() && running {
        s.start()?
    }
    discard(&next)?;
    result
}
fn manage(action: Action) -> Res<()> {
    if unsafe { IsUserAnAdmin() } == 0 {
        return Err(tr(
            "请使用面板的服务按钮或管理员权限执行",
            "Use the service controls or run as administrator.",
        )
        .into());
    }
    let dir = root()?;
    let scm = Sc::manager(matches!(action, Action::Install(_)))?;
    let s = scm.find(
        SERVICE_START | SERVICE_STOP | SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG | DELETE,
    )?;
    if let Some(s) = s.as_ref() {
        s.check_owner(&dir)?;
        local(&dir)?;
    }
    if let Action::Install(src) = action {
        return install(&scm, s.as_ref(), &dir, src.as_deref());
    }
    let Some(s) = s else {
        return if action == Action::Uninstall {
            Ok(())
        } else {
            Err(tr("服务尚未安装", "Service not installed.").into())
        };
    };
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join("update.lock"))
        .map_err(err)?;
    match action {
        Action::Upgrade => upgrade(&s, &dir),
        Action::Offline(opt, src) => {
            use std::os::windows::fs::FileExt;
            let data = src
                .map(|path| {
                    valid_lxv(&path)?;
                    crate::offline::prepare(&path, opt.mode)
                })
                .transpose()?;
            let running = s.info()?.dwCurrentState == SERVICE_RUNNING;
            if running {
                s.stop()?;
            }
            let result = crate::offline::program(opt, data.as_deref()).and_then(|()| {
                let f = OpenOptions::new()
                    .write(true)
                    .open(dir.join(LIGHT_FILE))
                    .map_err(err)?;
                if f.seek_write(&opt.pack().to_le_bytes(), 4).map_err(err)? != 4 {
                    return Err("LCD settings write failed".into());
                }
                Ok(())
            });
            if running {
                s.start()?;
            }
            result
        }
        Action::Start => s.start(),
        Action::Stop => s.stop(),
        Action::Uninstall => {
            s.stop()?;
            s.remove()?;
            drop(s);
            drop(lock);
            for n in [
                EXE,
                LIGHT_FILE,
                MEDIA,
                "next.exe",
                "next.lxv",
                "prior.exe",
                "prior.lxv",
                LOCALE,
                "next.lang",
                "prior.lang",
                "update.lock",
            ] {
                discard(&dir.join(n))?;
            }
            fs::remove_dir(dir).map_err(err)
        }
        _ => unreachable!(),
    }
}

/// Synchronous. Invoke only on an explicit management action, from a worker.
pub fn elevate(action: Action) -> Res<()> {
    if unsafe { IsUserAnAdmin() } != 0 {
        return manage(action);
    }
    let exe = std::env::current_exe().map_err(err)?;
    local(&exe)?;
    let cmd = match action {
        Action::Upgrade => "--service-upgrade".into(),
        Action::Install(None) => "--service-install".into(),
        Action::Install(Some(src)) => {
            valid_lxv(&src)?;
            format!("--service-install \"{}\"", src.display())
        }
        Action::Offline(opt, src) => {
            let mut command = format!("--service-offline {}", opt.pack());
            if let Some(p) = src {
                valid_lxv(&p)?;
                command.push_str(&format!(" \"{}\"", p.display()));
            }
            command
        }
        Action::Start => "--service-start".into(),
        Action::Stop => "--service-stop".into(),
        Action::Uninstall => "--service-uninstall".into(),
    };
    let path = wide(exe);
    let args = wide(cmd);
    let cwd = wide(root()?.parent().ok_or(tr(
        "无法确定安装位置",
        "Cannot determine installation path.",
    ))?);
    let mut cfg = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: path.as_ptr(),
        lpParameters: args.as_ptr(),
        lpDirectory: cwd.as_ptr(),
        nShow: 0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut cfg) == 0 || cfg.hProcess.is_null() {
            return Err(if GetLastError() == ERROR_CANCELLED {
                tr("已取消服务操作", "Service operation canceled.").into()
            } else {
                last()
            });
        }
        let child = OwnedHandle::from_raw_handle(cfg.hProcess);
        let mut code = 0;
        if WaitForSingleObject(child.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(child.as_raw_handle(), &mut code) == 0
        {
            return Err(last());
        }
        if code != 0 {
            return Err(format!(
                "{} ({code})",
                tr(
                    "服务操作失败，请检查素材和服务状态",
                    "Service operation failed. Check the media and service state."
                )
            ));
        }
    }
    Ok(())
}

fn signal(h: usize, state: u32, error: bool) -> bool {
    let pending = matches!(state, SERVICE_START_PENDING | SERVICE_STOP_PENDING);
    let data = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_POWEREVENT
        } else {
            0
        },
        dwWin32ExitCode: if error {
            ERROR_SERVICE_SPECIFIC_ERROR
        } else {
            0
        },
        dwServiceSpecificExitCode: error as u32,
        dwCheckPoint: pending as u32,
        dwWaitHint: if pending { 15000 } else { 0 },
    };
    unsafe { SetServiceStatus(h as SERVICE_STATUS_HANDLE, &data) != 0 }
}
unsafe extern "system" fn control(code: u32, event: u32, data: *mut c_void, _: *mut c_void) -> u32 {
    match code {
        SERVICE_CONTROL_POWEREVENT => {
            use windows_sys::Win32::{
                System::{
                    Power::POWERBROADCAST_SETTING, SystemServices::GUID_CONSOLE_DISPLAY_STATE,
                },
                UI::WindowsAndMessaging::PBT_POWERSETTINGCHANGE,
            };
            if event == PBT_POWERSETTINGCHANGE && !data.is_null() {
                let p = &*data.cast::<POWERBROADCAST_SETTING>();
                if p.PowerSetting.data1 == GUID_CONSOLE_DISPLAY_STATE.data1
                    && p.PowerSetting.data2 == GUID_CONSOLE_DISPLAY_STATE.data2
                    && p.PowerSetting.data3 == GUID_CONSOLE_DISPLAY_STATE.data3
                    && p.PowerSetting.data4 == GUID_CONSOLE_DISPLAY_STATE.data4
                    && p.DataLength == 4
                {
                    SCREEN_OFF.store(p.Data[0] == 0, Ordering::Release);
                }
            }
            0
        }
        SERVICE_CONTROL_SHUTDOWN | SERVICE_CONTROL_STOP => {
            if code == SERVICE_CONTROL_SHUTDOWN {
                SHUTTING_DOWN.store(true, Ordering::Release);
            }
            if let Ok(h) = SCM_STATUS.lock() {
                if *h != 0 && !STOP.swap(true, Ordering::AcqRel) {
                    signal(*h, SERVICE_STOP_PENDING, false);
                }
            }
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
fn play_from(
    dir: &Path,
    play: Play,
    stop: &AtomicBool,
    ready: impl FnOnce() -> Res<()>,
) -> Res<()> {
    let path = dir.join(MEDIA);
    let source = if path.try_exists().map_err(err)? {
        valid_lxv(&path)?;
        crate::media::Clip::open(&path)?;
        Some(path.as_path())
    } else {
        None
    };
    ready()?;
    play(source, stop)
}
unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let h = RegisterServiceCtrlHandlerExW(NAME, Some(control), null()) as usize;
    if h == 0 {
        return;
    }
    if let Ok(mut handle) = SCM_STATUS.lock() {
        *handle = h;
    }
    signal(h, SERVICE_START_PENDING, false);
    let result = (|| {
        let dir = root()?;
        local(&dir)?;
        let play = *PLAYER
            .get()
            .ok_or(tr("缺少服务播放入口", "Service playback is unavailable."))?;
        if let Ok(mapping) = create_ring(&diag_name(std::process::id())) {
            let _ = DIAG.set(mapping);
        }
        report("服务启动，正在连接水冷屏");
        use windows_sys::Win32::{
            System::{
                Power::{RegisterPowerSettingNotification, UnregisterPowerSettingNotification},
                SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            },
            UI::WindowsAndMessaging::DEVICE_NOTIFY_SERVICE_HANDLE,
        };
        let mut notify = 0;
        let result = play_from(&dir, play, &STOP, || {
            if signal(h, SERVICE_RUNNING, false) {
                notify = RegisterPowerSettingNotification(
                    h as _,
                    &GUID_CONSOLE_DISPLAY_STATE,
                    DEVICE_NOTIFY_SERVICE_HANDLE,
                );
                if notify == 0 {
                    report(&format!("Display notification: {}", last()));
                } else {
                    report("显示器状态监听已启用");
                }
                Ok(())
            } else {
                Err(last())
            }
        });
        if notify != 0 {
            UnregisterPowerSettingNotification(notify);
        }
        result
    })();
    if let Ok(mut handle) = SCM_STATUS.lock() {
        *handle = 0;
    }
    signal(h, SERVICE_STOPPED, result.is_err());
}
fn run(play: Play) -> Res<()> {
    PLAYER
        .set(play)
        .map_err(|_| tr("服务已调用", "Service entry already in use."))?;
    let mut name = wide("LX800Studio");
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        Err(last())
    } else {
        Ok(())
    }
}
pub fn dispatch(args: &[OsString], play: Play) -> Option<Res<()>> {
    let verb = args.first()?.to_str()?;
    if !verb.starts_with("--service-") {
        return None;
    }
    Some(match (verb, args.len()) {
        ("--service-offline", 2 | 3) => args[1]
            .to_string_lossy()
            .parse::<u32>()
            .map_err(err)
            .and_then(crate::offline::Options::parse)
            .and_then(|opt| manage(Action::Offline(opt, args.get(2).map(PathBuf::from)))),
        ("--service-sync", 1) => sync_service(),
        ("--service-upgrade", 1) => manage(Action::Upgrade),
        ("--service-run", 1) => run(play),
        ("--service-install", 1) => manage(Action::Install(None)),
        ("--service-install", 2) => manage(Action::Install(Some(PathBuf::from(&args[1])))),
        ("--service-start", 1) => manage(Action::Start),
        ("--service-stop", 1) => manage(Action::Stop),
        ("--service-uninstall", 1) => manage(Action::Uninstall),
        _ => Err(tr("无效的服务参数", "Invalid service arguments.").into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_upgrade_preserves_assets_and_rolls_back() {
        let dir = std::env::temp_dir().join(format!("LumaArc-sync-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for n in [EXE, MEDIA, LOCALE] {
            fs::write(dir.join(n), n).unwrap()
        }
        fs::write(dir.join(LIGHT_FILE), [0, 1, 1, 1, 0, 0, 15, 1, 2]).unwrap();
        migrate_levels(&dir.join(LIGHT_FILE)).unwrap();
        assert_eq!(
            fs::read(dir.join(LIGHT_FILE)).unwrap(),
            [25, 1, 1, 1, 0, 0, 25, 1, 2]
        );
        fs::write(dir.join("next.exe"), "new").unwrap();
        assert!(replace_files(&dir, true, || Err("no handshake".into())).is_err());
        assert_eq!(fs::read_to_string(dir.join(EXE)).unwrap(), EXE);
        fs::write(dir.join("next.exe"), "new").unwrap();
        replace_files(&dir, true, || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(dir.join(EXE)).unwrap(), "new");
        for n in [MEDIA, LOCALE] {
            assert_eq!(fs::read_to_string(dir.join(n)).unwrap(), n)
        }
        for n in [EXE, MEDIA, LOCALE, LIGHT_FILE] {
            discard(&dir.join(n)).unwrap()
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn light_modes() {
        for off in [false, true] {
            for shutdown in [false, true] {
                let v = Light {
                    level: 75,
                    off,
                    shutdown,
                };
                assert_eq!(Light::decode(v.bytes()), Some(v));
                assert_eq!(v.effective(true, false), if off { MIN_LIGHT } else { 75 });
                assert_eq!(
                    v.effective(false, true),
                    if shutdown { MIN_LIGHT } else { 75 }
                );
                assert_eq!(v.effective(false, false), 75);
            }
        }
        assert!(Light::decode([101, 0, 0, 1]).is_none());
    }
    #[test]
    fn status_ring_is_bounded_and_utf8() {
        let name = wide(format!(
            r"Local\LX800Studio.Diag.test.{}",
            std::process::id()
        ));
        let writer = create_ring(&name).unwrap();
        for n in 0..10 {
            publish(&writer, &format!("屏幕连接 {n}")).unwrap();
        }
        let h = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr()) };
        assert!(!h.is_null());
        let reader = unsafe { OwnedHandle::from_raw_handle(h) };
        let lines = recent(&reader).unwrap();
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[0], "屏幕连接 2");
        assert_eq!(lines[7], "屏幕连接 9");
        publish(&writer, &"测".repeat(110)).unwrap();
        assert_eq!(recent(&reader).unwrap()[7], "测".repeat(85));
    }
    #[test]
    fn service_arguments_and_paths() {
        let play: Play = |_, _| panic!("must not start");
        assert!(dispatch(&["--preview".into()], play).is_none());
        assert!(dispatch(&["--service-stop".into(), "--junk".into()], play)
            .unwrap()
            .is_err());
        assert!(dispatch(&["--service-run".into(), "custom".into()], play)
            .unwrap()
            .is_err());
        for p in [
            r"\\host\share\a.lxv",
            r"relative.lxv",
            r"C:\a:stream.lxv",
            r"C:\a\..\b.lxv",
            r"C:\a.bat",
        ] {
            assert!(valid_lxv(Path::new(p)).is_err());
        }
        assert_eq!(
            image(Path::new(r"C:\Program Files\LX800 Studio")),
            r#""C:\Program Files\LX800 Studio\LX800Service.exe" --service-run"#
        );
    }
    #[test]
    fn isolated_service_staging_and_rollback() {
        // No SCM calls, service installation, UAC, device access or child execution.
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("target/lx800-service-test-{}", std::process::id()));
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        fs::create_dir(&dir).unwrap();
        let clip = dir.join("测试 1.lxv");
        let mut frame = Vec::new();
        crate::media::encode(&vec![10; 480 * 480 * 3], 0, &mut frame).unwrap();
        let mut data = b"LXV1\xe0\x01\xe0\x01".to_vec();
        for value in [20, 0, 1, frame.len() as u32, crc32fast::hash(&frame)] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.extend_from_slice(&frame);
        fs::write(&clip, &data).unwrap();
        stage(&dir, Some(&clip)).unwrap();
        let stop = AtomicBool::new(false);
        let ready = AtomicBool::new(false);
        swap(&dir, || {
            play_from(
                &dir,
                |path, stop| {
                    let mut f = crate::media::Clip::open(path.unwrap())?;
                    f.next(&mut vec![])?;
                    stop.store(true, Ordering::Release);
                    Ok(())
                },
                &stop,
                || {
                    ready.store(true, Ordering::Release);
                    Ok(())
                },
            )
        })
        .unwrap();
        assert!(stop.load(Ordering::Acquire) && ready.load(Ordering::Acquire));
        let original = fs::metadata(dir.join(EXE)).unwrap().len();
        let locale = fs::read(dir.join(LOCALE)).unwrap();
        assert_eq!(locale, tr("zh-CN", "en").as_bytes());
        fs::write(dir.join("next.lang"), b"en").unwrap();
        fs::write(dir.join("next.exe"), b"replacement").unwrap();
        assert!(swap(&dir, || Err("simulated startup failure".into())).is_err());
        assert_eq!(fs::metadata(dir.join(EXE)).unwrap().len(), original);
        assert_eq!(fs::read(dir.join(MEDIA)).unwrap(), data);
        assert_eq!(fs::read(dir.join(LOCALE)).unwrap(), locale);
        fs::write(dir.join("next.exe"), b"replacement").unwrap();
        swap(&dir, || {
            play_from(
                &dir,
                |path, _| {
                    assert!(path.is_none());
                    Ok(())
                },
                &stop,
                || Ok(()),
            )
        })
        .unwrap();
        assert!(!dir.join(MEDIA).exists());
        *data.last_mut().unwrap() ^= 1;
        fs::write(&clip, &data).unwrap();
        assert!(stage(&dir, Some(&clip)).is_err());
        for name in [
            "测试 1.lxv",
            "next.exe",
            "next.lxv",
            "next.lang",
            LOCALE,
            EXE,
        ] {
            discard(&dir.join(name)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
