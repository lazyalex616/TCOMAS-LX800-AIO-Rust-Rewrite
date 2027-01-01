//! Win32 front end. The UI owns HWNDs. The worker owns USB and media.
use crate::i18n::{is_en, localize, set_en, tr};
use crate::{Action, Settings, Source, State};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{mpsc::Sender, Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{Dialogs::*, DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED, ODT_BUTTON},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
};

const WINDOW_CLASS: *const u16 = w!("LX800Studio.Panel.1");
const BRAND: &str = "LumaArc";
const LANGUAGE: i32 = 46;
fn title() -> &'static str {
    tr("LumaArc · 弧光", "LumaArc")
}

const WIDTH: i32 = 1160;
const HEIGHT: i32 = 696;
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const TRAY_MSG: u32 = WM_APP + 12;
const HISTORY: i32 = 10;
const FILE: i32 = 12;
const CLOCK: i32 = 13;
const FPS: i32 = 20;
const ROTATION: i32 = 30;
const START: i32 = 40;
const STOP: i32 = 41;
const TRAY: i32 = 42;
const SHOW: i32 = 43;
const EXIT: i32 = 44;
const BACKGROUND: i32 = 45;
const OVERLAY: i32 = 50;
const FILTER: i32 = 60;
const PREV: i32 = 64;
const NEXT: i32 = 65;
const DISPLAY: i32 = 66;
const SERVICE: i32 = 67;
const LIGHT: i32 = 68;
const OFFLINE: i32 = 69;
const MODE: i32 = 100;
const MOON: i32 = 103;
const CHOOSE: i32 = 104;
const WATER: i32 = 105;
const APPLY: i32 = 111;
const UPLOAD: i32 = 112;
const OFF_LEVEL: [u8; 5] = LEVELS;
const DIM_OFF: i32 = 97;
const DIM_SHUT: i32 = 98;
const LEVELS: [u8; 5] = [25, 40, 50, 75, 100];
const INSTALL: i32 = 70;
const RUN: i32 = 71;
const HALT: i32 = 72;
const REMOVE: i32 = 73;
const TILE: i32 = 80;
const PAGE: usize = 9;
const LARGE_TILE: i32 = 132;
const SMALL_TILE: i32 = 88;
use crate::clock::RATES;
const ANGLES: [u32; 4] = [0, 90, 180, 270];
const BG: u32 = 0xf6f8fb;
const PANEL: u32 = 0xffffff;
const HEADER: u32 = 0xffffff;
const INK: u32 = 0x182333;
const MUTED: u32 = 0x607087;
const RULE: u32 = 0xe0e6ee;
const PRIMARY: u32 = 0x006ce3;
const TINT: u32 = 0xe6f2ff;
const SOFT: u32 = 0xf0f3f7;
const WARM: u32 = 0x087e73;
const FAINT: u32 = 0x95a2b2;
const DANGER: u32 = 0xc83f46;
const PAD: i32 = 24;
const SIDE: i32 = 332;
const COL: i32 = SIDE - PAD * 2;
const RIGHT: i32 = WIDTH - SIDE + PAD;
const EDGE: i32 = WIDTH - PAD;
const TOP: i32 = 72;
const FOOT: i32 = 630;
const SHOT: i32 = 424;
const SHOT_X: i32 = (WIDTH - SHOT) / 2;
const SHOT_Y: i32 = 140;
const SCREEN_D: i32 = 480;
const RIM: i32 = 8;
const ACTIVE_MS: u32 = 1000 / crate::clock::HZ as u32;
const IDLE_MS: u32 = 130;
const BAR: i32 = 588;
const FRAME: i32 = 34;
const TAB_H: i32 = 38;
const RAD: i32 = 10;
const PREVIEW_SIZE: usize = (SCREEN_D * SCREEN_D * 4) as usize;
#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: HWND, attr: u32, value: *const u32, size: u32) -> i32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn color(rgb: u32) -> COLORREF {
    rgb.swap_bytes() >> 8
}

#[derive(Clone, Copy)]
struct Scale(i32);
impl Scale {
    fn px(self, dip: i32) -> i32 {
        (dip * self.0 + 48) / 96
    }
    fn rect(self, x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + w),
            bottom: self.px(y + h),
        }
    }
    // Round the diameter once so a fractional Windows scale cannot turn a
    // circle into an ellipse. Center of the original frame is (240, 240).
    fn disc(self, cx: i32, cy: i32, diameter: i32) -> RECT {
        let d = self.px(diameter);
        let left = self.px(cx) - d / 2;
        let top = self.px(cy) - d / 2;
        RECT {
            left,
            top,
            right: left + d,
            bottom: top + d,
        }
    }
    fn screen(self, inset: i32) -> RECT {
        self.disc(WIDTH / 2, SHOT_Y + SHOT / 2, SHOT - 2 * inset)
    }
    unsafe fn size(self) -> (i32, i32) {
        let mut rect = self.rect(0, 0, WIDTH, HEIGHT);
        AdjustWindowRectExForDpi(&mut rect, STYLE, 0, 0, self.0 as u32);
        (rect.right - rect.left, rect.bottom - rect.top)
    }
}

// A single layout model drives native controls, keyboard focus and the
// off-screen DPI tests. Share the same horizontal grid across both panels.
fn controls(large: bool, mut f: impl FnMut(i32, &str, i32, i32, i32, i32)) {
    let mut row = |id: i32, values: &[&str], x: i32, y: i32, gap: i32, h: i32| {
        let count = values.len() as i32;
        let step = (COL + gap) / count;
        for (i, name) in values.iter().enumerate() {
            f(id + i as i32, name, x + i as i32 * step, y, step - gap, h);
        }
    };
    row(
        FILTER,
        &[
            tr("全部", "All"),
            tr("自制", "Originals"),
            tr("新版", "New"),
            tr("旧版", "Classic"),
        ],
        PAD,
        139,
        4,
        FRAME,
    );
    row(
        DISPLAY,
        &[
            tr("画面", "Display"),
            tr("服务", "Service"),
            tr("亮度", "Light"),
            tr("脱机", "Offline"),
        ],
        RIGHT,
        89,
        8,
        TAB_H,
    );
    row(
        OVERLAY,
        &[tr("纯画面", "Off"), tr("底栏", "Bottom"), tr("顶栏", "Top")],
        RIGHT,
        188,
        10,
        TAB_H,
    );
    row(
        OVERLAY + 3,
        &[
            tr("原厂仪表", "Preset gauges"),
            tr("更多指标", "More stats"),
        ],
        RIGHT,
        234,
        8,
        TAB_H,
    );
    row(
        FPS,
        &RATES.map(|n| n.to_string()).each_ref().map(String::as_str),
        RIGHT,
        366,
        4,
        TAB_H,
    );
    row(
        ROTATION,
        &ANGLES
            .map(|n| format!("{n}°"))
            .each_ref()
            .map(String::as_str),
        RIGHT,
        460,
        4,
        TAB_H,
    );
    row(
        RUN,
        &[
            tr("启动服务", "Start service"),
            tr("停止服务", "Stop service"),
        ],
        RIGHT,
        367,
        8,
        42,
    );
    row(
        90,
        &["25%", "40%", "50%", "75%", "100%"],
        RIGHT,
        202,
        6,
        FRAME,
    );
    row(
        MODE,
        &[
            tr("待机图", "Wallpaper"),
            tr("开机动画", "Boot loop"),
            tr("熄屏", "Dark"),
        ],
        RIGHT,
        183,
        5,
        FRAME,
    );
    row(
        MOON,
        &[tr("月亮待机图", "Moon"), tr("选择文件", "Choose file")],
        RIGHT,
        233,
        8,
        FRAME,
    );
    row(
        106,
        &["25%", "40%", "50%", "75%", "100%"],
        RIGHT,
        373,
        5,
        FRAME,
    );
    row(95, &["− 5%", "+ 5%"], RIGHT, 246, 8, TAB_H);
    f(
        DIM_OFF,
        tr("显示器息屏时降至最低", "Dim on display off"),
        RIGHT,
        357,
        COL,
        46,
    );
    f(
        DIM_SHUT,
        tr("电脑关机时降至最低", "Dim on shutdown"),
        RIGHT,
        424,
        COL,
        46,
    );
    f(
        WATER,
        tr("待机水温", "Water temperature"),
        RIGHT,
        281,
        COL,
        40,
    );
    f(
        APPLY,
        tr("只应用设置", "Apply settings only"),
        RIGHT,
        510,
        COL,
        40,
    );
    f(
        UPLOAD,
        tr("写入设备并校验", "Write and verify"),
        RIGHT,
        562,
        COL,
        48,
    );
    f(LANGUAGE, tr("EN", "中文"), RIGHT - 245, 18, 80, 36);
    f(
        FILE,
        tr("导入文件", "Import"),
        PAD + COL - 106,
        91,
        106,
        FRAME,
    );
    let (columns, diameter, spacing) = if large {
        (2, LARGE_TILE, 20)
    } else {
        (3, SMALL_TILE, 10)
    };
    for i in 0..if large { 4 } else { PAGE as i32 } {
        f(
            TILE + i,
            tr("素材", "Media"),
            PAD + (i % columns) * (diameter + spacing),
            190 + (i / columns) * (diameter + 26 + spacing),
            diameter,
            diameter + 26,
        );
    }
    f(
        PREV,
        tr("上一页", "Previous page"),
        PAD,
        BAR - FRAME / 2,
        38,
        FRAME,
    );
    f(
        NEXT,
        tr("下一页", "Next page"),
        PAD + COL - 38,
        BAR - FRAME / 2,
        38,
        FRAME,
    );
    f(
        START,
        tr("开始推送", "Start display"),
        RIGHT,
        BAR - 24,
        180,
        48,
    );
    f(STOP, tr("停止", "Stop"), EDGE - 94, BAR - 24, 94, 48);
    f(
        INSTALL,
        tr("保存并启动服务", "Save and start service"),
        RIGHT,
        306,
        COL,
        48,
    );
    f(
        REMOVE,
        tr("卸载服务", "Remove service"),
        RIGHT,
        BAR - 24,
        COL,
        48,
    );
    f(
        BACKGROUND,
        tr("无托盘播放", "Play without tray"),
        RIGHT,
        18,
        (COL - 8) / 2,
        36,
    );
    f(
        TRAY,
        tr("收至托盘", "Hide to tray"),
        EDGE - (COL - 8) / 2,
        18,
        (COL - 8) / 2,
        36,
    );
}
// Thumbnails are deliberately separate from original media. Hold at most
// one page, and reject unbounded input before invoking the decoder.
struct Photo {
    bgr: Vec<u8>,
    w: i32,
    h: i32,
}
fn thumbnail(file: &Path) -> Option<Photo> {
    let f = std::fs::File::open(file).ok()?;
    if f.metadata().ok()?.len() > 512 * 1024 {
        return None;
    }
    let mut dec = jpeg_decoder::Decoder::new(std::io::BufReader::new(f));
    dec.set_max_decoding_buffer_size(256 * 256 * 3);
    dec.read_info().ok()?;
    let info = dec.info()?;
    let (w, h) = (i32::from(info.width), i32::from(info.height));
    if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
        return None;
    }
    let rgb = dec.decode().ok()?;
    let mut bgr = Vec::with_capacity((w * h * 4) as usize);
    match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            for p in rgb.as_chunks::<3>().0 {
                bgr.extend_from_slice(&[p[2], p[1], p[0], 0]);
            }
        }
        jpeg_decoder::PixelFormat::L8 => {
            for c in rgb {
                bgr.extend_from_slice(&[c, c, c, 0]);
            }
        }
        _ => return None,
    }
    if bgr.len() != (w * h * 4) as usize {
        return None;
    }
    Some(Photo { bgr, w, h })
}

