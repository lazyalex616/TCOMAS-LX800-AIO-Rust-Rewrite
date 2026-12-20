//! A circular 480 px dial. Call render once per second from the display worker.
//! The only persistent state is a CPU time sample and the last valid reading.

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
const SIDE: usize = 480;
const SEA: u32 = 0x43ebcb;
const BLUE: u32 = 0x72baff;
const WHITE: u32 = 0xeaf8ff;
const MUTED: u32 = 0x9cb8c6;

#[derive(Default)]
pub struct Clock {
    counters: crate::overlay::Counters,
}
impl Clock {
    pub fn new() -> Self {
        let mut c = Self::default();
        c.counters.basics();
        c
    }
    pub fn render(&mut self) -> Result<Vec<u8>, String> {
        let mut t = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut t) };
        let (cpu, ram) = self.counters.basics();
        render_dial(t, cpu, ram)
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
fn render_dial(t: SYSTEMTIME, cpu: Option<u32>, ram: Option<u32>) -> Result<Vec<u8>, String> {
    let english = crate::i18n::is_en();
    let (day, date) = date_text(&t, english);
    let mut face = Surface::new()?;
    let pixels = face.pixels();
    backdrop(pixels);
    let point = |n: u16, r: f32| {
        let (s, c) = (n as f32 * TAU / 120.).sin_cos();
        (239.5 + r * s, 239.5 - r * c)
    };
    for i in 0..60 {
        let (r, width, color) = if i % 15 == 0 {
            (205., 4., 0xbfdde8)
        } else if i % 5 == 0 {
            (209., 3., 0x658c9e)
        } else {
            (218., 2., 0x385569)
        };
        line(pixels, point(2 * i, r), point(2 * i, 224.), width, color);
    }
    let elapsed = t.wSecond * 2;
    for s in 0..120 {
        let color = if s < elapsed { SEA } else { 0x162e39 };
        line(pixels, point(s, 231.), point(s + 1, 231.), 3., color);
        line(pixels, point(s, 198.), point(s + 1, 198.), 1., 0x1b3443);
    }
    let tip = point(elapsed, 231.);
    line(pixels, tip, tip, 10., SEA);
    line(pixels, tip, tip, 4., WHITE);
    for y in [178., 217.] {
        line(pixels, (239.5, y), (239.5, y), 14., SEA);
    }
    line(pixels, (224.5, 102.), (224.5, 102.), 5., SEA);
    line(pixels, (239.5, 280.), (239.5, 369.), 1., 0x294052);

    for (x, value, accent) in [(161., cpu, SEA), (318., ram, BLUE)] {
        let left = x - 51.;
        line(pixels, (left, 364.), (left + 102., 364.), 6., 0x223746);
        if let Some(v) = value.filter(|&n| n > 0) {
            line(
                pixels,
                (left, 364.),
                (left + 1.02 * v as f32, 364.),
                6.,
                accent,
            );
        }
    }

    let size = if english { 28 } else { 24 };
    face.text(173, 111, size, 500, MUTED, day)?;
    face.text(291, 111, size, 500, WHITE, &date)?;
    let hm = format!("{:02}{:02}", t.wHour, t.wMinute);
    for (x, digit) in [112, 187, 293, 368].into_iter().zip(hm.as_bytes()) {
        face.text(x, 246, 142, 600, WHITE, &(*digit as char).to_string())?;
    }
    for (x, label, value, accent) in [(161, "CPU", cpu, SEA), (318, "RAM", ram, BLUE)] {
        face.text(x, 296, 22, 600, accent, label)?;
        let v = value
            .map(|n| format!("{n}%"))
            .unwrap_or_else(|| "--%".into());
        face.text(x, 344, 49, 500, WHITE, &v)?;
    }
    face.into_rgb()
}

fn backdrop(buf: &mut [u32]) {
    for (j, row) in buf.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
        let y = j as f32 - 239.5;
        for (i, pixel) in row.iter_mut().enumerate() {
            let x = i as f32 - 239.5;
            let r2 = x * x + y * y;
            let light = (1. - (x * x + (y + 122.).powi(2)) / 110000.).max(0.);
            let mut c = 0x060d16
                + (((light * 7.) as u32) << 16)
                + (((light * 18.) as u32) << 8)
                + (light * 21.) as u32;
            if r2 > 238.5 * 238.5 {
                c = 0x020509;
            }
            *pixel = c;
        }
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
                if value.is_ascii() {
                    windows_sys::w!("Bahnschrift")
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

    fn into_rgb(mut self) -> Result<Vec<u8>, String> {
        // SAFETY: flush before accessing the DIB memory after text drawing.
        if unsafe { GdiFlush() } == 0 {
            return Err(tr("无法完成时钟绘制", "Could not finish drawing the clock.").into());
        }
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
