//! One language setting for the whole control panel. Preserve the original
//! service protocol so existing installations can be monitored without a restart.
use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

static ENGLISH: AtomicBool = AtomicBool::new(false);

fn parse(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "en" | "en-us" | "en-gb" => Some(true),
        "zh" | "zh-cn" | "zh-hans" => Some(false),
        _ => None,
    }
}

pub fn init(arg: Option<&str>) {
    let lang = arg
        .and_then(parse)
        .or_else(|| {
            fs::read_to_string(crate::home().join("language.txt"))
                .ok()
                .and_then(|s| parse(&s))
        })
        .unwrap_or_else(|| {
            // SAFETY: parameterless query. The primary language occupies the low ten bits.
            unsafe { GetUserDefaultUILanguage() & 0x3ff != 4 }
        });
    ENGLISH.store(lang, Ordering::Relaxed);
}

pub fn set_en(en: bool) -> Result<(), String> {
    ENGLISH.store(en, Ordering::Relaxed);
    fs::write(
        crate::home().join("language.txt"),
        if en { "en" } else { "zh-CN" },
    )
    .map_err(|e| {
        format!(
            "{} {e}",
            tr("无法保存语言设置。", "Could not save the language.")
        )
    })?;
    Ok(())
}

pub fn is_en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if is_en() {
        en
    } else {
        zh
    }
}

/// Service status text is stored in its original form. Translate only at
/// the view boundary. Never translate a file name, a device ID or a path.
pub fn localize(text: &str) -> String {
    if is_en() {
        english(text)
    } else {
        text.to_owned()
    }
}

fn english(text: &str) -> String {
    if let Some((desc, hint)) = text.split_once('　') {
        return format!("{}  {}", english(desc), english(hint));
    }
    if let Some(rest) = text.strip_prefix("采样 ") {
        if let Some((n, tail)) = rest.split_once(" 次 · 近 ") {
            if let Some((count, values)) = tail.split_once(" 个间隔均值 ") {
                return format!(
                    "{n} samples · last {count} avg {}",
                    values.replace("范围 ", "range ")
                );
            }
        }
    }
    if let Some(n) = text
        .strip_prefix("正在转换第 ")
        .and_then(|v| v.strip_suffix(" 帧，可点停止取消"))
    {
        return format!("Converting frame {n}. Select Stop to cancel.");
    }
    if let Some(t) = text.strip_prefix("等待水冷屏。") {
        return format!("Waiting for display. {}", english(t));
    }
    if let Some(t) = text.strip_prefix("服务已停止，错误 ") {
        return format!("Service stopped, error {t}");
    }
    if let Some(n) = text.strip_suffix(" 帧") {
        if n.parse::<u32>().is_ok() {
            return format!("{n} frames");
        }
    }
    if text.contains(" · ") {
        return text
            .split(" · ")
            .map(english)
            .collect::<Vec<_>>()
            .join(" · ");
    }
    match text {
        "未安装" => "Not installed",
        "已停止" => "Stopped",
        "运行中" => "Running",
        "处理中" => "Working",
        "状态未知" => "Unknown",
        "服务状态" => "Service",
        "服务启动，正在连接水冷屏" => "Connecting to display",
        "已连接，正在播放" => "Connected and playing",
        "已写入，未收到握手应答" => "Sent with no handshake reply",
        "未收到握手应答" => "No handshake reply",
        "已发送至 LX800" => "Sent to LX800",
        "未能保存设置" => "Could not save settings",
        "旧版动态表盘" => "Classic dial",
        "实时数据" => "Live stats",
        "0.5 秒" => "0.5 s",
        "静态画面" => "Still image",
        "系统时钟" => "System clock",
        "每秒更新" => "Updates every second",
        "正在准备画面…" => "Preparing playback…",
        "正在生成预览…" => "Preparing preview…",
        "已切换素材" => "Media changed",
        "更新实屏请在「系统服务」中保存" => "Save in Service to apply",
        "无托盘播放中，点击「停止」可退出后台" => {
            "Select Stop to end background playback"
        }
        "点击「开始推送」在水冷屏显示" => "Select Start to play on the screen",
        "准备本地服务素材…" => "Preparing service media…",
        "请确认 Windows 服务安装或更新。" => "Confirm the Windows service change.",
        "正在准备无托盘播放…" => "Preparing background playback…",
        "后台正在推送，可关闭本窗口。再次打开后点「停止」即可结束。" => {
            "Playing in background. Reopen and select Stop to end."
        }
        "后台正在转换长素材，准备好后自动推送。点击「停止」可取消。" => {
            "Converting media. Select Stop to cancel."
        }
        "请在「系统服务」中停止服务。" => "Stop playback from the Service tab.",
        "已停止推送，水冷屏由设备自行待机。" => {
            "Stopped. The display controls its idle screen."
        }
        "已取消" => "Canceled",
        _ => text,
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_languages_and_legacy_status() {
        assert_eq!(parse("zh-CN\n"), Some(false));
        assert_eq!(parse("EN"), Some(true));
        assert_eq!(parse("auto"), None);
        assert_eq!(
            english("已发送至 LX800 · 89 帧 · 20 fps · 90°"),
            "Sent to LX800 · 89 frames · 20 fps · 90°"
        );
        assert_eq!(
            english("采样 61 次 · 近 60 个间隔均值 500.0 ms · 范围 498.5–501.8 ms"),
            "61 samples · last 60 avg 500.0 ms · range 498.5–501.8 ms"
        );
        assert_eq!(
            english("实时数据 · 0.5 秒 · 20 fps　更新实屏请在「系统服务」中保存"),
            "Live stats · 0.5 s · 20 fps  Save in Service to apply"
        );
        assert_eq!(english(r"C:\动画\已停止.mp4"), r"C:\动画\已停止.mp4");
    }
}
