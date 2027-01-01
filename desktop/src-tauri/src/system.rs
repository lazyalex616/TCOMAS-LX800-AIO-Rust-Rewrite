use serde_json::{json, Value};

#[tauri::command]
pub fn system_locale() -> Option<String> {
    sys_locale::get_locale()
}

#[tauri::command]
pub async fn system_accent() -> Option<String> {
    tauri::async_runtime::spawn_blocking(accent)
        .await
        .ok()
        .flatten()
}

#[cfg(windows)]
fn accent() -> Option<String> {
    use windows_sys::{core::w, Win32::System::Registry::*};
    let mut color = 0u32;
    let mut size = 4;
    // Explorer stores AccentColorMenu as ABGR.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent"),
            w!("AccentColorMenu"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            std::ptr::addr_of_mut!(color).cast(),
            &mut size,
        )
    };
    (result == 0 && size == 4).then(|| format!("#{:06x}", color.swap_bytes() >> 8))
}

#[cfg(target_os = "macos")]
fn accent() -> Option<String> {
    let out = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleAccentColor"])
        .output()
        .ok()?;
    let key = String::from_utf8(out.stdout).ok()?;
    let color = match key.trim() {
        "-1" => "#8e8e93",
        "0" => "#ff3b30",
        "1" => "#ff9500",
        "2" => "#ffcc00",
        "3" => "#34c759",
        "5" => "#af52de",
        "6" => "#ff2d55",
        _ => "#007aff",
    };
    Some(color.into())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn accent() -> Option<String> {
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "accent-color"])
        .output()
        .ok()?;
    let key = String::from_utf8(out.stdout).ok()?;
    Some(
        match key.trim().trim_matches('\'') {
            "blue" => "#3584e4",
            "teal" => "#2190a4",
            "green" => "#3a944a",
            "yellow" => "#c88800",
            "orange" => "#ed5b00",
            "red" => "#e62d42",
            "pink" => "#d56199",
            "purple" => "#9141ac",
            "slate" => "#6f8396",
            _ => return None,
        }
        .into(),
    )
}

#[cfg(windows)]
#[tauri::command]
pub fn metrics() -> Value {
    use std::sync::Mutex;
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    };
    static PREV: Mutex<Option<(u64, u64)>> = Mutex::new(None);
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ram = if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
        Some(m.dwMemoryLoad)
    } else {
        None
    };
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    let cpu = (|| {
        let mut prev = PREV.lock().ok()?;
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let (idle, total) = (ticks(idle), ticks(kernel) + ticks(user));
        let (i, t) = prev.replace((idle, total))?;
        let dt = total.checked_sub(t)?;
        let active = dt.checked_sub(idle.checked_sub(i)?)?;
        (dt > 0).then(|| (100. * active as f64 / dt as f64).round() as u32)
    })();
    json!({"cpu":cpu,"ram":ram})
}

#[cfg(not(windows))]
#[tauri::command]
pub fn metrics() -> Value {
    use std::sync::{LazyLock, Mutex};
    static SYSTEM: LazyLock<Mutex<sysinfo::System>> =
        LazyLock::new(|| Mutex::new(sysinfo::System::new()));
    let mut sys = SYSTEM.lock().unwrap_or_else(|e| e.into_inner());
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    let ram = (sys.total_memory() > 0)
        .then(|| (100. * sys.used_memory() as f64 / sys.total_memory() as f64).round() as u32);
    json!({"cpu":sys.global_cpu_usage().round() as u32,"ram":ram})
}
