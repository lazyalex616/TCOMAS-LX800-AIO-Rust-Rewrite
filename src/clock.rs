//! Circular dial with a cached minute layer and stepped or sweeping seconds.
use crate::i18n::tr;
use std::{f32::consts::TAU, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME,
    Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GdiFlush,
        SelectObject, SetBkMode, SetTextAlign, SetTextColor, TextOutW, ANTIALIASED_QUALITY,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET, DIB_RGB_COLORS, HBITMAP, HDC,
        HGDIOBJ, TA_BASELINE, TA_CENTER, TRANSPARENT,
    },
    System::SystemInformation::GetLocalTime,
};
pub const RATES: [u32; 6] = [5, 10, 15, 20, 25, 30];
pub const HZ: u64 = 30;
const SIDE: usize = 480;
const LIME: u32 = 0xbafa00;
const WHITE: u32 = 0xffffff;
#[derive(Default)]
pub struct Clock {
    lime: bool,
    rate: u32,
    checked: Option<std::time::Instant>,
    last_sample: Option<u64>,
    values: (Option<u32>, Option<u32>),
    counters: crate::overlay::Counters,
    minute: Option<([u16; 5], bool, Vec<u32>)>,
    samples: std::collections::VecDeque<u32>,
}
impl Clock {
    pub fn new(lime: bool) -> Self {
        let mut c = Self {
            lime,
            rate: crate::service::monitor_rate().unwrap_or(HZ as u32),
            ..Self::default()
        };
        c.counters.basics();
        c
    }
    pub fn sample_due(&mut self, frame: u64) -> bool {
        if self
            .checked
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(200))
        {
            self.checked = Some(std::time::Instant::now());
            if let Some(rate) = crate::service::monitor_rate().filter(|v| *v != self.rate) {
                self.rate = rate;
                self.samples.clear();
                self.last_sample = None;
                crate::service::report(&format!("CPU / RAM · {rate} Hz"));
            }
        }
        let slot = frame * u64::from(self.rate) / HZ;
        self.last_sample.replace(slot) != Some(slot)
    }
    pub fn render(&mut self, sample: bool) -> Result<Vec<u8>, String> {
        let mut t = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut t) };
        if sample {
            let (cpu, ram) = self.counters.basics();
            // Smooth the quantized Windows CPU ticks over the last 200 ms.
            if let Some(value) = cpu {
                if self.samples.len() == (self.rate / 5).max(1) as usize {
                    self.samples.pop_front();
                }
                self.samples.push_back(value);
            }
            let n = self.samples.len() as u32;
            let cpu = (n > 0).then(|| (self.samples.iter().sum::<u32>() + n / 2) / n);
            self.values = (cpu, ram);
        }
        self.render_dial(t, self.values.0, self.values.1)
    }
}
fn date_text(t: &SYSTEMTIME, english: bool) -> (&'static str, String) {
    if english {
        let day = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"][t.wDayOfWeek as usize];
        let month = [
            "", "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
        ][t.wMonth as usize];
        (day, format!("{:02} {month}", t.wDay))
    } else {
        let day = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"][t.wDayOfWeek as usize];
        (day, format!("{}月{}日", t.wMonth, t.wDay))
    }
}
impl Clock {
    pub fn sample(lime: bool) -> Result<Vec<u8>, String> {
        let t = SYSTEMTIME {
            wYear: 2027,
            wDay: 1,
            wMonth: 1,
            wDayOfWeek: 5,
            wHour: 22,
            wMinute: if lime { 16 } else { 18 },
            wSecond: if lime { 0 } else { 10 },
            ..Default::default()
        };
        Self {
            lime,

            ..Self::default()
        }
        .render_dial(
            t,
            Some(if lime { 12 } else { 5 }),
            Some(if lime { 51 } else { 46 }),
        )
    }
    fn render_dial(
        &mut self,
        t: SYSTEMTIME,
        cpu: Option<u32>,
        ram: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        let key = [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute];
        let english = crate::i18n::is_en();
        let mut face = Surface::new()?;
        if let Some((_, _, layer)) = self
            .minute
            .as_ref()
            .filter(|(k, en, _)| *k == key && *en == english)
        {
            face.pixels().copy_from_slice(layer);
        } else {
            face.draw_base(&t, english, self.lime)?;
            face.flush()?;
            self.minute = Some((key, english, face.pixels().to_vec()));
        }
        if self.lime {
            let tip = polar(t.wSecond as f32 + t.wMilliseconds as f32 / 1000., 230.);
            line(face.pixels(), tip, tip, 15., LIME);
        } else {
            second_marker(face.pixels(), t.wSecond);
        }
        for (i, value) in [cpu, ram].into_iter().enumerate() {
            let v = value
                .map(|n| format!("{n}%"))
                .unwrap_or_else(|| "--%".into());
            if self.lime {
                let w = if v.len() == 2 { 54 } else { 77 };
                face.fitted(
                    &v,
                    [if i == 0 { 360 } else { 369 }, 207 + i * 50, w, 36],
                    LIME,
                    true,
                )?;
            } else {
                let x = [156usize, 324][i];
                let left = x as f32 - 63.;
                let pixels = face.pixels();
                line(pixels, (left, 302.), (left + 126., 302.), 11., 0x343434);
                if let Some(n) = value.filter(|&n| n > 0) {
                    line(
                        pixels,
                        (left, 302.),
                        (left + 126. * n as f32 / 100., 302.),
                        11.,
                        [0x00aaff, 0x58f997][i],
                    );
                }
                let w = match v.len() {
                    2 => 89,
                    3 => 128,
                    _ => 146,
                };
                let left = x - w / 2;
                face.fitted(
                    v.trim_end_matches('%'),
                    [left, 211, w - 46, 65],
                    WHITE,
                    true,
                )?;
                face.fitted("%", [left + w - 41, 223, 41, 41], WHITE, false)?;
            }
        }
        face.into_rgb()
    }
}
pub fn standby() -> Result<Vec<u8>, String> {
    let mut face = Surface::new()?;
    let pixels = face.pixels();
    pixels.fill(0);
    for i in 0..60 {
        let (inside, width, color) = if i % 5 == 0 {
            (201., 5., 0x626d79)
        } else {
            (217., 2., 0x26323f)
        };
        line(
            pixels,
            polar(i as f32, inside),
            polar(i as f32, 231.),
            width,
            color,
        );
    }
    for (center, size, color) in [
        ((235., 199.), 112., 0x8193ac),
        ((256., 181.), 99., 0),
        ((286., 159.), 5., 0x647ea0),
    ] {
        line(pixels, center, center, size, color);
    }
    line(pixels, (257., 146.), (257., 166.), 2., 0x9caec0);
    line(pixels, (247., 156.), (267., 156.), 2., 0x9caec0);
    face.fitted("STANDBY", [158, 302, 164, 22], 0x8093a8, false)?;
    face.into_rgb()
}
fn second_marker(buf: &mut [u32], second: u16) {
    let angle = second as f32;
    let orange = 0xff741b;
    line(buf, polar(angle, 201.), polar(angle, 229.), 11., orange);
    let tip = polar(angle, 185.);
    line(buf, tip, tip, 15., orange);
    line(buf, tip, tip, 6., 0xfff1c8);
}