pub(crate) struct Asset {
    pub(crate) source: Source,
    name: String,
    pub(crate) group: usize,
    pub(crate) thumb: PathBuf,
}

fn collect(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ty) = entry.file_type() else { continue };
        let p = entry.path();
        if ty.is_dir() {
            collect(&p, depth + 1, out);
        } else if ty.is_file()
            && p.extension().and_then(|e| e.to_str()).is_some_and(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "mp4"
                        | "mov"
                        | "webm"
                        | "gif"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "bmp"
                        | "lxv"
                )
            })
        {
            out.push(p);
        }
    }
}

pub(crate) fn gallery(root: &Path) -> Vec<Asset> {
    let packaged = std::env::var_os("LUMAARC_ASSETS")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(crate::exe_dir);
    let thumbs = root.join("thumbs");
    let mut items = Vec::new();
    if ["Family.lxv", "Recovered.mp4", "Recovered.lxv"]
        .iter()
        .any(|p| root.join(p).is_file())
    {
        items.push(Asset {
            source: Source::History,
            name: "上次动画".into(),
            group: 1,
            thumb: thumbs.join("Recovered.jpg"),
        });
    }
    items.push(Asset {
        source: Source::Clock,
        name: "石墨时钟".into(),
        group: 1,
        thumb: PathBuf::new(),
    });
    items.push(Asset {
        source: Source::Lime,
        name: "青柠时钟".into(),
        group: 1,
        thumb: PathBuf::new(),
    });
    for (group, folder) in [(1, "built-in"), (2, "presets"), (3, "legacy")] {
        let mut paths = Vec::new();
        collect(&root.join(folder), 0, &mut paths);
        if !cfg!(test) && paths.is_empty() && packaged != root {
            collect(&packaged.join(folder), 0, &mut paths);
        }
        if !cfg!(test) && group == 2 && paths.is_empty() {
            if let Some(app) = std::env::var_os("APPDATA") {
                collect(
                    &PathBuf::from(app).join(r"T'OWEI\led-assets\lx800"),
                    0,
                    &mut paths,
                );
            }
        }
        paths.sort_by_cached_key(|p| {
            let name = p.file_stem().unwrap_or_default().to_string_lossy();
            let head = name.trim_end_matches(|ch: char| ch.is_ascii_digit());
            let n = name[head.len()..].parse::<u64>().unwrap_or_default();
            (
                p.parent().map(Path::to_owned),
                if head == "preset_video" { 0 } else { 1 },
                head.to_string(),
                n,
            )
        });
        for p in paths {
            let stem = p.file_stem().unwrap_or_default().to_string_lossy();
            let name = if let Some(n) = stem.strip_prefix("preset_video") {
                format!("视频 {n:0>2}")
            } else if let Some(n) = stem.strip_prefix("preset_systeminfo") {
                format!("仪表 {n:0>2}")
            } else if stem == "full_screen" {
                "全屏背景".into()
            } else {
                stem.replace('_', " ")
            };
            let mut thumb = thumbs.join(format!("{stem}.jpg"));
            if !thumb.is_file() {
                thumb = packaged.join("thumbs").join(format!("{stem}.jpg"));
            }
            items.push(Asset {
                source: Source::File(p),
                name,
                group,
                thumb,
            });
        }
    }
    items
}

// Keep disambiguating suffixes (e.g. two identical designs at different
// scales). Only shorten the tile. The preview retains the complete name.
fn tile_label(name: &str) -> String {
    let (left, right) = name.split_once(' ').unwrap_or(("", name));
    if !left.is_empty() && left.bytes().all(|b| b.is_ascii_digit()) {
        return right.to_string();
    }
    if left == "表盘" {
        return right
            .split_once(' ')
            .map_or(right, |(_, title)| title)
            .to_string();
    }
    name.replace(" 0-", " ")
}

// Localize the gallery name, never the file path or a user's own import.
impl Asset {
    pub(crate) fn display_name(&self, compact: bool) -> String {
        let original = if compact {
            tile_label(&self.name)
        } else {
            self.name.clone()
        };
        if !is_en() {
            return original;
        }
        if let Some(n) = self.name.strip_prefix("视频 ") {
            return format!("Video {n}");
        }
        if let Some(n) = self.name.strip_prefix("仪表 ") {
            return format!("Gauge {n}");
        }
        let name = tile_label(&self.name);
        let value = match name.as_str() {
            "上次动画" => "Last clip",
            "石墨时钟" => "Graphite",
            "青柠时钟" => "Lime",
            "全屏背景" => "Backdrop",
            "晨曦微澜" => "First Light",
            "极夜山岚" => "Polar Night",
            "流光海岸" => "Lightwaves",
            "红瞳" => "Red Eyes",
            "猫耳与饮料" => "Cat Ears",
            "电脑桌" => "Desktop",
            "白发少年" => "Silver Hair",
            "奶瓶" => "Bottle",
            "云下飞碟" => "UFO",
            "蓝色机甲" => "Blue Mech",
            "字标剪影" => "Wordmark",
            "地球" => "Earth",
            "数据框" => "Data Frame",
            "草地" => "Meadow",
            "彩色圆环" => "Color Wheel",
            "海湾" => "Bay",
            "白色圆盘" => "White Dial",
            "地平线" => "Horizon",
            "半圆仪表" => "Half Dial",
            "星芒待机画面" => "Star Standby",
            "星芒开机动画" => "Star Intro",
            "黑色极简" => "Minimal",
            "罗马数字" => "Roman",
            "石墨数字" => "Graphite",
            "白色品牌纹" => "White Dial",
            "天气圆盘" => "Weather",
            _ => {
                for (zh, en) in [
                    ("白色点阵 ", "Dots "),
                    ("洋红点阵 ", "Pink Dots "),
                    ("洋红双刻度 ", "Dual "),
                    ("洋红细刻度 ", "Fine "),
                ] {
                    if let Some(n) = name.strip_prefix(zh) {
                        return format!("{en}{n}");
                    }
                }
                return original;
            }
        };
        value.to_string()
    }
}

fn locked(src: &Source) -> bool {
    matches!(src,Source::File(p) if p.extension().is_some_and(|e|e.eq_ignore_ascii_case("lxv")))
}

fn still(src: &Source) -> bool {
    matches!(src, Source::File(path) if crate::media::is_still(path))
}

struct Panel {
    tx: Sender<Action>,
    state: Arc<Mutex<State>>,
    settings: RefCell<Settings>,
    scale: Cell<Scale>,
    icon: Cell<HICON>,
    design: Cell<usize>,
    taskbar_msg: u32,
    in_tray: Cell<bool>,
    playing: Cell<bool>,
    generation: Cell<u64>,
    frame: RefCell<Option<Vec<u8>>>,
    last_frame: Cell<Instant>,
    timer_ms: Cell<u32>,
    status: RefCell<String>,

