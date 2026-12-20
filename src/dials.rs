//! Offline vector clock overlays for the twelve legacy round faces.
//! All coordinates are for an upright 480x480 RGB24 frame, before rotation.
use crate::i18n::tr;
use std::{f32::consts::TAU, path::Path};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

const FACES: [&str; 12] = [
    "01 地球",
    "02 数据框",
    "03 草地",
    "04 彩色圆环",
    "05 海湾",
    "06 白色圆盘",
    "07 地平线",
    "08 半圆仪表",
    "表盘 01 黑色极简",
    "表盘 02 罗马数字",
    "表盘 03 石墨数字",
    "表盘 04 白色品牌纹",
];
pub fn identify(path: &Path) -> Option<u32> {
    let stem = path.file_stem()?.to_str()?;
    FACES.iter().position(|&s| s == stem).map(|n| n as u32 + 1)
}
const WHITE: u32 = 0xfafcff;
const INK: u32 = 0x172033;
const RED: u32 = 0xf54355;
const AQUA: u32 = 0x53efd0;
type Point = (f32, f32);
const C: Point = (239.5, 239.5);
fn polar(turn: f32, r: f32) -> Point {
    let (s, c) = (turn * TAU).sin_cos();
    (C.0 + r * s, C.1 - r * c)
}