fn metric_icons(p: &mut [u32]) {
    let blue = 0x18b5ff;
    let green = 0x58f997;
    let rect = |p: &mut [u32], x: f32, y: f32, w: f32, h: f32, c: u32| {
        for dy in [0., h] {
            line(p, (x, y + dy), (x + w, y + dy), 2.5, c);
        }
        for dx in [0., w] {
            line(p, (x + dx, y), (x + dx, y + h), 2.5, c);
        }
    };
    rect(p, 104., 168., 19., 19., blue);
    rect(p, 110., 174., 7., 7., blue);
    for i in [4., 9.5, 15.] {
        for (edge, end) in [(0., -3.5), (19., 22.5)] {
            line(p, (104. + i, 168. + edge), (104. + i, 168. + end), 2., blue);
            line(p, (104. + edge, 168. + i), (104. + end, 168. + i), 2., blue);
        }
    }
    rect(p, 260., 168., 33., 16., green);
    for i in 0..4 {
        let x = 266. + 7. * i as f32;
        line(p, (x, 173.), (x, 179.), 3.5, green);
    }
    for i in 0..8 {
        let x = 262. + 4. * i as f32;
        line(p, (x, 185.), (x, 188.), 2., green);
    }
}
fn tick(buf: &mut [u32], second: u16, color: u32) {
    let (r, w) = if second.is_multiple_of(5) {
        (199., 7.)
    } else {
        (213., 3.5)
    };
    line(
        buf,
        polar(second as f32, r),
        polar(second as f32, 231.),
        w,
        color,
    );
}
fn polar(seconds: f32, r: f32) -> (f32, f32) {
    let (s, c) = (seconds * TAU / 60.).sin_cos();
    (239.5 + r * s, 239.5 - r * c)
}

