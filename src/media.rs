//! LXV: an independently seekable stream of screen-size baseline JPEGs.
//! Frames live on disk. Only one compressed frame is retained between refreshes.
use crate::i18n::tr;
use crate::{home, Settings, Source};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
pub type Res<T> = Result<T, String>;
const BYTES: usize = 480 * 480 * 3;
const MAGIC: &[u8; 8] = b"LXV1\xE0\x01\xE0\x01";
const LIMIT: u64 = 512 * 1024 * 1024;
const MAX_COUNT: u32 = 108000;
const MAX_JPEG: usize = 260100;

// Give users the operation in their selected language and retain the system
// error with its original code for troubleshooting.
fn media_error(e: std::io::Error) -> String {
    use std::io::ErrorKind::*;
    let action = match e.kind() {
        NotFound => tr(
            "找不到素材文件或目录。",
            "The media file or folder was not found.",
        ),
        PermissionDenied => tr(
            "没有权限访问素材文件。",
            "Access to the media file was denied.",
        ),
        AlreadyExists => tr("目标文件已存在。", "The output file already exists."),
        UnexpectedEof => tr("素材数据不完整。", "The media file is incomplete."),
        _ => tr("素材读写失败。", "Could not read or write the media file."),
    };
    format!("{action} {e}")
}
pub fn rotate(src: &[u8], angle: u32) -> Vec<u8> {
    let mut out = Vec::new();
    rotate_into(src, angle, &mut out);
    out
}
fn rotate_into(src: &[u8], angle: u32, out: &mut Vec<u8>) {
    debug_assert_eq!(src.len(), BYTES);
    out.resize(BYTES, 0);
    for (p, px) in src.as_chunks::<3>().0.iter().enumerate() {
        let (x, y) = (p % 480, p / 480);
        let dest = 3 * match angle {
            90 => x * 480 + 479 - y,
            180 => 480 * 480 - 1 - p,
            270 => (479 - x) * 480 + y,
            _ => p,
        };
        out[dest..dest + 3].copy_from_slice(px)
    }
}
pub fn encode(rgb: &[u8], angle: u32, to: &mut Vec<u8>) -> Res<()> {
    encode_buffered(rgb, angle, to, &mut Vec::new())
}
pub fn encode_buffered(rgb: &[u8], angle: u32, to: &mut Vec<u8>, scratch: &mut Vec<u8>) -> Res<()> {
    if rgb.len() != BYTES {
        return Err(tr("像素数量有误", "Unexpected number of pixels.").into());
    }
    let data = if angle == 0 {
        rgb
    } else {
        rotate_into(rgb, angle, scratch);
        scratch.as_slice()
    };
    for quality in [84, 72, 56] {
        to.clear();
        let mut e = Encoder::new(&mut *to, quality);
        e.set_sampling_factor(SamplingFactor::F_2_2);
        e.encode(data, 480, 480, ColorType::Rgb).map_err(|e| {
            format!(
                "{} {e}",
                tr("JPEG 编码失败。", "Could not encode the JPEG frame.")
            )
        })?;
        if to.len() <= MAX_JPEG {
            return Ok(());
        }
    }
    Err(tr(
        "画面过于复杂，请换一张图片",
        "This frame is too complex for the display. Try a simpler image.",
    )
    .into())
}
pub fn decode(data: &[u8]) -> Res<Vec<u8>> {
    let mut d = jpeg_decoder::Decoder::new(data);
    d.set_max_decoding_buffer_size(BYTES);
    d.read_info().map_err(|e| {
        format!(
            "{} {e}",
            tr("无法读取 JPEG 文件头。", "Could not read the JPEG header.")
        )
    })?;
    let i = d.info().ok_or(tr("画面数据缺失", "Missing frame data."))?;
    if (i.width, i.height) != (480, 480) || i.pixel_format != jpeg_decoder::PixelFormat::RGB24 {
        return Err(tr("画面格式有误", "Invalid frame format.").into());
    }
    let rgb = d.decode().map_err(|e| {
        format!(
            "{} {e}",
            tr("JPEG 解码失败。", "Could not decode the JPEG frame.")
        )
    })?;
    if rgb.len() != BYTES {
        return Err(tr("画面大小有误", "Invalid frame dimensions.").into());
    }
    Ok(rgb)
}
pub fn preview(jpeg: &[u8], angle: u32) -> Res<Vec<u8>> {
    let mut rgb = decode(jpeg)?;
    if angle != 0 {
        rgb = rotate(&rgb, 360 - angle)
    }
    let mut out = Vec::with_capacity(480 * 480 * 4);
    for chunk in rgb.as_chunks::<3>().0 {
        out.extend_from_slice(&[chunk[2], chunk[1], chunk[0], 0])
    }
    Ok(out)
}
pub fn overlay_index(source: &Source) -> Option<u32> {
    let Source::File(p) = source else { return None };
    p.file_stem()?
        .to_str()?
        .to_lowercase()
        .strip_prefix("preset_systeminfo")?
        .parse::<u32>()
        .ok()
        .filter(|i| (1..=12).contains(i))
}
pub fn is_still(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "jpg" | "jpeg" | "bmp" | "png" | "webp"
    )
}
pub fn default_overlay(source: &Source) -> u32 {
    match source {
        Source::Clock | Source::Lime => 0,
        Source::File(p) if crate::dials::identify(p).is_some() => 0,
        _ if overlay_index(source).is_some() => 3,
        _ => 1,
    }
}
pub fn input_path(source: &Source) -> Res<PathBuf> {
    match source {
        Source::Clock | Source::Lime => {
            Err(tr("时钟没有文件路径", "The clock has no source file.").into())
        }
        Source::File(p) => Ok(p.clone()),
        Source::History => {
            let p = home().join("Recovered.mp4");
            if p.is_file() {
                return Ok(p);
            }
            Err(tr(
                "未找到 Recovered.mp4，请选择本地文件",
                "Recovered.mp4 was not found. Select a local file.",
            )
            .into())
        }
    }
}
fn ffmpeg() -> Res<PathBuf> {
    let pf = std::env::var_os("ProgramFiles").ok_or(tr(
        "缺少 ProgramFiles",
        "The ProgramFiles environment variable is missing.",
    ))?;
    let builtin = PathBuf::from(pf).join("FFmpeg-BtbN/bin/ffmpeg.exe");
    if builtin.is_file() {
        return Ok(builtin);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths).filter(|p| p.is_absolute()) {
            let test = dir.join("ffmpeg.exe");
            if test.is_file() {
                return Ok(test);
            }
        }
    }
    Err(tr(
        "导入需要 FFmpeg，请使用已转换的 LXV 或时钟",
        "Import requires FFmpeg. Select an existing LXV file or the clock.",
    )
    .into())
}
struct Job(Child);
impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct PartialFile(PathBuf);
impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
static ID: AtomicU64 = AtomicU64::new(0);
fn temp(dir: &Path) -> PathBuf {
    dir.join(format!(
        "lx800-{}-{}-{}.tmp",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ))
}
pub struct Clip {
    file: File,
    _owner: Option<PartialFile>,
    pub fps: u32,
    pub angle: u32,
    pub layer: u32,
    pub dial: u32,
    pub count: u32,
    pos: u32,
}
fn read32(f: &mut File) -> Res<u32> {
    let mut b = [0; 4];
    f.read_exact(&mut b).map_err(media_error)?;
    Ok(u32::from_le_bytes(b))
}
fn header(f: &mut File, fps: u32, angle: u32, n: u32) -> Res<()> {
    f.rewind().map_err(media_error)?;
    f.write_all(MAGIC).map_err(media_error)?;
    for x in [fps, angle, n] {
        f.write_all(&x.to_le_bytes()).map_err(media_error)?
    }
    Ok(())
}
fn put(f: &mut File, data: &[u8]) -> Res<()> {
    f.write_all(&(data.len() as u32).to_le_bytes())
        .map_err(media_error)?;
    f.write_all(&crc32fast::hash(data).to_le_bytes())
        .map_err(media_error)?;
    f.write_all(data).map_err(media_error)
}