struct Paint<'a>(&'a mut [u8]);
impl Paint<'_> {
    fn line(&mut self, (x, y): Point, (u, v): Point, w: f32, rgb: u32) {
        let (dx, dy) = (u - x, v - y);
        let inv = 1.0 / (dx * dx + dy * dy).max(0.0001);
        let radius = (w + 1.) * 0.5;
        let color = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8];
        for row in ((y.min(v) - radius) as usize)..=((y.max(v) + radius) as usize).min(479) {
            for col in ((x.min(u) - radius) as usize)..=((x.max(u) + radius) as usize).min(479) {
                let (a, b) = (col as f32 - x, row as f32 - y);
                let p = ((a * dx + b * dy) * inv).clamp(0., 1.);
                let d2 = (a - p * dx).powi(2) + (b - p * dy).powi(2);
                if d2 >= radius * radius {
                    continue;
                }
                let alpha = ((radius - d2.sqrt()).min(1.) * 255.) as u16;
                let offset = (row * 480 + col) * 3;
                for (c, src) in self.0[offset..offset + 3].iter_mut().zip(color) {
                    *c = ((u16::from(*c) * (255 - alpha) + u16::from(src) * alpha + 127) / 255)
                        as u8;
                }
            }
        }
    }

    // Compact seven-segment lettering also works in Windows Session 0.
    fn digits(&mut self, text: &str, cx: f32, cy: f32, h: f32, color: u32) {
        const GLYPH: [u8; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];
        const STROKES: [(f32, f32, f32, f32); 7] = [
            (0., 0., 0.5, 0.),
            (0.5, 0., 0.5, 0.5),
            (0.5, 0.5, 0.5, 1.),
            (0., 1., 0.5, 1.),
            (0., 0.5, 0., 1.),
            (0., 0., 0., 0.5),
            (0., 0.5, 0.5, 0.5),
        ];
        let advance=|b:u8|match b{b':'=>0.30,b'-'=>0.48,_=>0.74}*h;
        let mut x = cx - text.bytes().map(advance).sum::<f32>() / 2.;
        for b in text.bytes() {
            let step = advance(b);
            let mid = x + step * 0.5;
            x += step;
            let stroke = (h * 0.096).max(1.6);
            if b == b':' {
                for y in [cy - h * 0.22, cy + h * 0.22] {
                    self.line((mid, y), (mid, y), stroke * 1.4, color);
                }
            } else if b == b'-' {
                self.line((mid - h * 0.12, cy), (mid + h * 0.12, cy), stroke, color);
            } else if b.is_ascii_digit() {
                let mask = GLYPH[(b - b'0') as usize];
                let at = |a: f32, b: f32| (mid + h * (a - 0.25), cy + h * (b - 0.5));
                for (n, (x0, y0, x1, y1)) in STROKES.iter().copied().enumerate() {
                    if mask & (1 << n) != 0 {
                        self.line(at(x0, y0), at(x1, y1), stroke, color);
                    }
                }
            }
        }
    }
    fn light(&mut self, s: &str, x: f32, y: f32, h: f32) {
        self.digits(s, x + 1.5, y + 2., h, INK);
        self.digits(s, x, y, h, WHITE);
    }
    fn hands(&mut self, index: u32, t: &SYSTEMTIME) {
        let primary = if matches!(index, 4 | 6 | 10 | 12) {
            INK
        } else {
            WHITE
        };
        let seconds = t.wSecond as f32 / 60.;
        let minutes = (t.wMinute as f32 + seconds) / 60.;
        let hours = (t.wHour as f32 + minutes) / 12.;
        if index == 7 {
            for tick in 0..60 {
                let a = tick as f32 / 60.;
                let major = tick % 5 == 0;
                self.line(
                    polar(a, if major { 197. } else { 216. }),
                    polar(a, 222.),
                    if major { 6. } else { 2. },
                    WHITE,
                );
            }
        }
        let color = if index == 4 { 0x6c29bc } else { primary };
        for (angle, length, width, tail, tint) in [
            (hours, 114., 13., 13., color),
            (
                minutes,
                175.,
                8.,
                15.,
                if index == 4 { 0x1675c9 } else { color },
            ),
            (seconds, 202., 2.8, 32., RED),
        ] {
            let a = polar(angle, -tail);
            let b = polar(angle, length);
            if primary == WHITE {
                self.line(a, b, width + 2.5, INK);
            }
            self.line(a, b, width, tint);
        }
        self.line(C, C, 19., primary);
        self.line(C, C, 10., RED);
    }
}
fn draw(index: u32, rgb: &mut [u8], t: &SYSTEMTIME) -> Result<(), String> {
    if rgb.len() != 480 * 480 * 3 {
        return Err(tr(
            "时钟需要 480 × 480 RGB24 画面",
            "The clock requires a 480 × 480 RGB24 frame.",
        )
        .into());
    }
    let mut p = Paint(rgb);
    let h = t.wHour;
    let m = t.wMinute;
    let s = t.wSecond;
    let mm = t.wMonth;
    let dd = t.wDay;
    match index {
        1 => p.light(&format!("{h:02}:{m:02}:{s:02}"), 240., 105., 33.),
        2 => {
            p.digits(&format!("{mm:02}-{dd:02}"), 240., 99., 26., AQUA);
            p.digits(&format!("{h:02}:{m:02}:{s:02}"), 240., 240., 69., WHITE);
        }
        3 => {
            p.light(&format!("{h:02}:{m:02}"), 240., 224., 93.);
            p.light(&format!("{mm:02}-{dd:02}"), 240., 314., 26.);
        }
        5 => {
            p.light(&format!("{h:02}"), 184., 229., 70.);
            p.light(&format!("{m:02}"), 301., 315., 70.);
            p.light(&format!("{mm:02}-{dd:02}"), 240., 386., 20.);
        }
        8 => {
            p.digits(&format!("{h:02}:{m:02}"), 240., 131., 73., INK);
            p.digits(
                &format!("{:04}-{mm:02}-{dd:02}", t.wYear),
                240.,
                198.,
                20.,
                0x605864,
            );
            for (x, y, value) in [(118., 305., mm), (322., 305., dd), (240., 399., s)] {
                p.digits(&format!("{value:02}"), x, y, 24., 0x574157);
            }
        }
        4 | 6 | 7 | 9..=12 => {
            if index == 6 {
                for (x, y, value) in [(134., 249., mm), (342., 249., dd), (240., 356., s)] {
                    p.digits(&format!("{value:02}"), x, y, 25., 0x483350);
                }
            }
            p.hands(index, t);
        }
        _ => return Err(tr("无法识别该旧版表盘", "Unrecognized legacy clock face.").into()),
    }
    Ok(())
}

pub fn apply(index: u32, rgb: &mut [u8]) -> Result<(), String> {
    let mut now = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut now) };
    draw(index, rgb, &now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_clock_faces_advance() {
        let mut t = SYSTEMTIME {
            wHour: 10,
            wMinute: 9,
            wSecond: 32,
            wDay: 18,
            wMonth: 11,
            wYear: 2026,
            ..Default::default()
        };
        for (i, name) in FACES.iter().enumerate() {
            let index = identify(Path::new(&format!("{name}.png"))).unwrap();
            assert_eq!(index, i as u32 + 1);
            let mut bg = vec![127; 480 * 480 * 3];
            let mut later = bg.clone();
            draw(index, &mut bg, &t).unwrap();
            t.wMinute += 1;
            draw(index, &mut later, &t).unwrap();
            assert_ne!(bg, later);
        }
        assert_eq!(identify(Path::new("01 红瞳.gif")), None);
        assert!(apply(0, &mut [0u8; 3]).is_err());
    }
}