impl Surface {
    fn draw_base(&mut self, t: &SYSTEMTIME, english: bool, lime: bool) -> Result<(), String> {
        let (day, date) = date_text(t, english || lime);
        let pixels = self.pixels();
        pixels.fill(0);
        for i in 0..60 {
            if lime {
                let (inner, width) = if i % 5 == 0 { (214., 4.) } else { (222., 2.) };
                line(
                    pixels,
                    polar(i as f32, inner),
                    polar(i as f32, 232.),
                    width,
                    LIME,
                );
            } else {
                tick(pixels, i, if i % 5 == 0 { WHITE } else { 0x909090 });
            }
        }
        if lime {
            self.large_pair(t.wHour, 101, WHITE);
            self.large_pair(t.wMinute, 255, LIME);
            self.fitted(&format!("{day} {date}"), [276, 160, 153, 23], LIME, true)?;
            for (label, y) in [("CPU", 243), ("RAM", 293)] {
                self.fitted(
                    label,
                    [275, y - 36, if label == "CPU" { 74 } else { 85 }, 36],
                    WHITE,
                    true,
                )?;
            }
        } else {
            metric_icons(self.pixels());
            self.text(240, 109, 24, 500, 0xe5e5e5, &format!("{day}  ·  {date}"))?;
            self.text(
                240,
                146,
                33,
                600,
                WHITE,
                &format!("{:02}:{:02}", t.wHour, t.wMinute),
            )?;
            for (x, label) in [(173, "CPU"), (345, "RAM")] {
                self.text(x, 191, 37, 700, WHITE, label)?;
            }
        }
        Ok(())
    }