fn check_output(path: &Path) -> Res<()> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lxv"))
        || path.try_exists().map_err(media_error)?
    {
        return Err(tr(
            "输出必须为新的 .lxv 文件",
            "Choose a new file with the .lxv extension.",
        )
        .into());
    }
    Ok(())
}

// Only claim the final name after every record has passed validation. A
// competing writer cannot be overwritten, even after check_output succeeded.
fn write_export(path: &Path, write: impl FnOnce(&mut File) -> Res<()>) -> Res<()> {
    let tmp = temp(path.parent().unwrap_or(Path::new(".")));
    let cleanup;
    let mut f = File::create_new(&tmp).map_err(media_error)?;
    cleanup = PartialFile(tmp);
    write(&mut f)?;
    f.flush().map_err(media_error)?;
    drop(f);
    fs::hard_link(&cleanup.0, path).map_err(media_error)
}

pub fn store_standby(path: &Path) -> Res<()> {
    check_output(path)?;
    let mut frame = Vec::new();
    encode(&crate::clock::standby()?, 0, &mut frame)?;
    write_export(path, |f| {
        header(f, 1, 0, 1)?;
        put(f, &frame)
    })
}
pub fn store_clock(path: &Path, angle: u32, lime: bool) -> Res<()> {
    check_output(path)?;
    // A clock descriptor is a single-frame clip with the clock layer. The
    // service ignores the thumbnail and renders live time. The dial byte selects the style.
    let mut jpg = Vec::new();
    encode(&crate::clock::Clock::new(lime).render(true)?, 0, &mut jpg)?;
    write_export(path, |f| {
        header(f, 1, angle | (15 << 16) | ((lime as u32) << 24), 1)?;
        put(f, &jpg)
    })
}
impl Clip {
    pub fn open(path: &Path) -> Res<Self> {
        let mut f = File::open(path).map_err(media_error)?;
        let len = f.metadata().map_err(media_error)?.len();
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic).map_err(media_error)?;
        let (fps, flags, n) = (read32(&mut f)?, read32(&mut f)?, read32(&mut f)?);
        let (angle, layer, dial) = (flags & 65535, (flags >> 16) & 255, flags >> 24);
        if layer > 16 || dial > 12 || (layer == 15 && (n != 1 || dial > 1)) {
            return Err(tr("LXV 图层配置无效", "Invalid LXV layer settings.").into());
        }
        if magic != *MAGIC
            || !(1..=30).contains(&fps)
            || !matches!(angle, 0 | 90 | 180 | 270)
            || !(1..=MAX_COUNT).contains(&n)
            || len > LIMIT
            || len < 20 + 8 * n as u64
        {
            return Err(tr("LXV 文件头不正确", "Invalid LXV file header.").into());
        }
        Ok(Self {
            file: f,
            _owner: None,
            fps,
            angle,
            layer,
            dial,
            count: n,
            pos: 0,
        })
    }
    // Normally sequential. If the host was suspended or a frame was late,
    // skip compressed payloads and keep the loop in phase without a frame queue.
    pub fn read_at(&mut self, index: u64, data: &mut Vec<u8>) -> Res<()> {
        let wanted = (index % u64::from(self.count)) as u32;
        if wanted < self.pos {
            self.file.seek(SeekFrom::Start(20)).map_err(media_error)?;
            self.pos = 0;
        }
        while self.pos < wanted {
            let len = read32(&mut self.file)? as usize;
            if !(4..=MAX_JPEG).contains(&len) {
                return Err(tr("LXV 帧超出上限", "Invalid LXV frame size.").into());
            }
            self.file
                .seek_relative((len + 4) as i64)
                .map_err(media_error)?;
            self.pos += 1;
        }
        self.next(data)
    }
    pub fn next(&mut self, data: &mut Vec<u8>) -> Res<()> {
        if self.pos == self.count {
            self.file.seek(SeekFrom::Start(20)).map_err(media_error)?;
            self.pos = 0
        }
        let len = read32(&mut self.file)? as usize;
        let check = read32(&mut self.file)?;
        if !(4..=MAX_JPEG).contains(&len) {
            return Err(tr("LXV 帧超出上限", "Invalid LXV frame size.").into());
        }
        data.resize(len, 0);
        self.file.read_exact(data).map_err(media_error)?;
        if crc32fast::hash(data) != check || !crate::device::is_screen_jpeg(data) {
            return Err(tr(
                "LXV 画面损坏，请重新导入",
                "Corrupt LXV frame. Import the media again.",
            )
            .into());
        }
        self.pos += 1;
        Ok(())
    }
}
pub fn load(
    s: &Settings,
    one: bool,
    export: Option<&Path>,
    mut progress: impl FnMut(u32) -> Res<()>,
) -> Res<Clip> {
    if let Some(path) = export {
        check_output(path)?;
    }
    let p = input_path(&s.source);
    if export.is_none()
        && s.source == Source::History
        && s.fps == 20
        && s.rotation == 90
        && s.overlay <= 1
    {
        let cached = home().join(if s.overlay == 1 {
            "Family.lxv"
        } else {
            "Recovered.lxv"
        });
        if cached.is_file() {
            if let Ok(c) = Clip::open(&cached) {
                if c.fps == 20
                    && c.angle == 90
                    && c.count == 89
                    && c.layer == if s.overlay == 1 { 13 } else { 0 }
                {
                    return Ok(c);
                }
            }
        }
    }
    if let Ok(p) = &p {
        if p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lxv"))
        {
            if let Some(target) = export {
                let mut src = Clip::open(p)?;
                write_export(target, |out| {
                    let flags = src.angle | (src.layer << 16) | (src.dial << 24);
                    header(out, src.fps, flags, src.count)?;
                    let mut frame = Vec::new();
                    let mut size = 20u64;
                    for index in 0..src.count {
                        progress(index)?;
                        // Clip::next verifies the length, CRC and JPEG framing.
                        // Write that same validated payload without recompression.
                        src.next(&mut frame)?;
                        size += 8 + frame.len() as u64;
                        if size > LIMIT {
                            return Err(
                                tr("LXV 超过 512 MiB", "The LXV file exceeds 512 MiB.").into()
                            );
                        }
                        put(out, &frame)?;
                    }
                    if size != src.file.metadata().map_err(media_error)?.len() {
                        return Err(tr(
                            "LXV 文件长度与帧数据不符",
                            "The LXV file length does not match its frames.",
                        )
                        .into());
                    }
                    Ok(())
                })?;
                return Clip::open(target);
            }
            return Clip::open(p);
        }
    }
    let p = p?.canonicalize().map_err(|e| {
        format!(
            "{} {e}",
            tr("读取本地素材失败。", "Could not read the local media file.")
        )
    })?;
    if !p.is_file() {
        return Err(tr("请选择本地素材文件", "Select a local media file.").into());
    }
    let layer = match s.overlay {
        1 => 13,
        2 => 14,
        3 => overlay_index(&s.source).unwrap_or(13),
        4 => 16,
        _ => 0,
    };
    let dial = crate::dials::identify(&p).unwrap_or(0);
    let angle = if layer != 0 || dial != 0 {
        0
    } else {
        s.rotation
    };
    let flags = s.rotation | (layer << 16) | (dial << 24);
    let static_image = is_still(&p);
    let mut vf = String::new();
    if !one && !static_image {
        vf = format!("fps=fps={}:round=near,", s.fps)
    }
    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) {
        vf.push_str("format=rgba,premultiply=inplace=1,");
    }
    vf.push_str("scale=480:480:force_original_aspect_ratio=increase:flags=lanczos,crop=480:480,setsar=1,format=rgb24");
    let mut cmd = Command::new(ffmpeg()?);
    cmd.creation_flags(0x08000000).args(["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-protocol_whitelist","file,pipe","-format_whitelist","mov,matroska,webm,avi,gif,image2,image2pipe,jpeg_pipe,png_pipe,bmp_pipe,webp_pipe,apng,webp,mjpeg","-i"]).arg(&p)
 .args(["-map","0:v:0","-an","-sn","-dn","-vf",&vf,"-threads","1"]);
    if one || static_image {
        cmd.args(["-frames:v", "1"]);
    }
    let mut proc = Job(cmd
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{} {e}", tr("无法启动 FFmpeg。", "Could not start FFmpeg.")))?);
    let mut stdout = proc.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let (rtx, rrx) = mpsc::sync_channel(2);
    thread::spawn(move || loop {
        let mut rgb = rrx.try_recv().unwrap_or_else(|_| vec![0u8; BYTES]);
        match stdout.read(&mut rgb[..1]) {
            Ok(0) => break,
            Ok(_) => {
                if let Err(e) = stdout.read_exact(&mut rgb[1..]) {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e));
                break;
            }
        }
        if tx.send(Ok(rgb)).is_err() {
            break;
        }
    });
    let dir = std::env::temp_dir();
    let dest = temp(export.and_then(Path::parent).unwrap_or(&dir));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .map_err(media_error)?;
    let mut guard = PartialFile(dest.clone());
    header(&mut f, s.fps, flags, 0)?;
    let mut count = 0;
    let mut size = 20u64;
    let mut jpeg = Vec::with_capacity(40_000);
    let mut rotation_buffer = Vec::new();
    let mut last = Instant::now();
    loop {
        progress(count)?;
        let rgb = match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(v) => v.map_err(media_error)?,
            Err(mpsc::RecvTimeoutError::Timeout) if last.elapsed() < Duration::from_secs(20) => {
                continue
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(tr("素材解码超时", "Decoding the media timed out.").into())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        last = Instant::now();
        encode_buffered(&rgb, angle, &mut jpeg, &mut rotation_buffer)?;
        let _ = rtx.try_send(rgb);
        size += 8 + jpeg.len() as u64;
        if size > LIMIT || count >= MAX_COUNT {
            return Err(tr("临时素材超过 512 MiB 或 108000 帧，请剪短视频或调低帧率", "The converted media exceeds 512 MiB or 108,000 frames. Shorten the video or lower the frame rate.").into());
        }
        put(&mut f, &jpeg)?;
        count += 1;
    }
    if !proc
        .0
        .wait()
        .map_err(|e| {
            format!(
                "{} {e}",
                tr(
                    "无法获取 FFmpeg 的运行结果。",
                    "Could not check the FFmpeg exit status."
                )
            )
        })?
        .success()
        || count == 0
    {
        return Err(tr(
            "无法解码这个文件，请选择有效的本地 MP4、GIF 或图片",
            "Could not decode the file. Select a valid local MP4, GIF, or image.",
        )
        .into());
    }
    header(&mut f, s.fps, flags, count)?;
    f.flush().map_err(media_error)?;
    drop(f);
    if let Some(target) = export {
        fs::hard_link(&dest, target).map_err(media_error)?;
        return Clip::open(target);
    }
    let mut clip = Clip::open(&dest)?;
    if fs::remove_file(&dest).is_ok() {
        guard.0.clear()
    } else {
        clip._owner = Some(guard)
    }
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export_fixture() -> (PathBuf, Settings, Vec<u8>) {
        let dir = temp(&std::env::temp_dir());
        fs::create_dir(&dir).unwrap();
        let src = dir.join("测试 input.lxv");
        let mut f = File::create_new(&src).unwrap();
        header(&mut f, 25, 270 | (16 << 16) | (2 << 24), 2).unwrap();
        let mut jpeg = Vec::new();
        for color in [10, 214] {
            encode(&vec![color; BYTES], 0, &mut jpeg).unwrap();
            put(&mut f, &jpeg).unwrap();
        }
        drop(f);
        let bytes = fs::read(&src).unwrap();
        let cfg = Settings {
            source: Source::File(src),
            fps: 5,
            rotation: 0,
            overlay: 0,
        };
        (dir, cfg, bytes)
    }

    #[test]
    fn lxv_export_keeps_frames_and_ignores_overrides() {
        let (dir, cfg, bytes) = export_fixture();
        let target = dir.join("output.LXV");
        let mut steps = Vec::new();
        let clip = load(&cfg, false, Some(&target), |i| {
            steps.push(i);
            Ok(())
        })
        .unwrap();
        assert_eq!(steps, [0, 1]);
        assert_eq!(
            (clip.fps, clip.angle, clip.layer, clip.dial, clip.count),
            (25, 270, 16, 2, 2)
        );
        assert_eq!(fs::read(&target).unwrap(), bytes);
        drop(clip);
        fs::remove_file(&target).unwrap();
        fs::remove_file(input_path(&cfg.source).unwrap()).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn lxv_export_rejects_corruption_and_cleans_up() {
        let (dir, cfg, valid) = export_fixture();
        let target = dir.join("output.lxv");
        let src = input_path(&cfg.source).unwrap();
        let second = 28 + u32::from_le_bytes(valid[20..24].try_into().unwrap()) as usize;
        let mut bad_crc = valid.clone();
        bad_crc[second + 4] ^= 1;
        let mut bad_jpeg = valid.clone();
        bad_jpeg[second + 8] = 0;
        let crc = crc32fast::hash(&bad_jpeg[second + 8..]);
        bad_jpeg[second + 4..second + 8].copy_from_slice(&crc.to_le_bytes());
        let mut extra = valid.clone();
        extra.push(42);
        for malformed in [bad_crc, bad_jpeg, extra, valid[..valid.len() - 1].to_vec()] {
            fs::write(&src, &malformed).unwrap();
            assert!(load(&cfg, false, Some(&target), |_| Ok(())).is_err());
            assert_eq!(fs::read(&src).unwrap(), malformed);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        }
        fs::remove_file(src).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn lxv_export_respects_cancel_extension_and_no_clobber() {
        let (dir, cfg, bytes) = export_fixture();
        let target = dir.join("output.lxv");
        let src = input_path(&cfg.source).unwrap();
        assert!(load(&cfg, false, Some(&dir.join("wrong.mp4")), |_| Ok(())).is_err());
        assert!(load(&cfg, false, Some(&src), |_| Ok(())).is_err());
        assert!(load(&cfg, false, Some(&target), |i| if i == 1 {
            Err("cancel".into())
        } else {
            Ok(())
        })
        .is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        // A competing process may create the target after export starts.
        assert!(load(&cfg, false, Some(&target), |i| {
            if i == 1 {
                fs::write(&target, b"other writer").unwrap();
            }
            Ok(())
        })
        .is_err());
        assert_eq!(fs::read(&target).unwrap(), b"other writer");
        assert_eq!(fs::read(&src).unwrap(), bytes);
        fs::remove_file(target).unwrap();
        fs::remove_file(src).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn roundtrip_rotation() {
        let mut a = vec![0; BYTES];
        a[0] = 25;
        a[BYTES - 1] = 196;
        for deg in [0, 90, 180, 270] {
            assert_eq!(a, rotate(&rotate(&a, deg), 360 - deg))
        }
    }
    #[test]
    fn read_loop_and_crc() {
        let p = temp(&std::env::temp_dir());
        let _remove = PartialFile(p.clone());
        let mut file = File::create(&p).unwrap();
        header(&mut file, 20, 90, 1).unwrap();
        let mut j = vec![];
        encode(&vec![32; BYTES], 90, &mut j).unwrap();
        put(&mut file, &j).unwrap();
        drop(file);
        let mut c = Clip::open(&p).unwrap();
        let mut dst = vec![];
        for _ in 0..3 {
            c.next(&mut dst).unwrap();
            assert_eq!(dst, j);
        }
        assert_eq!(preview(&j, 90).unwrap().len(), 480 * 480 * 4);
        drop(c);
        let mut file = OpenOptions::new().write(true).open(&p).unwrap();
        file.seek(SeekFrom::Start(24)).unwrap();
        file.write_all(&[0; 4]).unwrap();
        drop(file);
        assert!(Clip::open(&p).unwrap().next(&mut dst).is_err());
        assert!(decode(&j[..10]).is_err());
    }
    #[test]
    fn bad_header() {
        let p = temp(&std::env::temp_dir());
        let _remove = PartialFile(p.clone());
        let mut file = File::create(&p).unwrap();
        header(&mut file, 0, 91, u32::MAX).unwrap();
        assert!(Clip::open(&p).is_err());
    }
}