    service: RefCell<String>,
    tab: Cell<i32>,
    offline: Cell<crate::offline::Options>,
    media: RefCell<[Option<PathBuf>; 2]>,
    monitor_rate: Cell<u32>,
    light: Cell<crate::service::Light>,
    assets: Vec<Asset>,
    filter: Cell<usize>,
    page: Cell<usize>,
    photos: RefCell<Vec<Option<Photo>>>,
    hover: Cell<i32>,
    using_keys: Cell<bool>,
}
impl Panel {
    fn matching(&self) -> impl Iterator<Item = &Asset> {
        let group = self.filter.get();
        self.assets
            .iter()
            .filter(move |a| group == 0 || a.group == group)
    }
    fn tile(&self, id: i32) -> Option<&Asset> {
        self.matching()
            .nth(self.page.get() * PAGE + (id - TILE) as usize)
    }
    fn pages(&self) -> usize {
        self.matching().count().div_ceil(PAGE).max(1)
    }
    fn load_page(&self) {
        let mut pictures = self.photos.borrow_mut();
        pictures.clear();
        pictures.extend(
            self.matching()
                .skip(self.page.get() * PAGE)
                .take(PAGE)
                .map(|a| {
                    if a.source.is_clock() {
                        crate::clock::Clock::sample(a.source.lime())
                            .ok()
                            .map(|rgb| {
                                let mut bgr = Vec::with_capacity(480 * 480 * 4);
                                for p in rgb.as_chunks::<3>().0 {
                                    bgr.extend_from_slice(&[p[2], p[1], p[0], 0]);
                                }
                                Photo {
                                    bgr,
                                    w: 480,
                                    h: 480,
                                }
                            })
                    } else {
                        thumbnail(&a.thumb)
                    }
                }),
        );
    }
    fn allowed(&self, id: i32) -> bool {
        let cfg = self.settings.borrow();
        let status = self.service.borrow();
        match id {
            OFFLINE => !self.playing.get(),
            MOON | WATER => self.offline.get().mode == 0,
            CHOOSE | 106..=110 => self.offline.get().mode != 2,
            APPLY | UPLOAD => {
                status.as_str() != "处理中" && (id == APPLY || self.offline_source().is_some())
            }
            20..=25 | 50..=54 | 30..=33 if locked(&cfg.source) => false,
            20..=25 => !still(&cfg.source),
            50..=52 | 54 => !cfg.source.is_clock(),
            53 => crate::media::overlay_index(&cfg.source).is_some(),
            60..=63 => {
                id == FILTER
                    || self
                        .assets
                        .iter()
                        .any(|a| a.group == (id - FILTER) as usize)
            }
            PREV => self.page.get() > 0,
            NEXT => self.page.get() + 1 < self.pages(),
            INSTALL => status.as_str() != "处理中",
            RUN => matches!(status.as_str(), "已停止" | "状态未知"),
            HALT => matches!(status.as_str(), "运行中" | "状态未知"),
            REMOVE => !matches!(status.as_str(), "未安装" | "处理中"),
            START | BACKGROUND => !matches!(status.as_str(), "运行中" | "处理中"),
            _ => true,
        }
    }
    fn has_collections(&self) -> bool {
        self.assets.iter().any(|a| a.group > 1)
    }
    fn shown(&self, id: i32) -> bool {
        match id {
            20..=41 | 50..=54 => self.tab.get() == DISPLAY,
            70..=73 => self.tab.get() == SERVICE,
            90..=98 => self.tab.get() == LIGHT,
            100..=112 => self.tab.get() == OFFLINE,
            60..=63 => self.has_collections(),
            80..=88 => self.tile(id).is_some(),
            _ => true,
        }
    }
    unsafe fn update_controls(&self, hwnd: HWND) {
        controls(self.assets.len() <= 4, |id, label, _, _, _, _| {
            let h = GetDlgItem(hwnd, id);
            if h.is_null() {
                return;
            }
            let shown = self.shown(id);
            if shown {
                if (80..=88).contains(&id) {
                    if let Some(a) = self.tile(id) {
                        SetWindowTextW(h, wide(&a.display_name(false)).as_ptr());
                    }
                } else {
                    SetWindowTextW(h, wide(label).as_ptr());
                }
                EnableWindow(h, self.allowed(id) as i32);
                InvalidateRect(h, null(), 0);
            }
            ShowWindow(h, if shown { SW_SHOWNA } else { SW_HIDE });
        });
        InvalidateRect(hwnd, null(), 0);
    }
    unsafe fn change_page(&self, hwnd: HWND, n: usize) {
        self.page.set(n.min(self.pages() - 1));
        self.load_page();
        self.update_controls(hwnd);
    }
    unsafe fn layout(&self, hwnd: HWND, create: bool) -> Result<(), String> {
        let mut result = Ok(());
        controls(self.assets.len() <= 4, |id, label, x, y, w, h| {
            let r = self.scale.get().rect(x, y, w, h);
            if create {
                let button = CreateWindowExW(
                    0,
                    w!("BUTTON"),
                    wide(label).as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    hwnd,
                    id as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
                if button.is_null() {
                    result = Err(std::io::Error::last_os_error().to_string());
                }
            } else {
                MoveWindow(
                    GetDlgItem(hwnd, id),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    1,
                );
            }
        });
        if result.is_ok() {
            self.update_controls(hwnd);
        }
        result
    }

    unsafe fn timer(&self, hwnd: HWND, interval: u32) -> bool {
        if self.timer_ms.get() == interval {
            return true;
        }
        if interval == 0 {
            KillTimer(hwnd, 1);
        } else if SetTimer(hwnd, 1, interval, None) == 0 {
            return false;
        }
        self.timer_ms.set(interval);
        true
    }
    unsafe fn refresh(&self, hwnd: HWND) {
        if self.in_tray.get() {
            return;
        }
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        let playing = self.playing.replace(state.playing) != state.playing;
        let service = *self.service.borrow() != state.service;
        let status = *self.status.borrow() != state.status;
        let fresh = self.generation.replace(state.generation) != state.generation;
        // Move the latest frame into the UI, never copy a full 480² frame
        // under the mutex and never hold that mutex while drawing.
        let update = if fresh { state.preview.take() } else { None };
        if status {
            self.status.borrow_mut().clone_from(&state.status);
        }
        if service {
            self.service.borrow_mut().clone_from(&state.service);
        }
        drop(state);
        let s = self.scale.get();
        let quiet = self.last_frame.get().elapsed() >= Duration::from_millis(330);
        if fresh {
            self.frame
                .replace(update.filter(|v| v.len() == PREVIEW_SIZE));
            self.last_frame.set(Instant::now());
            InvalidateRect(hwnd, &s.screen(RIM), 0);
        }
        // Only animated views need frequent polling. The timer never
        // schedules a repaint unless data or the frame actually changed.
        if self.timer_ms.get() != 0 && (fresh || quiet) {
            self.timer(hwnd, if quiet { IDLE_MS } else { ACTIVE_MS });
        }
        if service {
            self.update_controls(hwnd);
        }
        if playing {
            InvalidateRect(hwnd, &s.rect(0, 0, WIDTH, TOP), 0);
            InvalidateRect(GetDlgItem(hwnd, START), null(), 0);
        }
        if status {
            InvalidateRect(hwnd, &s.rect(0, FOOT, WIDTH, HEIGHT - FOOT), 0);
        }
    }
    unsafe fn hover(&self, hwnd: HWND, id: i32) {
        let old = self.hover.replace(id);
        if old != id {
            for i in [old, id] {
                if i > 0 {
                    let h = GetDlgItem(hwnd, i);
                    if !h.is_null() {
                        InvalidateRect(h, null(), 0);
                    }
                }
            }
        }
    }
    unsafe fn send(&self, hwnd: HWND, action: Action) {
        if self.tx.send(action).is_err() {
            MessageBoxW(
                hwnd,
                wide(tr(
                    "播放线程已停止，请重新打开应用。",
                    "Playback stopped. Reopen LumaArc to continue.",
                ))
                .as_ptr(),
                wide(title()).as_ptr(),
                MB_ICONERROR,
            );
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }

    fn offline_source(&self) -> Option<Settings> {
        let mode = self.offline.get().mode as usize;
        let path = self.media.borrow().get(mode)?.clone();
        let source = match path {
            Some(p) => Source::File(p),
            None if mode == 0 => Source::Clock,
            _ => return None,
        };
        Some(Settings {
            source,
            overlay: 0,
            rotation: 0,
            fps: self.settings.borrow().fps,
        })
    }
    unsafe fn offline_preview(&self, hwnd: HWND) {
        let action = match self.offline_source() {
            Some(s) if s.source.is_clock() => Action::StandbyPreview(false),
            Some(s) if self.offline.get().mode == 0 => Action::StillPreview(s),
            Some(s) => Action::Preview(s),
            None => Action::StandbyPreview(true),
        };
        self.send(hwnd, action);
        self.update_controls(hwnd);
    }
    unsafe fn activate(&self, hwnd: HWND, id: i32, dropped: Option<PathBuf>) {
        let mut cfg = self.settings.borrow().clone();

        if !self.allowed(id) || !self.shown(id) {
            return;
        }
        let mut source = None;
        if self.tab.get() == OFFLINE && (id == FILE || (80..=88).contains(&id)) {
            let p = if id == FILE {
                dropped.or_else(|| pick_file(hwnd))
            } else {
                self.tile(id)
                    .and_then(|a| crate::media::input_path(&a.source).ok())
            };
            if let (Some(path), Some(slot)) = (
                p,
                self.media
                    .borrow_mut()
                    .get_mut(self.offline.get().mode as usize),
            ) {
                *slot = Some(path);
            }
            self.offline_preview(hwnd);
            return;
        }
        match id {
            LANGUAGE => {
                let result = set_en(!is_en());
                SetWindowTextW(hwnd, wide(title()).as_ptr());
                self.update_controls(hwnd);
                if self.in_tray.get() {
                    self.tray_icon(hwnd, NIM_MODIFY);
                }
                if let Err(e) = result {
                    let warning = format!(
                        "{}\n{}",
                        tr(
                            "语言设置无法保存。",
                            "Could not save the language preference."
                        ),
                        localize(&e)
                    );
                    MessageBoxW(
                        hwnd,
                        wide(&warning).as_ptr(),
                        wide(title()).as_ptr(),
                        MB_ICONWARNING,
                    );
                }
                return;
            }
            START => return self.send(hwnd, Action::Start(cfg)),
            BACKGROUND => return self.send(hwnd, Action::Background(cfg)),
            STOP => return self.send(hwnd, Action::Stop),
            INSTALL => return self.send(hwnd, Action::Install(cfg)),
            RUN => return self.send(hwnd, Action::ServiceStart),
            HALT => return self.send(hwnd, Action::ServiceStop),
            REMOVE => return self.send(hwnd, Action::Uninstall),
            90..=98 => {
                let mut next = self.light.get();
                match id {
                    90..=94 => next.level = LEVELS[(id - 90) as usize],
                    95 => next.level = next.level.saturating_sub(5).max(crate::service::MIN_LIGHT),
                    96 => next.level = (next.level + 5).min(100),
                    DIM_OFF => next.off = !next.off,
                    DIM_SHUT => next.shutdown = !next.shutdown,
                    _ => return,
                }
                if !cfg!(test) {
                    if let Err(e) = next.save() {
                        MessageBoxW(
                            hwnd,
                            wide(&format!(
                                "{}\n{e}",
                                tr(
                                    "请先在系统服务中保存当前画面。",
                                    "Save the display in Service first."
                                )
                            ))
                            .as_ptr(),
                            wide(title()).as_ptr(),
                            MB_OK | MB_ICONERROR,
                        );
                        return;
                    }
                }
                self.light.set(next);
                self.update_controls(hwnd);
                return;
            }
            100..=112 => {
                let mut opt = self.offline.get();
                match id {
                    100..=102 => opt.mode = (id - MODE) as u8,
                    MOON => self.media.borrow_mut()[0] = None,
                    CHOOSE => {
                        if let Some(path) = pick_file(hwnd) {
                            self.media.borrow_mut()[opt.mode as usize] = Some(path)
                        } else {
                            return;
                        }
                    }
                    WATER => opt.temp = !opt.temp,
                    106..=110 => opt.level = OFF_LEVEL[(id - 106) as usize],
                    APPLY | UPLOAD => {
                        let src = if id == UPLOAD {
                            self.offline_source()
                        } else {
                            None
                        };
                        self.service.replace("处理中".into());
                        self.update_controls(hwnd);
                        return self.send(hwnd, Action::Offline(opt, src));
                    }
                    _ => return,
                }
                self.offline.set(opt);
                if id <= CHOOSE {
                    self.offline_preview(hwnd)
                } else {
                    self.update_controls(hwnd)
                }
                return;
            }
            DISPLAY | SERVICE | LIGHT | OFFLINE => {
                let prev = self.tab.replace(id);
                if id == OFFLINE {
                    return self.offline_preview(hwnd);
                }
                if prev == OFFLINE {
                    self.send(hwnd, Action::Preview(cfg.clone()));
                }
                // Hidden GUI tests use simulated service states and no live SCM.
                #[cfg(not(test))]
                if id == SERVICE {
                    let current = crate::service_status();
                    if let Ok(mut state) = self.state.try_lock() {
                        state.service = current.into();
                    }
                    self.refresh(hwnd);
                }
                self.update_controls(hwnd);
                return;
            }
            TRAY => {
                SendMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
                return;
            }
            PREV => return self.change_page(hwnd, self.page.get().saturating_sub(1)),
            NEXT => return self.change_page(hwnd, self.page.get() + 1),
            60..=63 => {
                self.filter.set((id - FILTER) as usize);
                return self.change_page(hwnd, 0);
            }
            80..=88 => source = self.tile(id).map(|a| a.source.clone()),
            HISTORY => source = Some(Source::History),
            CLOCK => source = Some(Source::Clock),
            FILE => {
                let Some(path) = dropped.or_else(|| pick_file(hwnd)) else {
                    return;
                };
                if !path.is_file() {
                    MessageBoxW(
                        hwnd,
                        wide(tr(
                            "请选择本地视频、GIF 或图片文件。",
                            "Select a local video, GIF or photo.",
                        ))
                        .as_ptr(),
                        wide(title()).as_ptr(),
                        MB_ICONINFORMATION,
                    );
                    return;
                }
                source = Some(Source::File(path));
            }
            20..=25 if cfg.source.is_clock() => {
                let rate = RATES[(id - FPS) as usize];
                match crate::service::set_monitor_rate(rate) {
                    Ok(()) => {
                        self.monitor_rate.set(rate);
                        self.update_controls(hwnd);
                    }
                    Err(e) => {
                        MessageBoxW(
                            hwnd,
                            wide(&format!(
                                "{}\n{e}",
                                tr("未能保存刷新率", "Could not save refresh rate")
                            ))
                            .as_ptr(),
                            wide(title()).as_ptr(),
                            MB_OK | MB_ICONERROR,
                        );
                    }
                }
                return;
            }
            20..=25 => cfg.fps = RATES[(id - FPS) as usize],
            30..=33 => cfg.rotation = ANGLES[(id - ROTATION) as usize],
            50..=54 => cfg.overlay = (id - OVERLAY) as u32,
            _ => return,
        }
        if let Some(src) = source {
            if src != cfg.source {
                cfg.overlay = crate::media::default_overlay(&src);
                if let Ok(mut state) = self.state.lock() {
                    state.preview = None;
                    state.generation = state.generation.wrapping_add(1);
                }
            }
            cfg.source = src;
        }
        *self.settings.borrow_mut() = cfg.clone();
        self.last_frame.set(Instant::now());
        self.send(hwnd, Action::Preview(cfg));
        self.update_controls(hwnd);
    }
    unsafe fn tray_icon(&self, hwnd: HWND, msg: u32) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY_MSG,
            hIcon: self.icon.get(),
            ..Default::default()
        };
        let tip = wide(tr(
            "LumaArc · 弧光 · 单击打开，右键查看选项",
            "LumaArc · Click to open, right-click for options",
        ));
        data.szTip[..tip.len()].copy_from_slice(&tip);
        Shell_NotifyIconW(msg, &data) != 0
    }

