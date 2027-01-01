#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod system;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use system::{metrics, system_accent, system_locale};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

const MEDIA: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "bmp", "gif", "mp4", "mkv", "mov", "webm", "avi", "lxv",
];
const ACTIONS: &[&str] = &[
    "status",
    "gallery",
    "preview",
    "start",
    "background",
    "stop",
    "install",
    "syncService",
    "serviceStart",
    "serviceStop",
    "uninstall",
    "rate",
    "light",
    "offline",
];

#[derive(Default)]
struct Access(Mutex<HashSet<PathBuf>>);

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

impl Access {
    fn remember(&self, path: &Path) -> Result<PathBuf, String> {
        if !path.is_absolute() || !MEDIA.contains(&extension(path).as_str()) || !path.is_file() {
            return Err("INVALID_MEDIA".into());
        }
        self.0.lock().map_err(error)?.insert(path.to_owned());
        Ok(path.to_owned())
    }

    fn approved(&self, path: &Path) -> Result<(), String> {
        if !self.0.lock().map_err(error)?.contains(path) {
            return Err("SELECT_MEDIA_FIRST".into());
        }
        Ok(())
    }
}

#[tauri::command]
async fn pick_media(app: AppHandle) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let selected = app
            .dialog()
            .file()
            .add_filter("LumaArc", MEDIA)
            .blocking_pick_file();
        selected
            .map(|p| {
                app.state::<Access>()
                    .remember(&p.into_path().map_err(error)?)
            })
            .transpose()
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn media_image(app: AppHandle, path: PathBuf) -> Result<String, String> {
    app.state::<Access>().approved(&path)?;
    let mime = match extension(&path).as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpeg",
        "webp" => "webp",
        "gif" => "gif",
        "bmp" => "bmp",
        _ => return Err("UNSUPPORTED_IMAGE".into()),
    };
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Read;
        const LIMIT: usize = 16 * 1024 * 1024;
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(error)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        if bytes.len() > LIMIT {
            return Err("IMAGE_TOO_LARGE".into());
        }
        Ok(format!(
            "data:image/{mime};base64,{}",
            STANDARD.encode(bytes)
        ))
    })
    .await
    .map_err(error)?
}

fn validate(request: &Value, access: &Access) -> Result<(), String> {
    let obj = request.as_object().ok_or("INVALID_REQUEST")?;
    if !obj
        .get("action")
        .and_then(Value::as_str)
        .is_some_and(|v| ACTIONS.contains(&v))
    {
        return Err("UNKNOWN_ACTION".into());
    }
    if let Some(src) = obj.get("source") {
        let src = src.as_str().ok_or("INVALID_MEDIA")?;
        if !matches!(src, "clock" | "lime" | "history" | "standby") {
            access.approved(Path::new(src))?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn run_engine(app: &AppHandle, mut request: Value) -> Result<Value, String> {
    use std::os::windows::process::CommandExt;
    let portable = std::env::current_exe()
        .map_err(error)?
        .with_file_name("LumaArc.exe");
    let (exe, home) = if portable.is_file() {
        let home = portable.parent().ok_or("ENGINE_UNAVAILABLE")?.to_owned();
        (portable, home)
    } else {
        let exe = app
            .path()
            .resource_dir()
            .map_err(error)?
            .join("engine/LumaArc.exe");
        if !exe.is_file() {
            return Err("ENGINE_UNAVAILABLE".into());
        }
        (exe, app.path().app_local_data_dir().map_err(error)?)
    };
    fs::create_dir_all(&home).map_err(error)?;
    let tmp = tempfile::Builder::new()
        .prefix("LumaArc-")
        .tempdir()
        .map_err(error)?;
    let input = tmp.path().join("request.json");
    let report = tmp.path().join("result.json");
    let mut command = std::process::Command::new(&exe);
    if let Some(lang) = request.as_object_mut().and_then(|obj| obj.remove("lang")) {
        match lang.as_str() {
            Some(lang @ ("en" | "zh-CN")) => {
                command.args(["--lang", lang]);
            }
            _ => return Err("INVALID_LANGUAGE".into()),
        }
    }
    fs::write(&input, serde_json::to_vec(&request).map_err(error)?).map_err(error)?;
    let status = command
        .creation_flags(0x08000000)
        .current_dir(exe.parent().ok_or("ENGINE_UNAVAILABLE")?)
        .env("LUMAARC_HOME", &home)
        .arg("--panel-command")
        .arg(&input)
        .arg("--report")
        .arg(&report)
        .status()
        .map_err(error)?;
    let output = fs::read_to_string(&report).map_err(error)?;
    if !status.success() || output.starts_with("ERROR ") {
        return Err(output.trim_start_matches("ERROR ").trim().to_owned());
    }
    let data: Value = serde_json::from_str(&output).map_err(error)?;
    let access = app.state::<Access>();
    for item in std::iter::once(&data).chain(data["assets"].as_array().into_iter().flatten()) {
        if let Some(src) = item["source"].as_str() {
            let _ = access.remember(Path::new(src));
        }
    }
    Ok(data)
}

#[cfg(not(windows))]
fn run_engine(_app: &AppHandle, _request: Value) -> Result<Value, String> {
    Err("ENGINE_UNAVAILABLE".into())
}

#[tauri::command]
async fn panel(app: AppHandle, request: Value) -> Result<Value, String> {
    validate(&request, &app.state::<Access>())?;
    tauri::async_runtime::spawn_blocking(move || run_engine(&app, request))
        .await
        .map_err(error)?
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Access::default())
        .setup(|app| {
            // Tauri takes the requested size in logical pixels, while the
            // work area excludes desktop panels and is in physical pixels.
            if let Some(window) = app.get_webview_window("main") {
                if let Ok(Some(monitor)) = window.current_monitor() {
                    let work = monitor.work_area().size;
                    let scale = monitor.scale_factor();
                    let width = (work.width as f64 / scale - 36.).clamp(400., 1220.);
                    let height = (work.height as f64 / scale - 68.).clamp(320., 800.);
                    if width < 1220. || height < 800. {
                        let _ = window.set_min_size(Some(tauri::LogicalSize::new(
                            width.min(760.),
                            height.min(540.),
                        )));
                        let _ = window.set_size(tauri::LogicalSize::new(width, height));
                        let _ = window.center();
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            panel,
            system_accent,
            system_locale,
            metrics,
            pick_media,
            media_image
        ])
        .run(tauri::generate_context!())
        .expect("LumaArc Desktop");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn panel_requests() {
        let a = Access::default();
        assert!(validate(&json!({"action":"preview","source":"clock"}), &a).is_ok());
        assert!(validate(&json!({"action":"shell"}), &a).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.jpg");
        fs::write(&path, []).unwrap();
        let request = json!({"action":"preview","source":&path});
        assert!(validate(&request, &a).is_err());
        a.remember(&path).unwrap();
        assert!(validate(&request, &a).is_ok());
    }
}