    // Normalize the actual glyph bounds across Windows DPI and font metrics.
    fn fitted(
        &mut self,
        value: &str,
        [left, top, width, height]: [usize; 4],
        color: u32,
        heavy: bool,
    ) -> Result<(), String> {
        let mut mask = Self::new()?;
        mask.pixels().fill(0);
        let size = if value.len() > 6 {
            68
        } else if value.len() == 5 {
            158
        } else {
            124
        };
        mask.text(240, 240, size, if heavy { 900 } else { 600 }, WHITE, value)?;
        mask.flush()?;
        let src = mask.pixels();
        let (mut l, mut r, mut t, mut b) = (SIDE, 0, SIDE, 0);
        for row in 60..260 {
            let pixels = &src[row * SIDE..(row + 1) * SIDE];
            if let Some(first) = pixels.iter().position(|v| v & 255 != 0) {
                l = l.min(first);
                r = r.max(pixels.iter().rposition(|v| v & 255 != 0).unwrap());
                t = t.min(row);
                b = row;
            }
        }
        if l > r {
            return Err("Empty clock glyph".into());
        }
        let dst = self.pixels();
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0;
                for dy in [1, 3, 5, 7] {
                    let row = (t + (8 * y + dy) * (b - t + 1) / (height * 8)) * SIDE;
                    for dx in [1, 3, 5, 7] {
                        sum += src[row + l + (8 * x + dx) * (r - l + 1) / (width * 8)] & 255;
                    }
                }
                let tint = |shift: u32| (((color >> shift) & 255) * sum / 4080) << shift;
                dst[(top + y) * SIDE + left + x] = tint(0) | tint(8) | tint(16);
            }
        }
        Ok(())
    }

    // Draw chunky numerals on a 94 x 144 grid, sampled at 2x on minute changes.
    fn large_pair(&mut self, number: u16, top: usize, color: u32) {
        let dst = self.pixels();
        let inset = top > 200 && number / 10 != 1;
        for (digit, left, width) in [
            (
                number / 10,
                if inset { 94 } else { 59 },
                if inset {
                    76
                } else if number / 10 == 1 {
                    68
                } else {
                    94
                },
            ),
            (
                number % 10,
                if inset {
                    177
                } else if number / 10 == 1 {
                    139
                } else {
                    159
                },
                if inset {
                    76
                } else if number / 10 == 1 {
                    114
                } else {
                    94
                },
            ),
        ] {
            for y in 0..144 {
                for x in 0..width {
                    let mut sum = 0;
                    for dy in [0.25, 0.75] {
                        for dx in [0.25, 0.75] {
                            if block_digit(
                                digit,
                                (x as f32 + dx) * 94. / width as f32,
                                y as f32 + dy,
                            ) {
                                sum += 1;
                            }
                        }
                    }
                    let tint = |shift: u32| (((color >> shift) & 255) * sum / 4) << shift;
                    dst[(top + y) * SIDE + left + x] = tint(0) | tint(8) | tint(16);
                }
            }
        }
    }
}
fn block_digit(digit: u16, x: f32, y: f32) -> bool {
    let rect = |l: f32, t: f32, r: f32, b: f32, radius: f32| {
        let dx = (x - x.clamp(l + radius, r - radius)).abs();
        let dy = (y - y.clamp(t + radius, b - radius)).abs();
        dx * dx + dy * dy <= radius * radius
    };
    let full = rect(0., 0., 94., 144., 33.);
    let top = rect(0., 0., 94., 90., 32.);
    let bottom = rect(0., 54., 94., 144., 32.);
    let upper = rect(32., 30., 62., 60., 7.);
    let lower = rect(32., 85., 62., 115., 7.);
    match digit {
        0 => full && !rect(33., 32., 61., 112., 7.),
        1 => x >= 38. || (y >= 20. - x * 0.6 && y <= 58. - x * 0.6),
        2 => {
            // Rounded transitions between the diagonal and the two uprights.
            let upper_edge = if y < 51. {
                62. - (y - 43.).max(0.).powi(2) * 0.075
            } else if y < 90. {
                57.2 - (y - 51.) * 1.2
            } else {
                (110. - y).max(0.).powi(2) * 0.026
            };
            let lower_edge = 94.
                - if y < 60. {
                    0.
                } else if y < 76. {
                    (y - 60.).powi(2) * 0.036
                } else {
                    9.216 + (y - 76.) * 1.23
                };
            (top && y < 51. && !rect(34., 32., 62., 72., 6.))
                || (y >= 43. && x >= upper_edge && x < lower_edge)
                || y >= 110.
        }
        3 => {
            (top || bottom)
                && !upper
                && !lower
                && !(x < 40. && ((34.0..60.).contains(&y) || (85.0..111.).contains(&y)))
                && !(x < 19. && (59.0..86.).contains(&y))
        }
        4 => {
            (56.0..87.).contains(&x)
                || (80.0..111.).contains(&y)
                || (y <= 81. && x + y * 0.55 >= 44. && x + y * 0.55 < 79.)
        }
        5 => {
            y < 32.
                || (x < 33. && y < 72.)
                || (bottom && !lower && !(x < 36. && (85.0..104.).contains(&y)))
        }
        6 => {
            ((full && y < 45. && !rect(32., 33., 62., 73., 8.))
                || (x < 33. && (35.0..100.).contains(&y))
                || bottom)
                && !lower
        }
        7 => y < 33. || (x + 0.4 * y >= 67. && x + 0.4 * y <= 105.),
        8 => (top || bottom) && !upper && !lower,
        9 => block_digit(6, 94. - x, 144. - y),
        _ => false,
    }
}

