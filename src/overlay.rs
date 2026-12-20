//! Windows-only LX800 overlay. Sampling and rasterization happen once per update.
//! The hot path only blends cached pixels, without GDI, device queries or allocations.
use crate::i18n::tr;
use std::{mem::size_of, ptr::null_mut, time::Instant};
use windows_sys::{
    core::w,
    Wdk::Graphics::Direct3D::*,
    Win32::{
        Foundation::{FILETIME, LUID, SIZE},
        Graphics::Gdi::*,
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    },
};

#[derive(Clone, Copy, Debug)]
enum Metric {
    Cpu,
    Ram,
    Gpu,
    Vram,
    CpuTemp,
    GpuTemp,
}
use Metric::*;

#[derive(Clone, Copy)]
struct Cell(i32, i32, i32, bool, u32);
#[derive(Clone, Copy)]
struct Slot(Metric, &'static str, bool, Cell, Cell, Cell);
include!("layouts.rs");

#[derive(Debug, Default)]
struct Readings {
    cpu: Option<u32>,
    ram: Option<(u64, u64)>,
    gpu: Option<u32>,
    vram: Option<(u64, u64)>,
    gpu_temp: Option<u32>,
}

fn ratio(used: u64, total: u64) -> Option<u32> {
    (total != 0 && used <= total).then(|| (used as f64 * 100.0 / total as f64).round() as u32)
}
fn cpu_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    // Kernel time includes idle.
    Some((ticks(idle), ticks(kernel) + ticks(user)))
}
fn ram_usage() -> Option<(u64, u64)> {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 || m.ullTotalPhys == 0 {
        return None;
    }
    Some((m.ullTotalPhys.checked_sub(m.ullAvailPhys)?, m.ullTotalPhys))
}

// Read existing WDDM statistics only. No vendor library, driver install or service.
// D3DKMTEnumAdapters opens handles to *all* adapters. Close even those not selected.
struct Adapter(u32);
impl Drop for Adapter {
    fn drop(&mut self) {
        unsafe {
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.0 });
        }
    }
}
impl Adapter {
    fn info<T: Default>(&self, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
        let mut result = T::default();
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.0,
            Type: kind,
            pPrivateDriverData: (&mut result as *mut T).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        (unsafe { D3DKMTQueryAdapterInfo(&mut query) } >= 0).then_some(result)
    }
}

fn stats(
    luid: LUID,
    kind: D3DKMT_QUERYSTATISTICS_TYPE,
    index: u32,
) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    let mut q = D3DKMT_QUERYSTATISTICS {
        Type: kind,
        AdapterLuid: luid,
        ..Default::default()
    };
    match kind {
        D3DKMT_QUERYSTATISTICS_SEGMENT => {
            q.Anonymous.QuerySegment = D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT { SegmentId: index }
        }
        D3DKMT_QUERYSTATISTICS_NODE => {
            q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: index }
        }
        _ => {}
    }
    // The API declares a const pointer but writes QueryResult. Preserve mutable provenance.
    (unsafe { D3DKMTQueryStatistics(&raw mut q) } >= 0).then_some(q.QueryResult)
}

struct GpuCounters {
    adapter: Adapter,
    luid: LUID,
    capacity: u64,
    segments: u32,
    nodes: Vec<Option<i64>>,
    sampled: Option<Instant>,
}
impl GpuCounters {
    fn open() -> Option<Self> {
        let mut list = D3DKMT_ENUMADAPTERS::default();
        if unsafe { D3DKMTEnumAdapters(&mut list) } < 0 {
            return None;
        }
        let mut best: Option<Self> = None;
        for entry in list.Adapters.iter().take(list.NumAdapters as usize) {
            if entry.hAdapter == 0 {
                continue;
            }
            let adapter = Adapter(entry.hAdapter);
            let Some(size) = adapter.info::<D3DKMT_SEGMENTSIZEINFO>(KMTQAITYPE_GETSEGMENTSIZE)
            else {
                continue;
            };
            let capacity = size.DedicatedVideoMemorySize;
            if capacity == 0 || best.as_ref().is_some_and(|g| g.capacity >= capacity) {
                continue;
            }
            let luid = entry.AdapterLuid;
            let Some(result) = stats(luid, D3DKMT_QUERYSTATISTICS_ADAPTER, 0) else {
                continue;
            };
            let data = unsafe { result.AdapterInformation };
            if data.NodeCount > 256 || data.NbSegments > 256 {
                continue;
            }
            best = Some(Self {
                adapter,
                luid,
                capacity,
                segments: data.NbSegments,
                nodes: vec![None; data.NodeCount as usize],
                sampled: None,
            });
        }
        best
    }

