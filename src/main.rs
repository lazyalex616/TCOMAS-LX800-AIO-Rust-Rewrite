#![windows_subsystem = "windows"]
mod background;
mod boot;
mod clock;
mod device;
mod dials;
mod frequencies;
mod gui;
mod i18n;
mod offline;
mod service;
use i18n::{localize, tr};
use std::sync::atomic::{AtomicBool, Ordering};
mod media;
mod overlay;
mod pacer;
mod panel;
use media::Res;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    History,
    Clock,
    Lime,
    File(PathBuf),
}
impl Source {
    fn is_clock(&self) -> bool {
        matches!(self, Self::Clock | Self::Lime)
    }
    fn key(&self) -> String {
        match self {
            Self::History => "history".into(),
            Self::Clock => "clock".into(),
            Self::Lime => "lime".into(),
            Self::File(p) => p.to_string_lossy().into_owned(),
        }
    }
    fn parse(key: &str) -> Option<Self> {
        match key {
            "history" => Some(Self::History),
            "clock" => Some(Self::Clock),
            "lime" => Some(Self::Lime),
            file => {
                let p = PathBuf::from(file);
                (p.is_absolute() && p.is_file()).then_some(Self::File(p))
            }
        }
    }
    fn lime(&self) -> bool {
        *self == Self::Lime
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub source: Source,
    pub fps: u32,
    pub rotation: u32,
    pub overlay: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            source: Source::History,
            fps: 20,
            rotation: 90,
            overlay: 1,
        }
    }
}
fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn home() -> PathBuf {
    std::env::var_os("LUMAARC_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(exe_dir)
}
fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned()
}
pub enum Action {
    Preview(Settings),
    Start(Settings),
    Stop,
    Quit,
    Install(Settings),
    Offline(offline::Options, Option<Settings>),
    StandbyPreview(bool),
    StillPreview(Settings),
    Background(Settings),
    ServiceStart,
    ServiceStop,
    Uninstall,
}
pub struct State {
    pub status: String,
    pub service: String,
    pub playing: bool,
    pub preview: Option<Vec<u8>>,
    pub generation: u64,
    pub visible: bool,
}
type Shared = Arc<Mutex<State>>;
fn shared(visible: bool) -> Shared {
    Arc::new(Mutex::new(State {
        status: String::new(),
        service: service_status().into(),
        playing: false,
        preview: None,
        generation: 0,
        visible,
    }))
}
fn status(st: &Shared, playing: bool, msg: impl Into<String>) {
    let mut state = st.lock().unwrap();
    state.status = msg.into();
    state.playing = playing
}
fn set_preview(st: &Shared, preview: Vec<u8>) {
    let mut state = st.lock().unwrap();
    state.generation = state.generation.wrapping_add(1);
    state.preview = Some(preview)
}
fn settings_path() -> PathBuf {
    home().join("studio.json")
}
impl Settings {
    fn check(&self) -> Res<()> {
        if self.overlay > 4
            || ![5, 10, 15, 20, 25, 30].contains(&self.fps)
            || ![0, 90, 180, 270].contains(&self.rotation)
        {
            return Err(tr("帧率或旋转设置无效", "Invalid frame rate or rotation.").into());
        }
        Ok(())
    }
    fn read() -> Self {
        let result = (|| -> Option<Self> {
            let value: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(settings_path()).ok()?).ok()?;
            let source = Source::parse(value["source"].as_str()?)?;
            let cfg = Self {
                overlay: value["overlay"]
                    .as_u64()
                    .and_then(|n| n.try_into().ok())
                    .unwrap_or_else(|| media::default_overlay(&source)),
                source,
                fps: value["fps"].as_u64()?.try_into().ok()?,
                rotation: value["rotation"].as_u64()?.try_into().ok()?,
            };
            cfg.check().ok()?;
            Some(cfg)
        })();
        let mut cfg = result.unwrap_or_default();
        if cfg.source == Source::History && !home().join("Recovered.mp4").is_file() {
            cfg.source = Source::Clock;
            cfg.overlay = 0;
        }
        cfg
    }
    fn save(&self) -> Res<()> {
        let src = self.source.key();
        fs::write(
            settings_path(),
            serde_json::json!({"source":src,"fps":self.fps,"rotation":self.rotation,"overlay":self.overlay}).to_string(),
        )
        .map_err(fail)
    }
}
const SENSOR_MS: u64 = 500;
// A bounded interval counter. Report elapsed time between completed samples
// without retaining a sensor history or writing a log from the service.
#[derive(Default)]
struct SampleTiming {
    previous: Option<Instant>,
    count: u32,
    total: Duration,
    lo: Duration,
    hi: Duration,
    samples: u64,
}
impl SampleTiming {
    fn record(&mut self, now: Instant) {
        self.samples += 1;
        let Some(prev) = self.previous.replace(now) else {
            return;
        };
        let dt = now.duration_since(prev);
        self.total += dt;
        self.lo = if self.count == 0 { dt } else { self.lo.min(dt) };
        self.hi = self.hi.max(dt);
        self.count += 1;
    }
    fn report(&mut self) -> Option<String> {
        if self.count < 60 || self.total < Duration::from_secs(29) {
            return None;
        }
        let result = format!(
            "采样 {} 次 · 近 {} 个间隔均值 {:.1} ms · 范围 {:.1}–{:.1} ms",
            self.samples,
            self.count,
            self.total.as_secs_f64() * 1000. / self.count as f64,
            self.lo.as_secs_f64() * 1000.,
            self.hi.as_secs_f64() * 1000.
        );
        self.count = 0;
        self.total = Duration::ZERO;
        self.hi = Duration::ZERO;
        Some(result)
    }
}
struct Player {
    clock: Option<clock::Clock>,
    clip: Option<media::Clip>,
    overlay: Option<overlay::Overlay>,
    jpeg: Vec<u8>,
    background: Vec<u8>,
    angle: u32,
    current: u64,
    slot: u64,
    timing: SampleTiming,
    rotation_buffer: Vec<u8>,
    dial: u32,
    frames: u64,
}
impl Player {
    fn load(cfg: &Settings, one: bool, progress: impl FnMut(u32) -> Res<()>) -> Res<Self> {
        cfg.check()?;
        let clip = if cfg.source.is_clock() {
            None
        } else {
            Some(media::load(cfg, one, None, progress)?)
        };
        Self::with_style(clip, cfg.rotation, cfg.source.lime())
    }
    fn from_clip(clip: Option<media::Clip>, rotation: u32) -> Res<Self> {
        Self::with_style(clip, rotation, false)
    }
    fn with_style(clip: Option<media::Clip>, rotation: u32, lime: bool) -> Res<Self> {
        if let Some(c) = &clip {
            if c.layer == 15 {
                return Self::with_style(None, c.angle, c.dial == 1);
            }
        }
        let (angle, layer, dial) = clip
            .as_ref()
            .map_or((rotation, 0, 0), |c| (c.angle, c.layer, c.dial));
        let overlay = if layer == 0 {
            None
        } else {
            Some(overlay::Overlay::new(layer)?)
        };
        let clock = if clip.is_none() {
            Some(clock::Clock::new(lime))
        } else {
            None
        };
        Ok(Self {
            clock,
            clip,
            overlay,
            angle,
            dial,
            background: Vec::new(),
            jpeg: Vec::new(),
            current: 0,
            slot: u64::MAX,
            timing: SampleTiming::default(),
            rotation_buffer: Vec::new(),
            frames: 0,
        })
    }
    fn description(&self) -> String {
        if let Some(c) = &self.clip {
            if self.dial != 0 {
                return "旧版动态表盘".to_string();
            }
            if self.overlay.is_some() {
                return format!("实时数据 · 0.5 秒 · {} fps", c.fps);
            }
            if c.count == 1 {
                return "静态画面".into();
            }
            return format!("{} 帧 · {} fps", c.count, c.fps);
        }
        format!("系统时钟 · {} fps", clock::HZ)
    }
    fn frame(&mut self, elapsed: Duration) -> Res<()> {
        // Never derive sensor timing from the video frame number. The media
        // can repeat in 4.45 s, which is not a multiple of half a second.
        let slot = if self.clock.is_some() {
            (elapsed.as_nanos() * clock::HZ as u128 / 1_000_000_000) as u64
        } else if self.overlay.is_some() {
            elapsed.as_millis() as u64 / SENSOR_MS
        } else {
            elapsed.as_secs()
        };
        let refresh = self.slot != slot;
        self.slot = slot;
        if let Some(clock) = &mut self.clock {
            if refresh {
                let sample = clock.sample_due(slot);
                if sample {
                    self.timing.record(Instant::now());
                }
                media::encode_buffered(
                    &clock.render(sample)?,
                    self.angle,
                    &mut self.jpeg,
                    &mut self.rotation_buffer,
                )?;
                self.frames += 1
            }
            return Ok(());
        }
        let clip = self.clip.as_mut().unwrap();
        let idx = (elapsed.as_nanos() * clip.fps as u128 / 1_000_000_000) as u64;
        let mut changed = false;
        if self.frames == 0 || (idx > self.current && clip.count > 1) {
            let data = if self.overlay.is_some() || self.dial != 0 {
                &mut self.background
            } else {
                &mut self.jpeg
            };
            clip.read_at(idx, data)?;
            self.frames += 1;
            self.current = idx;
            changed = true;
        }
        if (self.overlay.is_some() || self.dial != 0) && (changed || refresh) {
            let mut rgb = media::decode(&self.background)?;
            if self.dial != 0 {
                dials::apply(self.dial, &mut rgb)?
            }
            if let Some(overlay) = &mut self.overlay {
                if refresh {
                    overlay.update()?;
                    self.timing.record(Instant::now());
                }
                overlay.apply(&mut rgb);
            }
            media::encode_buffered(&rgb, self.angle, &mut self.jpeg, &mut self.rotation_buffer)?;
        }
        Ok(())
    }
    fn masked_jpeg(&self) -> Res<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut rgb = media::rotate(&media::decode(&self.jpeg)?, 360 - self.angle);
        // Only the preview needs a mask. On the hardware the round panel
        // itself clips the square JPEG at this same diameter.
        for (i, pixel) in rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let dx = (i % 480) as f32 - 239.5;
            let dy = (i / 480) as f32 - 239.5;
            let coverage = (240.5 - dx.hypot(dy)).clamp(0., 1.);
            for c in pixel {
                *c = (*c as f32 * coverage).round() as u8;
            }
        }
        media::encode(&rgb, 0, &mut bytes)?;
        Ok(bytes)
    }
    fn preview(&self) -> Res<Vec<u8>> {
        media::preview(&self.jpeg, self.angle)
    }
}
fn active(
    cfg: Settings,
    live: bool,
    rx: &Receiver<Action>,
    pending: &mut Option<Action>,
    st: &Shared,
) -> Res<()> {
    status(
        st,
        false,
        if live {
            "正在准备画面…"
        } else {
            "正在生成预览…"
        },
    );
    let mut p = Player::load(&cfg, false, |frames| {
        if let Ok(cmd) = rx.try_recv() {
            *pending = Some(cmd);
            return Err("已切换素材".into());
        }
        if frames > 0 && frames % 40 == 0 {
            status(st, false, format!("正在转换第 {frames} 帧，可点停止取消"))
        }
        Ok(())
    })?;
    // Establish a real interval for CPU and GPU counters before the first read.
    if p.overlay.is_some() || p.clock.is_some() {
        if let Ok(cmd) = rx.recv_timeout(Duration::from_millis(140)) {
            *pending = Some(cmd);
            return Ok(());
        }
    }
    if !live {
        let action = if p.clock.is_some() {
            tr(
                "CPU 和 RAM 刷新率点选即生效",
                "CPU and RAM refresh changes apply immediately",
            )
        } else if st.lock().unwrap().service == "运行中" {
            "更新实屏请在「系统服务」中保存"
        } else if background::Signal::running() {
            "无托盘播放中，点击「停止」可退出后台"
        } else {
            "点击「开始推送」在水冷屏显示"
        };
        status(st, false, format!("{}　{action}", p.description()));
        return preview_loop(&mut p, rx, pending, st);
    }
    if let Ok(cmd) = rx.try_recv() {
        *pending = Some(cmd);
        return Ok(());
    }
    let mut last_preview = Instant::now();
    let stats = stream(
        &mut p,
        true,
        |_| match rx.try_recv() {
            Ok(cmd) => {
                *pending = Some(cmd);
                true
            }
            Err(TryRecvError::Disconnected) => {
                *pending = Some(Action::Quit);
                true
            }
            Err(TryRecvError::Empty) => false,
        },
        |p, started, reply| {
            if started {
                let mut msg = format!("已发送至 LX800 · {} · {}°", p.description(), p.angle);
                if !reply {
                    msg.push_str(" · 未收到握手应答")
                }
                if cfg.save().is_err() {
                    msg.push_str(" · 未能保存设置")
                }
                status(st, true, msg);
            }
            if (started
                || last_preview.elapsed() >= Duration::from_nanos(1_000_000_000 / clock::HZ))
                && st.lock().unwrap().visible
            {
                set_preview(st, p.preview()?);
                last_preview = Instant::now()
            }
            Ok(())
        },
    )?;
    if let Some(out) = arg("--diagnostics") {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(out)
            .map_err(fail)?;
        writeln!(f, "{stats} visible={}", st.lock().unwrap().visible).map_err(fail)?;
    }
    Ok(())
}
// The preview uses the same Player and on-wire JPEG as the screen, but owns
// no device handle. Publishing the latest frame bounds memory when UI lags.
fn preview_loop(
    p: &mut Player,
    rx: &Receiver<Action>,
    pending: &mut Option<Action>,
    st: &Shared,
) -> Res<()> {
    let start = Instant::now();
    let rate = p
        .clip
        .as_ref()
        .map_or(clock::HZ, |c| if c.count == 1 { 1 } else { c.fps as u64 });
    let mut last = None;
    loop {
        let elapsed = start.elapsed();
        let next = if st.lock().unwrap().visible {
            p.frame(elapsed)?;
            let key = (p.frames, p.slot);
            if last != Some(key) {
                set_preview(st, p.preview()?);
                last = Some(key);
            }
            let media_due = next_tick(elapsed, 0, rate).0;
            let due = if p.overlay.is_some() {
                media_due.min(Duration::from_millis((p.slot + 1) * SENSOR_MS))
            } else {
                media_due
            };
            due.saturating_sub(start.elapsed())
        } else {
            Duration::from_millis(250)
        };
        match rx.recv_timeout(next) {
            Ok(action) => {
                *pending = Some(action);
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                *pending = Some(Action::Quit);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
    Ok(())
}
// One clock, frame reader, telemetry compositor and transport for all hosts.
fn stream(
    p: &mut Player,
    live: bool,
    mut stop: impl FnMut(Duration) -> bool,
    mut observe: impl FnMut(&Player, bool, bool) -> Res<()>,
) -> Res<String> {
    let mut dev = if live {
        Some(device::Device::open()?)
    } else {
        None
    };
    let start = Instant::now();
    let mut light = if live { service::Light::load() } else { None };
    let mut check = Instant::now();
    let mut last_light = None;
    let mut sent = 0u64;
    let mut tick = 1;
    let mut bytes = 0u64;
    let mut reply = false;
    let pace = pacer::Pacer::new();
    loop {
        let elapsed = start.elapsed();
        if stop(elapsed) {
            break;
        }
        p.frame(elapsed)?;
        if let Some(d) = dev.as_mut() {
            d.send(&p.jpeg)?;
            reply = d.handshake_received();
            if check.elapsed() >= Duration::from_millis(250) {
                light = service::Light::load().or(light);
                check = Instant::now();
            }
            if let Some(level) = light.map(|v| v.target()) {
                if last_light != Some(level) {
                    match d.brightness(level) {
                        Ok(()) => service::report(&format!("LCD {level}%")),
                        Err(e) => service::report(&format!("LCD: {e}")),
                    }
                    last_light = Some(level);
                }
            }
        }
        observe(p, sent == 0, reply)?;
        if let Some(summary) = p.timing.report() {
            service::report(&summary)
        }
        sent += 1;
        bytes += p.jpeg.len() as u64;
        let now = start.elapsed();
        let (deadline, n) = next_tick(now, tick, if p.clock.is_some() { clock::HZ } else { 30 });
        tick = n;
        pace.wait(deadline.saturating_sub(now))
    }
    if let Some(d) = dev.as_mut() {
        if let Some(target) = service::exit_brightness(light) {
            if last_light != Some(target) {
                d.brightness(target)?;
            }
        }
        if service::shutting_down() {
            thread::sleep(Duration::from_millis(650));
        }
        d.finish()?
    }
    Ok(format!(
        "{} angle={} elapsed={:.3} frames={} sends={} jpeg_bytes={} live={} handshake={} sensor_samples={}",
        localize(&p.description()),
        p.angle,
        start.elapsed().as_secs_f64(),
        p.frames,
        sent,
        bytes,
        live,
        reply,p.timing.samples
    ))
}
fn service_status() -> &'static str {
    match service::status() {
        Ok(service::Status::Missing) => "未安装",
        Ok(service::Status::Stopped) => "已停止",
        Ok(service::Status::Running) => "运行中",
        Ok(service::Status::Pending) => "处理中",
        Err(_) => "状态未知",
    }
}
fn service_play(file: Option<&Path>, stop: &AtomicBool) -> Res<()> {
    while !stop.load(Ordering::Acquire) {
        let mut p = Player::from_clip(file.map(media::Clip::open).transpose()?, 90)?;
        let result = stream(
            &mut p,
            true,
            |_| stop.load(Ordering::Acquire),
            |_, first, reply| {
                if first {
                    service::report(if reply {
                        "已连接，正在播放"
                    } else {
                        "已写入，未收到握手应答"
                    })
                }
                Ok(())
            },
        );
        match result {
            Ok(_) => break,
            Err(e) => {
                service::report(&format!("等待水冷屏。{e}"));
                for _ in 0..30 {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100))
                }
            }
        }
    }
    Ok(())
}
fn manage(
    action: Action,
    rx: &Receiver<Action>,
    pending: &mut Option<Action>,
    st: &Shared,
) -> Res<()> {
    use service::Action as Cmd;
    match action {
        Action::Install(cfg) => {
            let mut temp = None;
            if cfg.source != Source::Clock || cfg.rotation != 90 {
                let path = std::env::temp_dir().join(format!(
                    "LX800-export-{}-{}.lxv",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                ));
                status(st, false, "准备本地服务素材…");
                if cfg.source.is_clock() {
                    media::store_clock(&path, cfg.rotation, cfg.source.lime())?;
                } else {
                    let clip = media::load(&cfg, false, Some(&path), |_| {
                        if let Ok(a) = rx.try_recv() {
                            *pending = Some(a);
                            return Err("已取消".into());
                        }
                        Ok(())
                    })?;
                    drop(clip);
                }
                temp = Some(path);
            }
            status(st, false, "请确认 Windows 服务安装或更新。");
            let result = service::elevate(Cmd::Install(temp.clone()));
            if let Some(path) = temp {
                let _ = fs::remove_file(path);
            }
            result?;
            let _ = cfg.save();
            Ok(())
        }
        Action::ServiceStart => service::elevate(Cmd::Start),
        Action::ServiceStop => service::elevate(Cmd::Stop),
        Action::Uninstall => service::elevate(Cmd::Uninstall),
        _ => Err(tr("未知操作", "Unknown command.").into()),
    }
}
fn next_tick(elapsed: Duration, requested: u64, hz: u64) -> (Duration, u64) {
    let tick = requested.max((elapsed.as_nanos() * hz as u128 / 1_000_000_000) as u64 + 1);
    (
        Duration::from_nanos((tick * 1_000_000_000).div_ceil(hz)),
        tick + 1,
    )
}
fn launch_background(cfg: &Settings, st: &Shared) -> Res<()> {
    use std::os::windows::process::CommandExt;
    if service_status() == "运行中" {
        return Err(tr(
            "系统服务正在推送，请先在服务页停止它。",
            "Stop playback in the Service tab first.",
        )
        .into());
    }
    cfg.check()?;
    stop_background();
    cfg.save()?;
    let mut child = std::process::Command::new(std::env::current_exe().map_err(fail)?)
        .arg("--background")
        .creation_flags(0x08000000)
        .spawn()
        .map_err(fail)?;
    status(st, false, "正在准备无托盘播放…");
    for _ in 0..100 {
        if child.try_wait().map_err(fail)?.is_some() {
            return Err(tr(
                "启动失败，请确认素材可用，且 LX800 未被其他程序占用。",
                "Check your media and close other LX800 players.",
            )
            .into());
        }
        if background::Signal::ready() {
            status(
                st,
                false,
                "后台正在推送，可关闭本窗口。再次打开后点「停止」即可结束。",
            );
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    status(
        st,
        false,
        "后台正在转换长素材，准备好后自动推送。点击「停止」可取消。",
    );
    Ok(())
}
fn worker(rx: Receiver<Action>, st: Shared) {
    let mut pending = None;
    while let Some(action) = pending.take().or_else(|| rx.recv().ok()) {
        let live = matches!(action, Action::Start(_));
        match action {
            Action::Preview(s) | Action::Start(s) => {
                if live {
                    stop_background();
                }
                if let Err(e) = active(s, live, &rx, &mut pending, &st) {
                    status(&st, false, e)
                }
            }
            Action::Stop => {
                stop_background();
                status(
                    &st,
                    false,
                    if service_status() == "运行中" {
                        "请在「系统服务」中停止服务。"
                    } else {
                        "已停止推送，水冷屏由设备自行待机。"
                    },
                )
            }
            Action::StillPreview(s) => {
                let result = media::load(&s, true, None, |_| Ok(())).and_then(|mut c| {
                    let mut data = Vec::new();
                    c.next(&mut data)?;
                    let angle = if c.layer == 0 && c.dial == 0 {
                        c.angle
                    } else {
                        0
                    };
                    media::preview(&data, angle)
                });
                match result {
                    Ok(frame) => {
                        set_preview(&st, frame);
                        status(
                            &st,
                            false,
                            tr("待机图预览 · 使用首帧", "Wallpaper preview · First frame"),
                        )
                    }
                    Err(e) => status(&st, false, e),
                }
            }
            Action::StandbyPreview(black) => {
                let image = if black {
                    Ok(vec![0; 480 * 480 * 3])
                } else {
                    clock::standby()
                };
                match image.and_then(|rgb| {
                    let mut jpg = Vec::new();
                    media::encode(&rgb, 0, &mut jpg)?;
                    media::preview(&jpg, 0)
                }) {
                    Ok(buf) => {
                        set_preview(&st, buf);
                        status(
                            &st,
                            false,
                            tr(
                                "脱机预览 · 不影响实屏",
                                "Offline preview · Display unchanged",
                            ),
                        );
                    }
                    Err(e) => status(&st, false, e),
                }
            }
            Action::Offline(opt, source) => {
                st.lock().unwrap().service = "处理中".into();
                status(
                    &st,
                    false,
                    tr("准备脱机设置…", "Preparing offline settings…"),
                );
                let res = offline::apply(opt, source, &st);
                st.lock().unwrap().service = service_status().into();
                status(&st, false, res.unwrap_or_else(|e| e));
            }
            Action::Quit => break,
            Action::Background(cfg) => {
                if let Err(e) = launch_background(&cfg, &st) {
                    status(&st, false, e)
                }
            }
            other => {
                if matches!(&other, Action::Install(_) | Action::ServiceStart) {
                    stop_background();
                }
                st.lock().unwrap().service = "处理中".into();
                let res = manage(other, &rx, &mut pending, &st);
                let state = service_status();
                st.lock().unwrap().service = state.into();
                let msg = match res {
                    Err(e) => e,
                    Ok(()) => service::diagnostics()
                        .ok()
                        .and_then(|mut d| d.pop())
                        .unwrap_or_else(|| format!("服务状态 · {state}")),
                };
                status(&st, false, msg)
            }
        }
    }
}
fn flag(key: &str) -> bool {
    std::env::args().any(|s| s == key)
}
fn arg(key: &str) -> Option<String> {
    std::env::args().skip_while(|s| s != key).nth(1)
}
fn options() -> Res<Settings> {
    let mut s = Settings::default();
    if let Some(file) = arg("--input") {
        s.source = Source::File(PathBuf::from(file))
    } else if !flag("--history") && !home().join("Recovered.mp4").is_file() {
        s.source = Source::Clock;
    }
    if flag("--lime") {
        s.source = Source::Lime
    } else if flag("--clock") {
        s.source = Source::Clock
    }
    if let Some(r) = arg("--rotation") {
        s.rotation = r.parse().map_err(fail)?
    }
    if let Some(f) = arg("--fps") {
        s.fps = f.parse().map_err(fail)?
    }
    s.overlay = if let Some(value) = arg("--overlay") {
        value.parse().map_err(fail)?
    } else {
        media::default_overlay(&s.source)
    };
    s.check()?;
    Ok(s)
}
fn stop_background() {
    if background::Signal::stop() {
        for _ in 0..50 {
            if !background::Signal::running() {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
}
fn command() -> Res<String> {
    if flag("--inspect-offline") {
        return offline::inspect();
    }
    if flag("--stop-background") {
        stop_background();
        return Ok("stopped".into());
    }
    if flag("--status") {
        let lines = service::diagnostics().unwrap_or_else(|e| vec![e]);
        let details = lines
            .iter()
            .map(|s| localize(s))
            .collect::<Vec<_>>()
            .join(" · ");
        if i18n::is_en() {
            return Ok(format!(
                "Service {} · Background playback {} · {}",
                localize(service_status()),
                background::Signal::running(),
                details
            ));
        }
        return Ok(format!(
            "服务 {}，无托盘播放 {}，{}",
            service_status(),
            background::Signal::running(),
            details
        ));
    }
    if flag("--probe") {
        return device::probe();
    }
    let cfg = if flag("--background")
        && !flag("--input")
        && !flag("--lime")
        && !flag("--clock")
        && !flag("--history")
    {
        Settings::read()
    } else {
        options()?
    };
    if flag("--background") {
        let stop = background::Signal::create()?;
        let mut p = Player::load(&cfg, false, |_| {
            if stop.requested() {
                Err("已取消".into())
            } else {
                Ok(())
            }
        })?;
        let mut ready = None;
        return stream(
            &mut p,
            true,
            |_| stop.requested(),
            |_, first, _| {
                if first {
                    ready = Some(background::Signal::mark_ready()?);
                }
                Ok(())
            },
        );
    }
    if let Some(out) = arg("--prepare-standby") {
        media::store_standby(Path::new(&out))?;
        return Ok("480×480 STANDBY".into());
    }
    if let Some(out) = arg("--prepare") {
        let path = Path::new(&out);
        let clip = if cfg.source.is_clock() {
            media::store_clock(path, cfg.rotation, cfg.source.lime())?;
            media::Clip::open(path)?
        } else {
            media::load(&cfg, false, Some(path), |_| Ok(()))?
        };
        return Ok(format!(
            "frames={} fps={} rotation={}",
            clip.count, clip.fps, clip.angle
        ));
    }
    let mut p = Player::load(&cfg, false, |_| Ok(()))?;
    p.frame(Duration::ZERO)?;

    if let Some(out) = arg("--preview") {
        if p.overlay.is_some() || p.clock.is_some() {
            thread::sleep(Duration::from_millis(210));
            p.slot = u64::MAX;
            p.frame(Duration::ZERO)?;
        }
        let bytes = p.masked_jpeg()?;
        std::fs::write(out, bytes).map_err(fail)?;
    }
    let seconds = arg("--seconds")
        .unwrap_or_else(|| "0".into())
        .parse::<u64>()
        .map_err(fail)?
        .min(3600);
    let live = flag("--live");
    if live && seconds == 0 {
        return Err(tr(
            "--live 需要指定 --seconds 1..3600",
            "--live requires --seconds 1..3600",
        )
        .into());
    }
    if seconds == 0 {
        return Ok(format!(
            "{} angle={} first_frame_bytes={}",
            localize(&p.description()),
            p.angle,
            p.jpeg.len()
        ));
    }
    stream(
        &mut p,
        live,
        |elapsed| elapsed.as_secs() >= seconds,
        |_, _, _| Ok(()),
    )
}
fn panel() -> Res<()> {
    if gui::restore_existing() {
        return Ok(());
    }
    let mut cfg = Settings::read();
    if flag("--lime") || flag("--clock") || flag("--input") || flag("--history") {
        cfg = options()?
    }
    let st = shared(!flag("--tray"));
    let (tx, rx) = mpsc::channel();
    let s = st.clone();
    let background = thread::spawn(move || worker(rx, s));
    let first = if flag("--play") {
        Action::Start(cfg.clone())
    } else {
        Action::Preview(cfg.clone())
    };
    tx.send(first).map_err(fail)?;
    let result = gui::run(cfg, tx, st);
    background
        .join()
        .map_err(|_| tr("工作线程已退出", "The playback worker exited."))?;
    result
}
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    i18n::init(arg("--lang").as_deref());
    if let Some(result) = service::dispatch(&args, service_play) {
        if let Err(e) = &result {
            eprintln!("{e}");
        }
        std::process::exit(if result.is_ok() { 0 } else { 1 })
    }
    let cli = flag("--panel-command")
        || flag("--probe")
        || flag("--inspect-offline")
        || flag("--background")
        || flag("--stop-background")
        || flag("--status")
        || flag("--prepare")
        || flag("--prepare-standby")
        || flag("--preview")
        || flag("--seconds")
        || flag("--live");
    let result = if flag("--panel-command") {
        arg("--panel-command")
            .ok_or_else(|| "Missing panel request".to_string())
            .and_then(|p| panel::run(Path::new(&p)))
    } else if cli {
        command()
    } else {
        panel().map(|_| String::new())
    };
    if let Some(path) = arg("--report") {
        let msg = match &result {
            Ok(s) if flag("--panel-command") => s.clone(),
            Ok(s) => localize(s),
            Err(e) => format!("ERROR {}", localize(e)),
        };
        if fs::write(path, msg).is_err() {
            std::process::exit(2)
        }
    }
    if let Err(e) = result {
        if !cli {
            let msg: Vec<u16> = localize(&e).encode_utf16().chain([0]).collect();
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    std::ptr::null_mut(),
                    msg.as_ptr(),
                    windows_sys::core::w!("LumaArc"),
                    16,
                );
            }
        }
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_clock_descriptor_roundtrip() {
        for lime in [false, true] {
            let path =
                std::env::temp_dir().join(format!("lx800-test-{}-{lime}.lxv", std::process::id()));
            media::store_clock(&path, 270, lime).unwrap();
            let clip = media::Clip::open(&path).unwrap();
            assert_eq!((clip.angle, clip.layer, clip.dial), (270, 15, lime as u32));
            let mut p = Player::from_clip(Some(clip), 90).unwrap();
            p.frame(Duration::ZERO).unwrap();
            p.frame(Duration::from_millis(17)).unwrap();
            assert_eq!(p.frames, 1);
            p.frame(Duration::from_millis(34)).unwrap();
            assert_eq!((p.angle, p.frames), (270, 2));
            assert_eq!(p.preview().unwrap().len(), 480 * 480 * 4);
            fs::remove_file(path).unwrap();
        }
    }
    #[test]
    fn service_and_preview_half_second_cadence() {
        // Use a synthetic clip on clean builds, and the actual exported LXV
        // when available. Neither path opens the device.
        let folder = std::env::var_os("LX800_TEST_ROOT").map(PathBuf::from);
        if let Some(path) = folder.map(|d| d.join("Family.lxv")).filter(|p| p.is_file()) {
            let clip = media::Clip::open(&path).unwrap();
            assert_eq!(
                (clip.angle, clip.count, clip.fps, clip.layer),
                (90, 89, 20, 13)
            );
            let mut p = Player::from_clip(Some(clip), 90).unwrap();
            for (ms, reads) in [
                (0, 1),
                (450, 1),
                (499, 1),
                (500, 2),
                (501, 2),
                (999, 2),
                (1000, 3),
                (1234, 3),
                (1500, 4),
            ] {
                p.frame(Duration::from_millis(ms)).unwrap();
                assert_eq!(p.timing.samples, reads, "at {ms}ms");
                assert!(device::is_screen_jpeg(&p.jpeg));
            }
            let mut ref_clip = media::Clip::open(&path).unwrap();
            let mut first = Vec::new();
            ref_clip.next(&mut first).unwrap();
            p.frame(Duration::from_millis(4450)).unwrap();
            assert_eq!(p.background, first);
            p.frame(Duration::from_millis(4500)).unwrap();
            assert_eq!(p.current, 90);
            eprintln!("Family.lxv: real frames, half-second intervals, loop and skip passed");
        }
        let mut timing = SampleTiming::default();
        let start = Instant::now();
        for n in 0..60 {
            timing.record(start + Duration::from_millis(n * 500));
            assert!(timing.report().is_none());
        }
        timing.record(start + Duration::from_secs(30));
        assert!(timing.report().unwrap().contains("500.0 ms"));
        assert_eq!(timing.count, 0);
    }
    #[test]
    fn clock_deadlines_reach_distinct_slots() {
        let mut elapsed = Duration::ZERO;
        for slot in 1..=u128::from(clock::HZ) {
            elapsed = next_tick(elapsed, 0, clock::HZ).0;
            assert_eq!(elapsed.as_nanos() * clock::HZ as u128 / 1_000_000_000, slot);
        }
        assert_eq!(elapsed, Duration::from_secs(1));
    }
    #[test]
    fn timing() {
        let (d, n) = next_tick(Duration::from_millis(212), 2, 30);
        assert_eq!(d, Duration::from_nanos(233333334));
        assert_eq!(n, 8);
    }
    #[test]
    fn known_animation() {
        let mut n = 0;
        let mut prev = u64::MAX;
        for i in 0..134u64 {
            let index = (i * 1_000_000_000 / 30) * 20 / 1_000_000_000;
            if prev != index {
                n += 1;
                prev = index
            }
        }
        assert_eq!(n, 89)
    }
}