// Antialiased round-ended stroke. Coordinates and colours stay in RGB space.
fn line(buf: &mut [u32], (x, y): (f32, f32), (u, v): (f32, f32), width: f32, color: u32) {
    let (dx, dy) = (u - x, v - y);
    let factor = 1. / (dx * dx + dy * dy).max(0.0001);
    let reach = (width + 1.) / 2.;
    let y0 = (y.min(v) - reach).max(0.) as usize;
    let y1 = ((y.max(v) + reach) as usize).min(SIDE - 1);
    let x0 = (x.min(u) - reach).max(0.) as usize;
    let x1 = ((x.max(u) + reach) as usize).min(SIDE - 1);
    for j in y0..=y1 {
        for i in x0..=x1 {
            let (px, py) = (i as f32 - x, j as f32 - y);
            let t = ((px * dx + py * dy) * factor).clamp(0., 1.);
            let dist = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
            if dist >= reach {
                continue;
            }
            let target = &mut buf[j * SIDE + i];
            let a = ((reach - dist).min(1.) * 256.) as u32;
            let channel = |s: u32| {
                ((((*target >> s) & 255) * (256 - a) + ((color >> s) & 255) * a) >> 8) << s
            };
            *target = channel(16) | channel(8) | channel(0);
        }
    }
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    ptr: *mut u32,
}

impl Surface {
    fn new() -> Result<Self, String> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIDE as i32,
                biHeight: -(SIDE as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: private memory DC and top-down 32-bit DIB, no external window.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(tr("无法创建时钟画布", "Could not create the clock canvas.").into());
            }
            let mut ptr = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return Err(tr("无法分配时钟位图", "Could not allocate the clock bitmap.").into());
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return Err(tr("无法激活时钟位图", "Could not select the clock bitmap.").into());
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextAlign(dc, TA_CENTER | TA_BASELINE);
            Ok(Self {
                dc,
                bitmap,
                old,
                ptr: ptr.cast(),
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: DIB has SIDE aligned rows of SIDE pixels. Its owner is mutably
        // borrowed throughout and the caller never interleaves GDI operations.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, SIDE * SIDE) }
    }

    fn text(
        &mut self,
        x: i32,
        y: i32,
        size: i32,
        weight: i32,
        color: u32,
        value: &str,
    ) -> Result<(), String> {
        let letters: Vec<_> = value.encode_utf16().collect();
        let bgr = color.swap_bytes() >> 8;
        // SAFETY: UTF-16 buffers are live through the calls. Restore the prior
        // font before deleting the temporary one on both success and failure.
        let ok = unsafe {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                if weight == 900 && size == 68 {
                    windows_sys::w!("Arial Black")
                } else if weight == 900 {
                    windows_sys::w!("Impact")
                } else if value.is_ascii() {
                    windows_sys::w!("Segoe UI")
                } else {
                    windows_sys::w!("Microsoft YaHei UI")
                },
            );
            if font.is_null() {
                return Err(tr("无法创建时钟字体", "Could not create the clock font.").into());
            }
            let old = SelectObject(self.dc, font);
            let mut ok = false;
            if !old.is_null() {
                SetTextColor(self.dc, bgr);
                ok = TextOutW(self.dc, x, y, letters.as_ptr(), letters.len() as i32) != 0;
                SelectObject(self.dc, old);
            }
            DeleteObject(font);
            ok
        };
        if ok {
            Ok(())
        } else {
            Err(tr("无法绘制时钟文字", "Could not draw the clock text.").into())
        }
    }