    unsafe fn hide(&self, hwnd: HWND) -> bool {
        if !self.tray_icon(hwnd, NIM_ADD) {
            return false;
        }
        self.in_tray.set(true);
        self.photos.borrow_mut().clear();
        if let Ok(mut state) = self.state.lock() {
            state.visible = false;
        }
        self.timer(hwnd, 0);
        ShowWindow(hwnd, SW_HIDE);
        true
    }

    unsafe fn restore(&self, hwnd: HWND) {
        if self.in_tray.replace(false) {
            self.tray_icon(hwnd, NIM_DELETE);
            self.load_page();
        }
        if let Ok(mut state) = self.state.lock() {
            state.visible = true;
        }
        self.last_frame.set(Instant::now());
        self.timer(hwnd, ACTIVE_MS);
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
        self.refresh(hwnd);
    }

    unsafe fn tray_menu(&self, hwnd: HWND) {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            self.restore(hwnd);
            return;
        }
        AppendMenuW(
            menu,
            MF_STRING,
            SHOW as usize,
            wide(tr("打开控制面板", "Open LumaArc")).as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            STOP as usize,
            wide(tr("停止推送", "Stop display")).as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING,
            EXIT as usize,
            wide(tr("退出", "Quit LumaArc")).as_ptr(),
        );
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        match id {
            SHOW => self.restore(hwnd),
            STOP => self.send(hwnd, Action::Stop),
            EXIT => {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            _ => (),
        }
    }
}

unsafe fn pick_file(hwnd: HWND) -> Option<PathBuf> {
    let mut path = vec![0u16; 32768];
    let filter = wide(&format!(
        "{}\0*.mp4;*.webm;*.mkv;*.mov;*.avi;*.gif;*.webp;*.png;*.jpg;*.jpeg;*.bmp;*.lxv\0{}\0*.*\0",
        tr("视频、图片和动画", "Videos, photos and animations"),
        tr("所有文件", "All files")
    ));
    let dialog_title = wide(tr(
        "选择视频、图片或动画",
        "Choose a video, photo or animation",
    ));
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrTitle: dialog_title.as_ptr(),
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if GetOpenFileNameW(&mut ofn) == 0 {
        return None;
    }
    let end = path.iter().position(|n| *n == 0)?;
    Some(PathBuf::from(OsString::from_wide(&path[..end])))
}