    fn resident(&self) -> Option<(u64, u64)> {
        let mut dedicated = None;
        for id in 0..self.segments {
            let seg =
                unsafe { stats(self.luid, D3DKMT_QUERYSTATISTICS_SEGMENT, id)?.SegmentInformation };
            if seg.Aperture == 0 {
                dedicated = Some(seg.BytesResident.checked_add(dedicated.unwrap_or(0))?);
            }
        }
        dedicated
            .filter(|&used| used <= self.capacity)
            .map(|used| (used, self.capacity))
    }

    fn read(&mut self, r: &mut Readings) {
        r.vram = self.resident();
        if let Some(perf) = self
            .adapter
            .info::<D3DKMT_ADAPTER_PERFDATA>(KMTQAITYPE_ADAPTERPERFDATA)
        {
            // WDDM reports tenths of a degree. Zero is common on unsupported sensors.
            let t = perf.Temperature;
            if (1..=1500).contains(&t) {
                r.gpu_temp = Some((t + 5) / 10);
            }
        }
        let now = Instant::now();
        let elapsed = self
            .sampled
            .replace(now)
            .map(|prev| now.duration_since(prev).as_secs_f64() * 10_000_000.0);
        // Busiest engine, not the sum of concurrent engines. Times are in 100 ns units.
        let mut busiest = None;
        for (id, last) in self.nodes.iter_mut().enumerate() {
            let current = stats(self.luid, D3DKMT_QUERYSTATISTICS_NODE, id as u32)
                .map(|s| unsafe { s.NodeInformation.GlobalInformation.RunningTime });
            if let (Some(value), Some(prev), Some(dt)) = (current, *last, elapsed) {
                // Some WDDM drivers expose a negative initial offset. Only the
                // elapsed value is meaningful. Reject resets and implausible jumps.
                if let Some(delta) = value
                    .checked_sub(prev)
                    .filter(|&d| d >= 0 && d as f64 <= dt * 1.15)
                {
                    busiest = Some(busiest.unwrap_or(0).max(delta));
                }
            }
            *last = current;
        }
        if let (Some(ticks), Some(delta)) = (elapsed, busiest) {
            if ticks >= 500_000.0 {
                r.gpu = Some((delta as f64 * 100.0 / ticks).round().min(100.0) as u32);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Counters {
    last_cpu: Option<(u64, u64)>,
    gpu: Option<GpuCounters>,
}
impl Counters {
    pub(crate) fn basics(&mut self) -> (Option<u32>, Option<u32>) {
        let data = self.read();
        (data.cpu, data.ram.and_then(|(a, b)| ratio(a, b)))
    }
    fn read(&mut self) -> Readings {
        let mut r = Readings {
            ram: ram_usage(),
            ..Default::default()
        };
        let current = cpu_times();
        if let (Some((idle, total)), Some((idle0, total0))) = (current, self.last_cpu) {
            if total > total0 && idle >= idle0 {
                let dt = total - total0;
                r.cpu = dt
                    .checked_sub(idle - idle0)
                    .and_then(|active| ratio(active, dt));
            }
        }
        self.last_cpu = current;
        if let Some(g) = self.gpu.as_mut() {
            g.read(&mut r);
        }
        r
    }
}
impl Readings {
    fn value(&self, metric: Metric) -> String {
        match metric {
            Cpu => self.cpu,
            Ram => self.ram.and_then(|(u, t)| ratio(u, t)),
            Gpu => self.gpu,
            Vram => self.vram.and_then(|(u, t)| ratio(u, t)),
            CpuTemp => None,
            GpuTemp => self.gpu_temp,
        }
        .map_or_else(|| "--".into(), |v| v.to_string())
    }
    fn label(&self, metric: Metric, label: &str, details: bool) -> String {
        // Keep the template identifiers and hardware abbreviations unchanged.
        let label = match label {
            "CPU USAGE" => tr("CPU 占用", "CPU USAGE"),
            "GPU USAGE" => tr("GPU 占用", "GPU USAGE"),
            other => other,
        };
        if details {
            let usage = match metric {
                Ram => self.ram,
                Vram => self.vram,
                _ => None,
            };
            if let Some((used, total)) = usage {
                const GIB: f64 = 1_073_741_824.0;
                return format!(
                    "{label} {:.2}G/{:.0}G",
                    used as f64 / GIB,
                    total as f64 / GIB
                );
            }
        }
        label.to_string()
    }
}

// A monochrome, top-down 32-bit DIB is used as a glyph rasterizer.
// Font substitution is intentional: no third-party fonts are installed or bundled.
const W: usize = 256;
const H: usize = 112;
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            DeleteDC(self.dc);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}
impl Surface {
    fn new() -> Result<Self, String> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W as i32,
                biHeight: -(H as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(
                    tr("无法创建叠加层画布", "Could not create the overlay canvas.").into(),
                );
            }
            let mut result = Self {
                dc,
                bitmap: null_mut(),
                old: null_mut(),
                bits: null_mut(),
            };
            let mut bits = null_mut();
            result.bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if result.bitmap.is_null() || bits.is_null() {
                return Err(tr(
                    "无法分配叠加层位图",
                    "Could not allocate the overlay bitmap.",
                )
                .into());
            }
            result.old = SelectObject(dc, result.bitmap);
            if result.old.is_null() {
                return Err(
                    tr("无法激活叠加层位图", "Could not select the overlay bitmap.").into(),
                );
            }
            result.bits = bits.cast();
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00ff_ffff);
            Ok(result)
        }
    }