    fn flush(&self) -> Result<(), String> {
        // SAFETY: flush before accessing the DIB memory after text drawing.
        if unsafe { GdiFlush() } == 0 {
            return Err(tr("无法完成时钟绘制", "Could not finish drawing the clock.").into());
        }
        Ok(())
    }
    fn into_rgb(mut self) -> Result<Vec<u8>, String> {
        self.flush()?;
        let mut rgb = Vec::with_capacity(SIDE * SIDE * 3);
        for &pixel in self.pixels().iter() {
            rgb.extend_from_slice(&pixel.to_be_bytes()[1..]);
        }
        Ok(rgb)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: this type uniquely owns the bitmap and memory DC.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_do_not_change_clock_cadence() {
        for rate in RATES {
            let mut clock = Clock {
                rate,
                ..Default::default()
            };
            assert_eq!(
                (0..HZ * 3).filter(|&i| clock.sample_due(i)).count(),
                3 * rate as usize
            );
        }
    }
    #[test]
    fn stepped_seconds_and_cache() {
        let mut c = Clock::default();
        let mut t = SYSTEMTIME {
            wMonth: 1,
            wDay: 1,
            ..Default::default()
        };
        let a = c.render_dial(t, Some(5), Some(46)).unwrap();
        t.wMilliseconds = 17;
        let b = c.render_dial(t, Some(5), Some(46)).unwrap();
        assert_eq!(a, b);
        t.wSecond = 1;
        assert_ne!(a, c.render_dial(t, Some(5), Some(46)).unwrap());
        t.wMinute = 1;
        let d = c.render_dial(t, Some(100), Some(0)).unwrap();
        assert_ne!(d, b);
        assert_eq!(
            d,
            Clock::default().render_dial(t, Some(100), Some(0)).unwrap()
        );
    }
    #[test]
    fn second_dot_stays_inside_the_round_screen() {
        let mut pixels = vec![0; SIDE * SIDE];
        for s in 0..60 {
            pixels.fill(0);
            second_marker(&mut pixels, s);
            let (x, y) = polar(s as f32, 185.);
            assert_eq!(
                pixels[y.round() as usize * SIDE + x.round() as usize],
                0xfff1c8
            );
            for (i, &v) in pixels.iter().enumerate().filter(|(_, v)| **v != 0) {
                let r = (i % SIDE) as f32 - 239.5;
                let h = (i / SIDE) as f32 - 239.5;
                assert!((176.0..236.0).contains(&r.hypot(h)), "{v}");
            }
        }
    }
    #[test]
    fn all_digits_and_extremes() {
        for lime in [false, true] {
            let mut c = Clock {
                lime,
                ..Default::default()
            };
            for minute in [1, 23, 45, 7, 58, 59, 16, 37, 49] {
                let t = SYSTEMTIME {
                    wYear: 2027,
                    wMonth: 12,
                    wDay: 31,
                    wHour: 23,
                    wMinute: minute,
                    wSecond: 59,
                    wMilliseconds: 999,
                    ..Default::default()
                };
                let rgb = c.render_dial(t, Some(100), Some(100)).unwrap();
                assert_eq!(rgb.len(), SIDE * SIDE * 3);
                if !lime {
                    for x in [105, 174, 270, 343] {
                        assert!((211..276)
                            .any(|y| rgb[(y * SIDE + x) * 3..(y * SIDE + x + 35) * 3]
                                .iter()
                                .any(|&v| v > 180)));
                    }
                }
                for (i, px) in rgb.as_chunks::<3>().0.iter().enumerate() {
                    if px != &[0, 0, 0] {
                        assert!(
                            (i % SIDE).abs_diff(240).pow(2) + (i / SIDE).abs_diff(240).pow(2)
                                < 240 * 240
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn clock_samples() {
        for lime in [false, true] {
            let rgb = Clock::sample(lime).unwrap();
            assert_eq!(rgb.len(), SIDE * SIDE * 3);
            if let Ok(dir) = std::env::var("LX800_RENDER_DIR") {
                let mut jpeg = Vec::new();
                crate::media::encode(&rgb, 0, &mut jpeg).unwrap();
                std::fs::write(
                    std::path::Path::new(&dir).join(if lime { "lime.jpg" } else { "graphite.jpg" }),
                    jpeg,
                )
                .unwrap();
            }
        }
    }
    #[test]
    fn localized_clock_dates() {
        let mut time = SYSTEMTIME {
            wDayOfWeek: 0,
            wDay: 20,
            wMonth: 12,
            ..Default::default()
        };
        assert_eq!(date_text(&time, false), ("周日", "12月20日".into()));
        assert_eq!(date_text(&time, true), ("SUN", "20 DEC".into()));
        time.wDayOfWeek = 6;
        time.wMonth = 1;
        time.wDay = 2;
        assert_eq!(date_text(&time, false), ("周六", "1月2日".into()));
        assert_eq!(date_text(&time, true), ("SAT", "02 JAN".into()));
    }
}