// All geometry below is in 96-DPI logical pixels. Use GDI stock pens and
// brushes, and restore the DC before returning it to a common control.
struct Canvas(HDC, Scale);
impl Canvas {
    unsafe fn round(&self, r: RECT, radius: i32, fill: u32, border: u32) {
        let dc = self.0;
        SelectObject(dc, GetStockObject(DC_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCPenColor(dc, color(border));
        SetDCBrushColor(dc, color(fill));
        let curve = self.1.px(radius * 2);
        RoundRect(dc, r.left, r.top, r.right, r.bottom, curve, curve);
    }

    unsafe fn fill(&self, r: RECT, rgb: u32) {
        SetDCBrushColor(self.0, color(rgb));
        FillRect(self.0, &r, GetStockObject(DC_BRUSH));
    }
    unsafe fn font(&self, text: &str, size: i32, bold: bool) -> HFONT {
        let family = if text.starts_with(|ch: char| ('\u{e000}'..='\u{f8ff}').contains(&ch)) {
            w!("Segoe Fluent Icons")
        } else if !text
            .chars()
            .any(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch))
        {
            w!("Segoe UI")
        } else {
            w!("Microsoft YaHei UI")
        };
        CreateFontW(
            -self.1.px(size),
            0,
            0,
            0,
            if bold { 600 } else { 400 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            family,
        )
    }
    unsafe fn measure(&self, text: &str, size: i32, bold: bool) -> i32 {
        let f = self.font(text, size, bold);
        let prev = SelectObject(self.0, f);
        let mut size = SIZE::default();
        let value = wide(text);
        GetTextExtentPoint32W(self.0, value.as_ptr(), value.len() as i32 - 1, &mut size);
        SelectObject(self.0, prev);
        DeleteObject(f);
        size.cx
    }
    unsafe fn label(&self, r: RECT, text: &str, size: i32, bold: bool, rgb: u32, align: u32) {
        let font = self.font(text, size, bold);
        let prior = SelectObject(self.0, font);
        SetBkMode(self.0, TRANSPARENT as i32);
        SetTextColor(self.0, color(rgb));
        let mut bounds = r;
        let flags = if align & DT_WORDBREAK != 0 {
            align
        } else {
            align | DT_SINGLELINE | DT_VCENTER
        };
        DrawTextW(
            self.0,
            wide(text).as_ptr(),
            -1,
            &mut bounds,
            flags | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(self.0, prior);
        DeleteObject(font);
    }

    unsafe fn icon(&self, x: i32, y: i32, glyph: &str, size: i32, fg: u32) {
        self.label(
            self.1.rect(x - 14, y - 14, 28, 28),
            glyph,
            size,
            false,
            fg,
            DT_CENTER,
        );
    }
    unsafe fn disc(&self, r: RECT, fill: u32, stroke: u32) {
        let dc = self.0;
        SelectObject(dc, GetStockObject(DC_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCPenColor(dc, color(stroke));
        SetDCBrushColor(dc, color(fill));
        Ellipse(dc, r.left, r.top, r.right, r.bottom);
    }
    unsafe fn image(&self, r: RECT, frame: &[u8], width: i32, height: i32) {
        let dc = self.0;
        if width <= 0 || height <= 0 || frame.len() != (width * height * 4) as usize {
            return;
        }
        // Physical aperture, shared by cover art and the live preview. GDI
        // clip regions use device coordinates, even for shifted memory DCs.
        let mut origin = POINT::default();
        if GetViewportOrgEx(dc, &mut origin) == 0 {
            return;
        }
        let clip = CreateEllipticRgn(
            r.left + origin.x,
            r.top + origin.y,
            r.right + origin.x,
            r.bottom + origin.y,
        );
        if clip.is_null() {
            return;
        }
        let saved = SaveDC(dc);
        if saved == 0 {
            DeleteObject(clip);
            return;
        }
        let clipped = ExtSelectClipRgn(dc, clip, RGN_AND);
        DeleteObject(clip);
        if clipped <= NULLREGION {
            RestoreDC(dc, saved);
            return;
        }
        let side = width.min(height);
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = width;
        bi.bmiHeader.biHeight = -height;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, null_mut());
        StretchDIBits(
            dc,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            (width - side) / 2,
            (height - side) / 2,
            side,
            side,
            frame.as_ptr().cast(),
            &bi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        RestoreDC(dc, saved);
    }
    unsafe fn preview(&self, frame: Option<&[u8]>) {
        let s = self.1;
        self.disc(s.screen(0), 0xe6ebf2, 0xd8e1ed);
        self.disc(s.screen(2), PANEL, PANEL);
        if let Some(bgr) = frame.filter(|f| f.len() == PREVIEW_SIZE) {
            self.image(s.screen(RIM), bgr, SCREEN_D, SCREEN_D);
        } else {
            self.disc(s.screen(RIM), SOFT, SOFT);
            self.icon(WIDTH / 2, 311, "\u{e8b9}", 26, PRIMARY);
            self.label(
                s.rect(SHOT_X, 342, SHOT, 36),
                tr("拖入视频、GIF 或图片", "Drop a video, GIF or photo"),
                18,
                true,
                INK,
                DT_CENTER,
            );
            self.label(
                s.rect(SHOT_X, 380, SHOT, 28),
                tr("或从左侧的素材库选择", "Or choose from the library"),
                14,
                false,
                MUTED,
                DT_CENTER,
            );
        }
    }
    unsafe fn heading(&self, x: i32, y: i32, symbol: &str, name: &str) {
        self.icon(x + 10, y, symbol, 18, PRIMARY);
        self.label(
            self.1.rect(x + 30, y - 16, 150, 32),
            name,
            17,
            true,
            INK,
            DT_LEFT,
        );
    }
}

impl Panel {
    unsafe fn tile_button(&self, c: &Canvas, id: i32, r: RECT, active: bool, hot: bool) {
        let Some(asset) = self.tile(id) else { return };
        let s = c.1;
        let gap = if active { 4 } else { 1 };
        let edge = if active {
            PRIMARY
        } else if hot {
            0x8cc5ff
        } else {
            PANEL
        };
        let d = if self.assets.len() <= 4 {
            LARGE_TILE
        } else {
            SMALL_TILE
        };
        let mid = d / 2;
        c.disc(s.disc(mid, mid, d), edge, edge);
        let inside = s.disc(mid, mid, d - 2 * gap);
        if active {
            c.disc(s.disc(mid, mid, d - 4), PANEL, PANEL);
        }
        if let Some(Some(photo)) = self.photos.borrow().get((id - TILE) as usize) {
            c.image(inside, &photo.bgr, photo.w, photo.h);
        } else {
            c.disc(inside, SOFT, SOFT);
            c.icon(
                mid,
                mid,
                if asset.source.is_clock() {
                    "\u{e917}"
                } else {
                    "\u{e8b9}"
                },
                24,
                FAINT,
            );
        }
        let fg = if active || hot { PRIMARY } else { INK };
        let text = asset.display_name(true);
        let mut size = 13;
        while size > 10 && c.measure(&text, size, active) > r.right - r.left - s.px(3) {
            size -= 1;
        }
        c.label(
            RECT {
                top: s.px(d + 1),
                ..r
            },
            &text,
            size,
            active,
            fg,
            DT_CENTER,
        );
    }

    unsafe fn button(&self, di: &DRAWITEMSTRUCT) {
        let saved = SaveDC(di.hDC);
        let s = self.scale.get();
        let c = Canvas(di.hDC, s);
        let id = di.CtlID as i32;
        let cfg = self.settings.borrow();
        let ok = self.allowed(id);
        let active = match id {
            20..=25 if cfg.source.is_clock() => {
                self.monitor_rate.get() == RATES[(id - FPS) as usize]
            }
            20..=25 => cfg.fps == RATES[(id - FPS) as usize] && ok,
            30..=33 => cfg.rotation == ANGLES[(id - ROTATION) as usize] && ok,
            50..=54 => cfg.overlay == (id - OVERLAY) as u32 && ok,
            60..=63 => self.filter.get() == (id - FILTER) as usize,
            DISPLAY | SERVICE | LIGHT | OFFLINE => self.tab.get() == id,
            100..=102 => self.offline.get().mode == (id - MODE) as u8,
            106..=110 => self.offline.get().level == OFF_LEVEL[(id - 106) as usize],
            MOON => self.offline.get().mode == 0 && self.media.borrow()[0].is_none(),
            WATER => self.offline.get().temp,
            90..=94 => self.light.get().level == LEVELS[(id - 90) as usize],
            DIM_OFF => self.light.get().off,
            DIM_SHUT => self.light.get().shutdown,
            80..=88 => self.tile(id).is_some_and(|a| a.source == cfg.source),
            _ => false,
        };
        let pressed = di.itemState & ODS_SELECTED != 0 && ok;
        let hot = self.hover.get() == id && ok;
        let r = di.rcItem;
        c.fill(r, PANEL);
        if (80..=88).contains(&id) {
            self.tile_button(&c, id, r, active, hot);
        } else {
            let action = matches!(id, START | INSTALL | UPLOAD);
            let (bg, line, fg) = if !ok {
                (0xf6f8fb, 0xf6f8fb, FAINT)
            } else if action {
                let bg = if pressed {
                    0x0057bb
                } else if hot {
                    0x087aff
                } else {
                    PRIMARY
                };
                (bg, bg, PANEL)
            } else if id == REMOVE {
                (if hot { 0xffebeb } else { PANEL }, 0xf6cdce, DANGER)
            } else if pressed {
                (0xcce6ff, 0xcce6ff, PRIMARY)
            } else if active {
                (TINT, 0xa5d1ff, PRIMARY)
            } else if hot {
                (0xeef6ff, 0xd7eaff, PRIMARY)
            } else if matches!(id, FILE | BACKGROUND | LANGUAGE) {
                (TINT, TINT, PRIMARY)
            } else {
                (SOFT, SOFT, INK)
            };
            c.round(
                r,
                if matches!(id,FILTER..=OFFLINE|20..=33|FILE|TRAY|BACKGROUND|LANGUAGE) {
                    18
                } else {
                    RAD
                },
                bg,
                line,
            );
            let mut txt = [0u16; 64];
            let len = GetWindowTextW(di.hwndItem, txt.as_mut_ptr(), txt.len() as i32);
            let caption = String::from_utf16_lossy(&txt[..len as usize]);
            let toggle;
            let label = if matches!(id, DIM_OFF | DIM_SHUT | WATER) {
                toggle = format!(
                    "{caption}     {}",
                    if active {
                        tr("已开启", "On")
                    } else {
                        tr("已关闭", "Off")
                    }
                );
                &toggle
            } else if id == START && self.playing.get() {
                tr("重新推送", "Restart display")
            } else {
                &caption
            };
            if id == PREV || id == NEXT {
                c.label(
                    r,
                    if id == PREV { "\u{e76b}" } else { "\u{e76c}" },
                    14,
                    false,
                    fg,
                    DT_CENTER,
                );
            } else {
                let glyph = match id {
                    FILE => Some("\u{e710}"),
                    TRAY => Some("\u{e896}"),
                    BACKGROUND | START => Some("\u{e768}"),
                    STOP => Some("\u{e71a}"),
                    INSTALL => Some("\u{e72e}"),
                    LANGUAGE => Some("\u{e774}"),
                    _ => None,
                };
                let mut size = if action { 16 } else { 14 };
                let weight = action || active || id == LANGUAGE;
                let space = if glyph.is_some() { s.px(22) } else { 0 };
                let mut width = c.measure(label, size, weight);
                let max = r.right - r.left - s.px(if glyph.is_some() { 20 } else { 10 }) - space;
                while width > max && size > 11 {
                    size -= 1;
                    width = c.measure(label, size, weight);
                }
                let mut text_box = r;
                if let Some(symbol) = glyph {
                    let left = (r.left + r.right - space - width) / 2;
                    c.label(
                        RECT {
                            left,
                            right: left + s.px(16),
                            ..r
                        },
                        symbol,
                        if action { 16 } else { 14 },
                        false,
                        fg,
                        DT_CENTER,
                    );
                    text_box.left += space;
                }
                c.label(text_box, label, size, weight, fg, DT_CENTER);
            }
        }
        if self.using_keys.get()
            && di.itemState & ODS_FOCUS != 0
            && di.itemState & windows_sys::Win32::UI::Controls::ODS_NOFOCUSRECT == 0
        {
            let mut focus = r;
            InflateRect(&mut focus, -s.px(5), -s.px(5));
            DrawFocusRect(di.hDC, &focus);
        }
        RestoreDC(di.hDC, saved);
    }

    unsafe fn display_info(&self, c: &Canvas) {
        let s = c.1;
        let cfg = self.settings.borrow();
        let clock = cfg.source.is_clock();
        let dial = matches!(&cfg.source,Source::File(p) if crate::dials::identify(p).is_some());
        let lxv = locked(&cfg.source);
        let title = |y, symbol: &str, t: &str, v: &str| {
            c.heading(RIGHT, y, symbol, t);
            c.label(
                s.rect(RIGHT + 150, y - 14, COL - 150, 28),
                v,
                13,
                false,
                MUTED,
                DT_RIGHT,
            );
        };
        title(
            161,
            "\u{e8fd}",
            tr("实时叠加", "Live stats"),
            if clock {
                ""
            } else if lxv {
                tr("随文件", "From file")
            } else if cfg.overlay != 0 {
                tr("每 0.5 秒刷新", "Every 0.5 s")
            } else if dial {
                tr("指针每秒刷新", "Every second")
            } else {
                ""
            },
        );
        let hint = if lxv {
            tr(
                "LXV 沿用导出时的设置",
                "LXV uses the settings saved in the file.",
            )
        } else if clock {
            tr(
                "CPU 和 RAM 同步刷新，点击即保存",
                "CPU and RAM · Auto-saved",
            )
        } else {
            match cfg.overlay {
                0 if dial => tr("保留实时指针，隐藏系统读数", "Show clock hands only"),
                0 => tr("保留背景画面，隐藏所有读数", "Show the background only"),
                3 => tr(
                    "使用当前仪表模板的数据位置",
                    "Use the preset’s sensor layout",
                ),
                4 => tr(
                    "显示 CPU、GPU 频率和内存速率",
                    "CPU and GPU clocks, RAM speed",
                ),
                1 => tr(
                    "沿屏幕底部显示实时弧形读数",
                    "Live readings along the lower arc",
                ),
                _ => tr(
                    "沿屏幕顶部显示实时读数",
                    "Live readings along the upper arc",
                ),
            }
        };
        c.label(s.rect(RIGHT, 281, COL, 26), hint, 13, false, MUTED, DT_LEFT);
        let rate_label = format!("{} Hz", self.monitor_rate.get());
        title(
            339,
            "\u{e916}",
            if clock {
                tr("监控刷新率", "CPU / RAM rate")
            } else {
                tr("内容帧率", "Frame rate")
            },
            if clock {
                &rate_label
            } else if still(&cfg.source) {
                tr("静态背景", "Static image")
            } else if lxv {
                tr("随文件", "From file")
            } else {
                tr("帧 / 秒", "fps")
            },
        );
        title(
            433,
            "\u{e7ad}",
            tr("画面旋转", "Rotation"),
            if lxv {
                tr("随文件", "From file")
            } else {
                tr("顺时针", "Clockwise")
            },
        );
        c.fill(s.rect(RIGHT, 526, COL, 1), RULE);
    }
    unsafe fn service_info(&self, c: &Canvas) {
        let s = c.1;
        c.heading(RIGHT, 171, "\u{e950}", tr("系统服务", "Service"));
        let state = self.service.borrow();
        c.label(
            s.rect(RIGHT + 152, 157, COL - 152, 28),
            &localize(&state),
            14,
            true,
            if state.as_str() == "运行中" {
                WARM
            } else {
                MUTED
            },
            DT_RIGHT,
        );
        c.label(
            s.rect(RIGHT, 205, COL, 83),
            tr("保存当前画面及设置。服务独立运行，关闭控制面板后仍能推送，无需托盘图标。","Save this display and its settings. The service keeps it running after you close the panel, with no tray icon."),
            14,
            false,
            MUTED,
            DT_WORDBREAK,
        );
        c.fill(s.rect(RIGHT, 439, COL, 1), RULE);
        c.icon(RIGHT + 10, 471, "\u{e72e}", 16, PRIMARY);
        c.label(
            s.rect(RIGHT + 26, 457, COL - 26, 28),
            tr("操作服务需要管理员权限", "Administrator access required"),
            14,
            true,
            INK,
            DT_LEFT,
        );
        c.label(
            s.rect(RIGHT, 492, COL, 54),
            tr("请在 Windows 弹窗中确认。服务运行时，先停止服务再用窗口推送。","Confirm the Windows prompt. Stop the service before starting the display from this panel."),
            13,
            false,
            MUTED,
            DT_WORDBREAK,
        );
    }

    unsafe fn content(&self, dc: HDC) {
        let s = self.scale.get();
        let c = Canvas(dc, s);
        c.fill(s.rect(0, 0, WIDTH, HEIGHT), PANEL);
        c.fill(s.rect(SIDE, TOP, WIDTH - SIDE * 2, FOOT - TOP), BG);
        c.fill(s.rect(SIDE, TOP, 1, FOOT - TOP), RULE);
        c.fill(s.rect(WIDTH - SIDE, TOP, 1, FOOT - TOP), RULE);
        for y in [TOP, FOOT] {
            c.fill(s.rect(0, y, WIDTH, 1), RULE);
        }
        DrawIconEx(
            dc,
            s.px(PAD),
            s.px(16),
            self.icon.get(),
            s.px(40),
            s.px(40),
            0,
            null_mut(),
            DI_NORMAL,
        );
        c.label(s.rect(PAD + 51, 14, 110, 44), BRAND, 23, true, INK, DT_LEFT);
        c.fill(s.rect(198, 25, 1, 22), RULE);
        c.label(s.rect(214, 15, 100, 42), "LX800", 15, false, MUTED, DT_LEFT);
        let (fg, status) = if self.playing.get() {
            (WARM, tr("正在推送", "Displaying"))
        } else if self.service.borrow().as_str() == "运行中" {
            (WARM, tr("服务运行中", "Service active"))
        } else if !cfg!(test) && crate::background::Signal::ready() {
            (WARM, tr("后台推送中", "Background"))
        } else {
            (MUTED, tr("本地预览", "Local preview"))
        };
        c.round(s.rect(RIGHT - 139, 32, 8, 8), 4, fg, fg);
        c.label(
            s.rect(RIGHT - 123, 15, 115, 42),
            status,
            14,
            true,
            fg,
            DT_LEFT,
        );

        c.heading(PAD, 108, "\u{e8b9}", tr("素材库", "Library"));
        c.heading(SHOT_X, 108, "\u{e7f4}", tr("画面预览", "Preview"));
        c.label(
            s.rect(SHOT_X + 180, 91, SHOT - 180, 34),
            "480 × 480 px",
            14,
            false,
            MUTED,
            DT_RIGHT,
        );
        let matches = self.matching().count();
        if !self.has_collections() {
            c.label(
                s.rect(PAD, 139, COL, FRAME),
                tr("可拖入视频、图片或 GIF", "Drop a video, image or GIF here"),
                14,
                false,
                MUTED,
                DT_LEFT,
            );
        }
        let count = if is_en() {
            format!("{matches} {}", if matches == 1 { "item" } else { "items" })
        } else {
            format!("{matches} 项")
        };
        let counter = format!("{} / {}   ·   {}", self.page.get() + 1, self.pages(), count);
        c.label(
            s.rect(PAD + 40, BAR - 18, COL - 80, 36),
            &counter,
            14,
            false,
            MUTED,
            DT_CENTER,
        );
        if matches == 0 {
            c.label(
                s.rect(PAD, 337, COL, 72),
                tr("当前分组没有素材", "No items in this collection"),
                14,
                false,
                MUTED,
                DT_CENTER,
            );
        }

        c.preview(self.frame.borrow().as_deref());
        let cfg = self.settings.borrow();
        let item = self.assets.iter().find(|a| a.source == cfg.source);
        let name = if self.tab.get() == OFFLINE {
            match self.offline_source().map(|s| s.source) {
                Some(Source::File(path)) => path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                Some(_) => tr("月亮待机图", "Moon standby").into(),
                None if self.offline.get().mode == 1 => {
                    tr("选择开机动画", "Choose a boot animation").into()
                }
                _ => tr("脱机熄屏", "Display off").into(),
            }
        } else {
            item.map(|a| a.display_name(false))
                .unwrap_or_else(|| match &cfg.source {
                    Source::File(p) => p
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    _ => tr("本地素材", "Local media").to_string(),
                })
        };
        c.label(
            s.rect(SHOT_X, BAR - 20, SHOT, 40),
            &name,
            16,
            true,
            INK,
            DT_CENTER,
        );
        if self.tab.get() == SERVICE {
            self.service_info(&c);
        } else if self.tab.get() == OFFLINE {
            c.heading(RIGHT, 155, "\u{e7f4}", tr("脱机显示", "Offline display"));
            c.heading(RIGHT, 348, "\u{e706}", tr("待机亮度", "Standby level"));
            let note = match self.offline.get().mode {
                0 if self.light.get().shutdown => tr(
                    "关机降亮度已开启，关机时背光降至 25%。可在亮度页关闭该联动。",
                    "Shutdown dimming sets the backlight to 25%. Change it under Light.",
                ),
                0 => tr(
                    "写入后替换待机图。无实时推送时显示，需要冷头供电。",
                    "Replaces the wallpaper. The cooler needs power to display it.",
                ),
                1 => tr(
                    "写入后替换开机动画，脱机循环播放。固件可能重置亮度。",
                    "Replaces the boot loop. Firmware may reset brightness.",
                ),
                _ => tr(
                    "停止推送后关闭背光，保留已有素材。",
                    "Turns off the backlight when idle. Keeps both media files.",
                ),
            };
            c.label(
                s.rect(RIGHT, 426, COL, 73),
                note,
                14,
                false,
                MUTED,
                DT_WORDBREAK,
            );
        } else if self.tab.get() == LIGHT {
            c.heading(RIGHT, 165, "\u{e706}", tr("屏幕亮度", "LCD brightness"));
            c.label(
                s.rect(EDGE - 75, 148, 75, 34),
                &format!("{}%", self.light.get().level),
                18,
                true,
                PRIMARY,
                DT_RIGHT,
            );
            c.fill(s.rect(RIGHT, 309, COL, 1), RULE);
            c.heading(RIGHT, 333, "\u{e945}", tr("自动调节", "Automatic dimming"));
            c.label(s.rect(RIGHT,495,COL,112),tr("服务运行时，息屏或关机可将背光降到 25%。亮屏或开机后恢复上方设置。","The service dims to 25% on display off or shutdown and restores your level on wake or startup."),14,false,MUTED,DT_WORDBREAK);
        } else {
            self.display_info(&c);
        }
        c.icon(PAD + 10, (FOOT + HEIGHT) / 2, "\u{e946}", 17, PRIMARY);
        let status = localize(&self.status.borrow());
        let text = if status.is_empty() {
            tr("正在准备预览…", "Preparing preview…")
        } else {
            status.as_str()
        };
        let wrap = text.chars().count() > 73 || text.contains('\n');
        c.label(
            s.rect(
                PAD + 30,
                FOOT + 11,
                WIDTH - 2 * PAD - 30,
                HEIGHT - FOOT - 22,
            ),
            text,
            14,
            false,
            MUTED,
            if wrap { DT_WORDBREAK } else { DT_LEFT },
        );
    }
    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let out = BeginPaint(hwnd, &mut ps);
        let r = ps.rcPaint;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        if width <= 0 || height <= 0 {
            EndPaint(hwnd, &ps);
            return;
        }
        let s = self.scale.get();
        let area = s.screen(RIM);
        if r.left >= area.left
            && r.top >= area.top
            && r.right <= area.right
            && r.bottom <= area.bottom
        {
            if let Some(frame) = self.frame.borrow().as_deref() {
                // One clipped blit with no background erase. Never allocate
                // another bitmap or repaint labels just to advance a frame.
                Canvas(out, s).image(area, frame, SCREEN_D, SCREEN_D);
                EndPaint(hwnd, &ps);
                return;
            }
        }
        let dc = CreateCompatibleDC(out);
        let bmp = CreateCompatibleBitmap(out, width, height);
        if !dc.is_null() && !bmp.is_null() {
            let prev = SelectObject(dc, bmp);
            SetViewportOrgEx(dc, -r.left, -r.top, null_mut());
            self.content(dc);
            SetViewportOrgEx(dc, 0, 0, null_mut());
            BitBlt(out, r.left, r.top, width, height, dc, 0, 0, SRCCOPY);
            SelectObject(dc, prev);
        } else {
            self.content(out);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The pointer is installed only after CreateWindowEx returns and is valid
    // until WM_NCDESTROY. Commands can re-enter this procedure via a modal dialog.
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Panel;
    let Some(panel) = ptr.as_ref() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => panel.paint(hwnd),
        WM_DRAWITEM if lp != 0 => {
            let di = &*(lp as *const DRAWITEMSTRUCT);
            if di.CtlType == ODT_BUTTON {
                panel.button(di);
                return 1;
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_COMMAND if wp >> 16 == BN_CLICKED as usize => {
            panel.activate(hwnd, (wp & 0xffff) as i32, None);
        }
        WM_LBUTTONUP
            if panel.logo(POINT {
                x: lp as i16 as i32,
                y: (lp >> 16) as i16 as i32,
            }) =>
        {
            panel.switch_symbol(hwnd)
        }
        WM_DROPFILES => {
            let drop = wp as HDROP;
            let size = DragQueryFileW(drop, 0, null_mut(), 0);
            let mut data = vec![0u16; (size as usize) + 1];
            let n = DragQueryFileW(drop, 0, data.as_mut_ptr(), size + 1);
            DragFinish(drop);
            if n > 0 {
                panel.activate(
                    hwnd,
                    FILE,
                    Some(OsString::from_wide(&data[..n as usize]).into()),
                );
            }
        }
        WM_TIMER if wp == 1 => panel.refresh(hwnd),
        WM_DPICHANGED if lp != 0 => {
            let r = &*(lp as *const RECT);
            let scale = fit(Scale((wp & 0xffff) as i32), r);
            panel.scale.set(scale);
            let (w, h) = scale.size();
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left,
                r.top,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = panel.layout(hwnd, false);
        }
        WM_SETCURSOR if wp as HWND != hwnd && GetParent(wp as HWND) == hwnd => {
            panel.hover(hwnd, GetDlgCtrlID(wp as HWND));
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            return 1;
        }
        WM_SETCURSOR => {
            panel.hover(hwnd, 0);
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd, &mut pt) != 0 && panel.logo(pt) {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                return 1;
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_MOUSEWHEEL => {
            let delta = (wp >> 16) as i16;
            if delta != 0 {
                panel.activate(hwnd, if delta > 0 { PREV } else { NEXT }, None);
            }
        }
        WM_SYSCOMMAND if wp & 0xfff0 == SC_MINIMIZE as usize => {
            if !panel.hide(hwnd) {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
        }
        TRAY_MSG => match lp as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => panel.restore(hwnd),
            WM_RBUTTONUP => panel.tray_menu(hwnd),
            _ => (),
        },
        m if m != 0 && m == panel.taskbar_msg && panel.in_tray.get() => {
            if !panel.tray_icon(hwnd, NIM_ADD) {
                panel.restore(hwnd);
            }
        }
        WM_DESTROY => {
            panel.timer(hwnd, 0);
            if panel.in_tray.get() {
                panel.tray_icon(hwnd, NIM_DELETE);
            }
            PostQuitMessage(0);
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

unsafe fn fit(scale: Scale, target: &RECT) -> Scale {
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(
        MonitorFromRect(target, MONITOR_DEFAULTTONEAREST),
        &mut monitor,
    ) == 0
    {
        return scale;
    }
    fit_workarea(scale, monitor.rcWork)
}
unsafe fn fit_workarea(scale: Scale, r: RECT) -> Scale {
    let (w, h) = scale.size();
    let dx = w - scale.px(WIDTH);
    let dy = h - scale.px(HEIGHT);
    let x = (r.right - r.left - dx - 16) * 96 / WIDTH;
    let y = (r.bottom - r.top - dy - 16) * 96 / HEIGHT;
    Scale(scale.0.min(x).min(y).max(48))
}
impl Panel {
    unsafe fn load_symbol(scale: Scale, id: usize) -> HICON {
        let mut icon = LoadImageW(
            GetModuleHandleW(null()),
            std::ptr::without_provenance(id),
            IMAGE_ICON,
            scale.px(40),
            scale.px(40),
            LR_SHARED,
        );
        if icon.is_null() {
            icon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        icon
    }
    unsafe fn switch_symbol(&self, hwnd: HWND) {
        let which = self.design.get() % 3 + 1;
        let h = Self::load_symbol(self.scale.get(), which);
        self.icon.set(h);
        self.design.set(which);
        for size in [ICON_BIG, ICON_SMALL] {
            SendMessageW(hwnd, WM_SETICON, size as usize, h as isize);
        }
        InvalidateRect(hwnd, null(), 0);
        let _ = std::fs::write(crate::home().join("appearance.txt"), which.to_string());
    }
    fn logo(&self, point: POINT) -> bool {
        let r = self.scale.get().rect(PAD, 16, 40, 40);
        point.x >= r.left && point.x < r.right && point.y >= r.top && point.y < r.bottom
    }
    unsafe fn new(initial: Settings, tx: Sender<Action>, state: Arc<Mutex<State>>) -> Self {
        let mut desktop = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut desktop as *mut RECT).cast(), 0);
        let scale = fit(Scale(GetDpiForSystem() as i32), &desktop);
        let design = std::fs::read_to_string(crate::home().join("appearance.txt"))
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|v| (1..=3).contains(v))
            .unwrap_or(1);
        let icon = Self::load_symbol(scale, design);
        #[cfg(test)]
        let root = std::env::var_os("LX800_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(crate::home);
        #[cfg(not(test))]
        let root = crate::home();
        let assets = gallery(&root);
        let page = assets
            .iter()
            .position(|a| a.source == initial.source)
            .unwrap_or_default()
            / PAGE;
        let panel = Self {
            tx,
            state,
            settings: RefCell::new(initial),
            scale: Cell::new(scale),
            icon: Cell::new(icon),
            design: Cell::new(design),
            taskbar_msg: RegisterWindowMessageW(w!("TaskbarCreated")),
            in_tray: Cell::new(false),
            playing: Cell::new(false),
            generation: Cell::new(u64::MAX),
            frame: RefCell::new(None),
            last_frame: Cell::new(Instant::now()),
            timer_ms: Cell::new(0),
            status: RefCell::new(String::new()),
            service: RefCell::new(String::new()),
            tab: Cell::new(DISPLAY),
            offline: Cell::new(if cfg!(test) {
                Default::default()
            } else {
                crate::service::offline_options().unwrap_or_default()
            }),
            media: RefCell::new([None, None]),
            monitor_rate: Cell::new(
                crate::service::monitor_rate().unwrap_or(crate::clock::HZ as u32),
            ),
            light: Cell::new(if cfg!(test) {
                Default::default()
            } else {
                crate::service::Light::load().unwrap_or_default()
            }),
            filter: Cell::new(0),
            page: Cell::new(page),
            assets,
            photos: RefCell::new(Vec::new()),
            using_keys: Cell::new(false),
            hover: Cell::new(0),
        };
        panel.load_page();
        panel
    }
    unsafe fn window(&self) -> Result<HWND, String> {
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: self.icon.get(),
            lpszClassName: WINDOW_CLASS,
            lpfnWndProc: Some(window_proc),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let (width, height) = self.scale.get().size();
        let mut desktop = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut desktop as *mut RECT).cast(), 0);
        let x = desktop.left + (desktop.right - desktop.left - width).max(0) / 2;
        let y = desktop.top + (desktop.bottom - desktop.top - height).max(0) / 2;
        let hwnd = CreateWindowExW(
            0,
            class.lpszClassName,
            wide(title()).as_ptr(),
            STYLE,
            x,
            y,
            width,
            height,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *const Self as isize);
        DwmSetWindowAttribute(hwnd, 35, &color(HEADER), 4);
        DwmSetWindowAttribute(hwnd, 36, &color(INK), 4);
        if let Err(e) = self.layout(hwnd, true) {
            DestroyWindow(hwnd);
            return Err(e);
        }
        DragAcceptFiles(hwnd, 1);
        self.refresh(hwnd);
        Ok(hwnd)
    }

    unsafe fn message_loop(&self) -> Result<(), String> {
        let hwnd = self.window()?;
        if !self.timer(hwnd, ACTIVE_MS) {
            DestroyWindow(hwnd);
            return Err(tr(
                "无法启动预览刷新计时器",
                "Could not start the preview timer.",
            )
            .to_string());
        }
        if !crate::flag("--tray") || !self.hide(hwnd) {
            ShowWindow(hwnd, SW_SHOW);
        }
        let mut msg = MSG::default();
        loop {
            let n = GetMessageW(&mut msg, null_mut(), 0, 0);
            if n <= 0 {
                let error = std::io::Error::last_os_error();
                if IsWindow(hwnd) != 0 {
                    DestroyWindow(hwnd);
                }
                return if n == 0 {
                    Ok(())
                } else {
                    Err(error.to_string())
                };
            }
            if matches!(
                msg.message,
                WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN
            ) {
                let keys = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
                if self.using_keys.replace(keys) != keys {
                    let focus = GetFocus();
                    if !focus.is_null() {
                        InvalidateRect(focus, null(), 0);
                    }
                }
            }
            if msg.message == WM_KEYDOWN
                && msg.wParam == VK_RETURN as usize
                && GetParent(msg.hwnd) == hwnd
            {
                SendMessageW(msg.hwnd, BM_CLICK, 0, 0);
            } else if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

pub fn restore_existing() -> bool {
    unsafe {
        // Keep the established class across title and language changes.
        let hwnd = FindWindowW(WINDOW_CLASS, null());
        !hwnd.is_null() && PostMessageW(hwnd, TRAY_MSG, 1, WM_LBUTTONUP as isize) != 0
    }
}
pub fn run(initial: Settings, tx: Sender<Action>, state: Arc<Mutex<State>>) -> Result<(), String> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let panel = Panel::new(initial, tx, state);
        let result = panel.message_loop();
        let _ = panel.tx.send(Action::Quit);
        result
    }
}
#[cfg(test)]
#[test]
fn scaled_layout() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1008,
    };
    let fitted = unsafe { fit_workarea(Scale(144), monitor) };
    let (w, h) = unsafe { fitted.size() };
    assert!(w <= monitor.right && h <= monitor.bottom);
    for scale in [Scale(96), Scale(120), fitted, Scale(144), Scale(192)] {
        for (large, tab) in [
            (false, DISPLAY),
            (true, DISPLAY),
            (false, SERVICE),
            (true, SERVICE),
            (true, OFFLINE),
            (false, OFFLINE),
            (true, LIGHT),
            (false, LIGHT),
        ] {
            let mut regions = Vec::<(i32, RECT)>::new();
            controls(large, |id, _, x, y, w, h| {
                if (tab != DISPLAY && matches!(id,20..=41|50..=54))
                    || (tab != SERVICE && matches!(id, 70..=73))
                    || (tab != LIGHT && matches!(id, 90..=98))
                    || (tab != OFFLINE && matches!(id, 100..=112))
                {
                    return;
                }
                let r = scale.rect(x, y, w, h);
                assert!(r.left >= scale.px(PAD) && r.right <= scale.px(EDGE));
                assert!(r.top > 0 && r.bottom < scale.px(FOOT));
                for (other, a) in &regions {
                    assert!(
                        r.left >= a.right
                            || r.right <= a.left
                            || r.top >= a.bottom
                            || r.bottom <= a.top,
                        "controls {id} and {other} overlap at {} dpi",
                        scale.0
                    );
                }
                regions.push((id, r));
            });
        }
    }
}
#[cfg(test)]
#[test]
fn hidden_panel() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let (tx, rx) = std::sync::mpsc::channel();
        // No service queries, hardware actions or persistent configuration.
        let state = Arc::new(Mutex::new(State {
            status: String::new(),
            service: "未安装".into(),
            playing: false,
            preview: None,
            generation: 0,
            visible: true,
        }));
        // A public source build can run this test without private media.
        let clock_cfg = Settings {
            source: Source::Clock,
            overlay: 0,
            ..Default::default()
        };
        let mut clock = crate::Player::load(&clock_cfg, true, |_| Ok(())).unwrap();
        clock.frame(Duration::ZERO).unwrap();
        std::thread::sleep(Duration::from_millis(160));
        clock.frame(Duration::from_secs(1)).unwrap();
        let clock_frame = clock.preview().unwrap();
        assert_eq!(clock_frame.len(), PREVIEW_SIZE);
        let family = std::env::var_os("LX800_TEST_ROOT")
            .map(|d| PathBuf::from(d).join("Family.lxv"))
            .filter(|p| p.is_file());
        let (settings, frame, status) = if let Some(path) = family {
            let clip = crate::media::Clip::open(&path).unwrap();
            assert_eq!(clip.layer, 13, "Family.lxv must use live bottom readings");
            let cfg = Settings {
                source: Source::History,
                rotation: clip.angle,
                fps: clip.fps,
                overlay: 1,
            };
            let mut player = crate::Player::from_clip(Some(clip), cfg.rotation).unwrap();
            player.frame(Duration::ZERO).unwrap();
            std::thread::sleep(Duration::from_millis(520));
            player.frame(Duration::from_millis(520)).unwrap();
            (
                cfg,
                player.preview().unwrap(),
                "实时数据 · 0.5 秒 · 20 fps　点击「开始推送」在水冷屏显示",
            )
        } else {
            (
                clock_cfg,
                clock_frame,
                "系统时钟 · 30 fps　点击「开始推送」在水冷屏显示",
            )
        };
        let address = frame.as_ptr();
        crate::set_preview(&state, frame);
        crate::status(&state, false, status);
        let panel = Panel::new(settings, tx, state);
        let hwnd = panel.window().unwrap();
        assert_eq!(IsWindowVisible(hwnd), 0);
        assert_eq!(panel.frame.borrow().as_ref().unwrap().as_ptr(), address);
        assert!(panel.state.lock().unwrap().preview.is_none());

        for scale in &[96, 144, 192] {
            let s = Scale(*scale);
            panel.scale.set(s);
            let (ww, hh) = s.size();
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                ww,
                hh,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE,
            );
            if std::env::var_os("LX800_TEST_OFFLINE").is_some() {
                panel.status.replace("脱机预览 · 不影响实屏".into());
                panel.tab.set(OFFLINE);
                let mut jpg = Vec::new();
                crate::media::encode(&crate::clock::standby().unwrap(), 0, &mut jpg).unwrap();
                panel
                    .frame
                    .replace(Some(crate::media::preview(&jpg, 0).unwrap()));
            }
            if std::env::var_os("LX800_TEST_LIGHT").is_some() {
                panel.tab.set(LIGHT);
            }
            panel.layout(hwnd, false).unwrap();
            let dc = CreateCompatibleDC(null_mut());
            let (w, h) = (s.px(WIDTH), s.px(HEIGHT));
            let mut bits = null_mut();
            let mut bm = BITMAPINFO::default();
            bm.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bm.bmiHeader.biWidth = w;
            bm.bmiHeader.biHeight = -h;
            bm.bmiHeader.biPlanes = 1;
            bm.bmiHeader.biBitCount = 32;
            let hbmp = CreateDIBSection(dc, &bm, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!hbmp.is_null());
            let prev = SelectObject(dc, hbmp);
            panel.refresh(hwnd);
            panel.content(dc);
            controls(panel.assets.len() <= 4, |id, _, x, y, width, height| {
                if !panel.shown(id) {
                    return;
                }
                let b = GetDlgItem(hwnd, id);
                assert!(!b.is_null());
                let saved = SaveDC(dc);
                let r = s.rect(x, y, width, height);
                SetViewportOrgEx(dc, r.left, r.top, null_mut());
                let mut item = DRAWITEMSTRUCT {
                    CtlType: ODT_BUTTON,
                    CtlID: id as u32,
                    hwndItem: b,
                    hDC: dc,
                    rcItem: s.rect(0, 0, width, height),
                    ..Default::default()
                };
                assert_eq!(
                    SendMessageW(
                        hwnd,
                        WM_DRAWITEM,
                        id as usize,
                        (&mut item as *mut DRAWITEMSTRUCT) as isize
                    ),
                    1
                );
                RestoreDC(dc, saved);
            });
            GdiFlush();
            if let Some(out) = std::env::var_os("LX800_RENDER_DIR") {
                std::fs::write(
                    std::path::Path::new(&out).join(format!("{w}x{h}.raw")),
                    std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize),
                )
                .unwrap();
            }
            // Exercise the direct repaint path with a high-contrast frame.
            // The center and both axes must be present. No source corner
            // should be visible, even after many frame replacements.
            let aperture = s.screen(RIM);
            let d = aperture.right - aperture.left;
            assert_eq!(d, aperture.bottom - aperture.top);
            let mut probe = vec![0u8; PREVIEW_SIZE];
            for pixel in probe.as_chunks_mut::<4>().0 {
                pixel[2] = 255;
            }
            Canvas(dc, s).image(aperture, &probe, SCREEN_D, SCREEN_D);
            GdiFlush();
            let cx = aperture.left + d / 2;
            let cy = aperture.top + d / 2;
            for (u, v) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)] {
                assert_eq!(
                    GetPixel(dc, cx + u * (d / 2 - 3), cy + v * (d / 2 - 3)),
                    color(0xff0000)
                );
            }
            for (u, v) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
                assert_eq!(
                    GetPixel(dc, cx + u * (d / 2 - 4), cy + v * (d / 2 - 4)),
                    color(BG)
                );
            }
            SelectObject(dc, prev);
            DeleteObject(hbmp);
            DeleteDC(dc);
        }
        let next = || {
            rx.recv_timeout(std::time::Duration::from_secs(1))
                .expect("missing UI action")
        };
        panel.tab.set(DISPLAY);
        if panel.settings.borrow().source.is_clock() {
            assert!(panel.allowed(FPS + 1));
            SendMessageW(hwnd, WM_COMMAND, (FPS + 1) as usize, 0);
            assert_eq!(panel.monitor_rate.get(), 10);
            assert!(rx.try_recv().is_err());
        }
        SendMessageW(hwnd, WM_COMMAND, HISTORY as usize, 0);
        assert!(matches!(
            next(),
            Action::Preview(Settings {
                source: Source::History,
                ..
            })
        ));
        SendMessageW(hwnd, WM_COMMAND, FPS as usize, 0);
        assert!(matches!(next(), Action::Preview(Settings { fps: 5, .. })));
        SendMessageW(hwnd, WM_COMMAND, (ROTATION + 3) as usize, 0);
        assert!(matches!(
            next(),
            Action::Preview(Settings { rotation: 270, .. })
        ));
        SendMessageW(hwnd, WM_COMMAND, (OVERLAY + 2) as usize, 0);
        assert!(matches!(
            next(),
            Action::Preview(Settings { overlay: 2, .. })
        ));
        SendMessageW(hwnd, WM_COMMAND, OFFLINE as usize, 0);
        assert!(matches!(next(), Action::StandbyPreview(false)));
        assert!(panel.allowed(UPLOAD));
        SendMessageW(hwnd, WM_COMMAND, 101, 0);
        assert!(matches!(next(), Action::StandbyPreview(true)));
        assert!(!panel.allowed(UPLOAD));
        SendMessageW(hwnd, WM_COMMAND, 102, 0);
        assert!(matches!(next(), Action::StandbyPreview(true)));
        assert!(!panel.allowed(CHOOSE));
        SendMessageW(hwnd, WM_COMMAND, DISPLAY as usize, 0);
        assert!(matches!(next(), Action::Preview(_)));
        SendMessageW(hwnd, WM_COMMAND, LIGHT as usize, 0);
        for id in [92, 95, DIM_OFF, DIM_SHUT] {
            SendMessageW(hwnd, WM_COMMAND, id as usize, 0);
        }
        assert_eq!(
            panel.light.get(),
            crate::service::Light {
                level: 45,
                off: true,
                shutdown: true
            }
        );
        SendMessageW(hwnd, WM_COMMAND, SERVICE as usize, 0);
        assert!(panel.tab.get() == SERVICE && panel.shown(INSTALL) && !panel.shown(START));
        SendMessageW(hwnd, WM_COMMAND, INSTALL as usize, 0);
        assert!(matches!(
            next(),
            Action::Install(Settings { overlay: 2, .. })
        ));
        SendMessageW(hwnd, WM_COMMAND, DISPLAY as usize, 0);
        SendMessageW(hwnd, WM_COMMAND, START as usize, 0);
        assert!(matches!(
            next(),
            Action::Start(Settings {
                source: Source::History,
                fps: 5,
                rotation: 270,
                ..
            })
        ));
        SendMessageW(hwnd, WM_COMMAND, STOP as usize, 0);
        assert!(matches!(next(), Action::Stop));
        SendMessageW(hwnd, WM_COMMAND, (OVERLAY + 4) as usize, 0);
        assert!(matches!(
            next(),
            Action::Preview(Settings { overlay: 4, .. })
        ));
        SendMessageW(hwnd, WM_COMMAND, BACKGROUND as usize, 0);
        assert!(matches!(
            next(),
            Action::Background(Settings { overlay: 4, .. })
        ));
        assert_eq!(IsWindowVisible(hwnd), 0);
        DestroyWindow(hwnd);
        assert_eq!(IsWindow(hwnd), 0);
    }
}