    fn draw(
        &mut self,
        out: &mut Vec<Pixel>,
        cell: Cell,
        text: &str,
        limit: i32,
        bold: bool,
    ) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let Cell(x, y, height, center, color) = cell;
        let utf: Vec<u16> = text.encode_utf16().collect();
        let len = utf.len() as i32;
        let mut size = SIZE::default();
        unsafe {
            let font = CreateFontW(
                height,
                0,
                0,
                0,
                if bold { FW_BOLD } else { FW_SEMIBOLD } as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_TT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                ANTIALIASED_QUALITY.into(),
                DEFAULT_PITCH.into(),
                if text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                    w!("Microsoft YaHei UI")
                } else {
                    w!("Segoe UI")
                },
            );
            if font.is_null() {
                return Err(tr("无法创建叠加层字体", "Could not create the overlay font.").into());
            }
            let old = SelectObject(self.dc, font);
            if old.is_null() {
                DeleteObject(font);
                return Err(tr("无法激活叠加层字体", "Could not select the overlay font.").into());
            }
            self.bits.write_bytes(0, W * H);
            let measured = GetTextExtentPoint32W(self.dc, utf.as_ptr(), len, &mut size);
            let painted = TextOutW(self.dc, 0, 0, utf.as_ptr(), len);
            let synced = GdiFlush();
            SelectObject(self.dc, old);
            DeleteObject(font);
            if measured == 0 || painted == 0 || synced == 0 {
                return Err(tr("无法绘制叠加层文字", "Could not draw the overlay text.").into());
            }
        }
        let src = unsafe { std::slice::from_raw_parts(self.bits, W * H) };
        let src_width = size.cx.clamp(1, W as i32);
        let width = src_width.min(limit);
        let left = if center { x - width / 2 } else { x };
        for row in 0..size.cy.min(H as i32) {
            for col in 0..width {
                let xx = left + col;
                let yy = y + row;
                if !(0..480).contains(&xx) || !(0..480).contains(&yy) {
                    continue;
                }
                // Compress long labels horizontally, preserving antialiasing at edges.
                let start = col * src_width / width;
                let end = (col + 1) * src_width / width;
                let mut sum = 0;
                for dx in start..end {
                    sum += (src[row as usize * W + dx as usize] & 255) as i32;
                }
                let alpha = (sum / (end - start)) as u8;
                if alpha == 0 {
                    continue;
                }
                out.push(Pixel {
                    offset: ((yy * 480 + xx) * 3) as u32,
                    alpha,
                    rgb: [(color >> 16) as u8, (color >> 8) as u8, color as u8],
                });
            }
        }
        Ok(())
    }
}

struct Pixel {
    offset: u32,
    alpha: u8,
    rgb: [u8; 3],
}
// Optical positions from the approved 480x480 circular preview. Keep glyphs
// horizontal, even though the baselines follow the lower or upper arc.
const ARC: [(i32, i32); 5] = [(112, 341), (176, 375), (240, 386), (304, 375), (368, 341)];
#[derive(Clone, Copy)]
enum Edge {
    Bottom,
    Top,
}
impl Edge {
    fn place(self, (x, y): (i32, i32)) -> (i32, i32) {
        (
            x,
            match self {
                Self::Bottom => y,
                Self::Top => 480 - y - 52,
            },
        )
    }
    fn shade(self, rgb: &mut [u8]) {
        // The falloff only depends on position. Build it once per process.
        static GAIN: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let gain = GAIN.get_or_init(|| {
            (300..480)
                .flat_map(|y| {
                    (0..480).map(move |x| {
                        let r2 = (x as f32 - 239.5).powi(2) + (y as f32 - 239.5).powi(2);
                        let alpha = ((r2 - 14500.) / 16500.).clamp(0., 1.)
                            * ((y as f32 - 300.) / 55.).min(1.)
                            * 0.63;
                        (255. * (1. - alpha)).round() as u8
                    })
                })
                .collect()
        });
        for (i, weights) in gain.as_chunks::<480>().0.iter().enumerate() {
            let y = match self {
                Self::Bottom => 300 + i,
                Self::Top => 179 - i,
            };
            for (px, &weight) in rgb[y * 1440..(y + 1) * 1440]
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(weights)
            {
                for v in px {
                    *v = (u16::from(*v) * u16::from(weight) / 255) as u8;
                }
            }
        }
    }
}
pub struct Overlay {
    slots: &'static [Slot; 6],
    bar: Option<Edge>,
    extended: bool,
    counters: Counters,
    pixels: Vec<Pixel>,
}
impl Overlay {
    pub fn new(index: u32) -> Result<Self, String> {
        if !(1..=14).contains(&index) && index != 16 {
            return Err(tr("不支持的 LX800 图层", "Unsupported LX800 overlay.").into());
        }
        let mut overlay = Self {
            slots: &LAYOUTS[index.min(12) as usize - 1],
            extended: index == 16,
            bar: match index {
                13 | 16 => Some(Edge::Bottom),
                14 => Some(Edge::Top),
                _ => None,
            },
            counters: Counters {
                last_cpu: None,
                gpu: GpuCounters::open(),
            },
            pixels: Vec::with_capacity(8192),
        };
        // Prime interval counters without blocking playback. Unavailable values use "--".
        overlay.update()?;
        Ok(overlay)
    }
    pub fn update(&mut self) -> Result<(), String> {
        let data = self.counters.read();
        self.render(&data)
    }
    fn render(&mut self, data: &Readings) -> Result<(), String> {
        let mut canvas = Surface::new()?;
        self.pixels.clear();
        if self.extended {
            let mhz = |n: Option<u32>| n.map_or_else(|| "--".into(), |n| format!("{n} MHz"));
            let gpu = self
                .counters
                .gpu
                .as_ref()
                .and_then(|g| {
                    g.adapter
                        .info::<D3DKMT_NODE_PERFDATA>(KMTQAITYPE_NODEPERFDATA)
                })
                .map(|v| v.Frequency / 1_000_000)
                .filter(|v| (1..=20000).contains(v))
                .map(|v| v as u32);
            let rate =
                crate::frequencies::ram_rate().map_or_else(|| "--".into(), |n| format!("{n} MT/s"));
            for (i, (key, value)) in [
                ("CPU", mhz(crate::frequencies::cpu_mhz())),
                ("GPU", mhz(gpu)),
                ("RAM", rate),
            ]
            .into_iter()
            .enumerate()
            {
                let (x, y) = [(126, 83), (240, 40), (354, 83)][i];
                canvas.draw(
                    &mut self.pixels,
                    Cell(x, y, 18, true, 0xb3f6ed),
                    key,
                    106,
                    false,
                )?;
                canvas.draw(
                    &mut self.pixels,
                    Cell(x, y + 19, 23, true, 0xffffff),
                    &value,
                    108,
                    true,
                )?;
            }
        }
        if let Some(edge) = self.bar {
            for (i, (key, name)) in [
                (Cpu, "CPU"),
                (Gpu, "GPU"),
                (Ram, "RAM"),
                (Vram, "VRAM"),
                (GpuTemp, "GPU °C"),
            ]
            .into_iter()
            .enumerate()
            {
                let (x, top) = edge.place(ARC[i]);
                canvas.draw(
                    &mut self.pixels,
                    Cell(x, top, 19, true, 0xb3f6ed),
                    name,
                    60,
                    false,
                )?;
                let mut value = data.value(key);
                if value != "--" {
                    value.push(if matches!(key, GpuTemp) { '°' } else { '%' });
                }
                canvas.draw(
                    &mut self.pixels,
                    Cell(x, top + 20, 30, true, 0xffffff),
                    &value,
                    60,
                    true,
                )?;
            }
            return Ok(());
        }
        for &Slot(metric, text, details, label, value, unit) in self.slots {
            let name = data.label(metric, text, details);
            let label_limit = if label.2 >= 20 { 140 } else { 91 };
            canvas.draw(&mut self.pixels, label, &name, label_limit, false)?;
            let space = (unit.0 - value.0).abs();
            let bound = if unit.1 >= value.1 + value.2 - 2 {
                120
            } else if value.3 {
                (2 * space - if unit.3 { unit.2 } else { 3 }).max(24)
            } else {
                (space - 1).max(16)
            };
            canvas.draw(&mut self.pixels, value, &data.value(metric), bound, true)?;
            let symbol = if matches!(metric, CpuTemp | GpuTemp) {
                "°C"
            } else {
                "%"
            };
            canvas.draw(&mut self.pixels, unit, symbol, 40, false)?;
        }
        Ok(())
    }
    pub fn apply(&self, rgb: &mut [u8]) {
        if rgb.len() != 480 * 480 * 3 {
            return;
        }
        if self.extended {
            Edge::Top.shade(rgb);
        }
        if let Some(edge) = self.bar {
            edge.shade(rgb);
        }
        self.blend(rgb)
    }
    fn blend(&self, rgb: &mut [u8]) {
        // Subtle one-pixel shadow keeps white labels readable over bright video.
        for p in &self.pixels {
            let n = p.offset as usize + 480 * 3;
            if n + 3 <= rgb.len() {
                let scale = 255 - u16::from(p.alpha) * 2 / 3;
                for dst in &mut rgb[n..n + 3] {
                    *dst = ((u16::from(*dst) * scale + 127) / 255) as u8;
                }
            }
        }
        for p in &self.pixels {
            let n = p.offset as usize;
            let a = u16::from(p.alpha);
            for (dst, c) in rgb[n..n + 3].iter_mut().zip(p.rgb) {
                *dst = ((u16::from(c) * a + u16::from(*dst) * (255 - a) + 127) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS,
    };
    #[test]
    fn arc_fits_factory_aperture() {
        let mut max_r = 0.0f32;
        let mut checked = 0;
        for id in [13, 14, 16] {
            let mut o = Overlay::new(id).unwrap();
            let edge = o.bar.unwrap();
            for n in (0..=100).chain([125, 150, 999]) {
                let perc = n.min(100);
                let values = (u64::from(perc), 100);
                let data = if n == 999 {
                    Readings::default()
                } else {
                    Readings {
                        cpu: Some(perc),
                        gpu: Some(perc),
                        ram: Some(values),
                        vram: Some(values),
                        gpu_temp: Some(n),
                    }
                };
                o.render(&data).unwrap();
                for point in ARC {
                    let (cx, top) = edge.place(point);
                    for (y0, y1) in [(top, top + 19), (top + 20, top + 50)] {
                        assert!(
                            o.pixels.iter().any(|p| {
                                let i = p.offset as i32 / 3;
                                (i % 480 - cx).abs() <= 30 && (y0..y1).contains(&(i / 480))
                            }),
                            "missing metric at {cx}, {y0}"
                        );
                    }
                }
                // Rotating a square aperture by a quarter turn preserves r.
                // Include the extra pixel for the drop shadow.
                for pixel in &o.pixels {
                    let p = pixel.offset / 3;
                    for dy in [0, 1] {
                        let r = ((p % 480) as f32 - 239.5).hypot((p / 480 + dy) as f32 - 239.5);
                        max_r = max_r.max(r);
                        checked += 1;
                    }
                }
            }
            eprintln!("layer {id}: max radius {max_r:.2} px, {checked} glyph/shadow checks");
            assert!(max_r <= 225.0);
        }
    }
    #[test]
    fn live_check() {
        let mut overlay = Overlay::new(1).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1050));
        let data = overlay.counters.read();
        eprintln!("{data:?}");
        assert!(data.cpu.is_some() && data.ram.is_some());
        assert_eq!(data.value(CpuTemp), "--");
        assert!(Overlay::new(0).is_err() && Overlay::new(15).is_err());
        for (i, y) in [(13, 430), (14, 50)] {
            let mut o = Overlay::new(i).unwrap();
            o.render(&data).unwrap();
            let mut canvas = vec![150; 480 * 480 * 3];
            o.apply(&mut canvas);
            assert_ne!(canvas[(y * 480 + 120) * 3], 150);
            assert_eq!(canvas[(240 * 480 + 120) * 3], 150);
        }
        let mut frame = vec![0u8; 480 * 480 * 3];
        for i in 1..=12 {
            let mut o = Overlay::new(i).unwrap();
            o.render(&data).unwrap();
            frame.fill(0);
            o.apply(&mut frame);
            assert!(o.pixels.len() > 200 && o.pixels.len() < 40_000);
            for &Slot(_, _, _, _, Cell(x, y, height, _, _), _) in o.slots {
                assert!(o.pixels.iter().any(|p| {
                    let pixel = p.offset as i32 / 3;
                    (pixel % 480 - x).abs() < height && (y..=y + height).contains(&(pixel / 480))
                }));
            }
            assert!(frame.iter().any(|&c| c != 0));
        }
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let before = count();
        {
            let _live = Surface::new().unwrap();
            assert!(count() > before);
        }
        for _ in 0..300 {
            overlay.update().unwrap();
        }
        let after = count();
        eprintln!("GDI objects before={before} after={after}");
        assert_eq!(before, after);
    }
}
