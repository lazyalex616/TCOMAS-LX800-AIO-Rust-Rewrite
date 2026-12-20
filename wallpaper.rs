//! Rust + FFmpeg. Build with rustc -O --edition=2021 wallpaper.rs then run wallpaper.exe.
use std::{
    f32::consts::TAU,
    io::Write,
    process::{Command, Stdio},
};
type C = [f32; 3];
fn color(h: u32) -> C {
    [16, 8, 0].map(|i| ((h >> i) & 255u32) as f32)
}
fn sat(x: f32) -> f32 {
    x.clamp(0., 1.)
}
fn mix(a: C, b: C, v: f32) -> C {
    let k = sat(v);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}
fn add(a: C, b: C, v: f32) -> C {
    std::array::from_fn(|i| a[i] + b[i] * v)
}
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let s = sat((x - a) / (b - a));
    s * s * (3. - 2. * s)
}
fn glow(x: f32, r: f32) -> f32 {
    (-((x / r) * (x / r))).exp()
}
fn hash(i: i32, j: i32) -> f32 {
    let mut k = (i as u32).wrapping_mul(0xcef1935d) ^ (j as u32).wrapping_mul(0x6a5d39e1);
    k = (k ^ (k >> 16)).wrapping_mul(0x7feb352d);
    k = (k ^ (k >> 15)).wrapping_mul(0x846ca68b);
    (k ^ (k >> 16)) as f32 / 4294967296.
}
fn noise(u: f32, v: f32) -> f32 {
    let i = u.floor() as i32;
    let j = v.floor() as i32;
    let x = smooth(0., 1., u - i as f32);
    let y = smooth(0., 1., v - j as f32);
    let row = |b| (1. - x) * hash(i, b) + x * hash(i + 1, b);
    (1. - y) * row(j) + y * row(j + 1)
}
fn waves(x: f32, y: f32, t: f32) -> C {
    let u = x - 0.5;
    let v = y - 0.5;
    let r = u + 0.2 * v + 0.045 * t.cos();
    let h = v + 0.50 * u + 0.07 * (4.2 * r + t).sin() - 0.025 * (6. * v - 2. * t).sin();
    let mut c = mix(color(0x135486), color(0x59dacb), 1.1 + 1.35 * h);
    c = mix(
        c,
        color(0xe8fff0),
        glow(r + 0.28, 0.29) * glow(h + 0.3, 0.26),
    );
    let bands = [
        (-0.26, 0.125, 4.1, 1.2, 0xfff5b1, 0xfd8f95, 0xda4d99),
        (-0.15, 0.148, 5.2, 3.5, 0xffdae9, 0xc9a9fe, 0x795eed),
        (-0.025, 0.12, 6.4, 3.8, 0xe0f8ff, 0x839ffd, 0x2036a4),
        (0.08, 0.115, 5.2, 0.7, 0x79f1f5, 0x2692e4, 0x3340aa),
        (0.22, 0.095, 5.8, 0.6, 0x3186e2, 0x4734bc, 0x172967),
        (0.31, 0.115, 5., 3.7, 0x987cff, 0x5f4bdc, 0x10205c),
    ];
    for (i, (base, a, f, p, lo, mid, hi)) in bands.into_iter().enumerate() {
        let d =
            h - base - a * (f * r + p + 0.6 * (t + p).sin()).sin() - 0.028 * (r * 9. + p - t).sin();
        let mut band = mix(
            color(lo),
            color(mid),
            smooth(-0.015, 0.16, d + 0.06 * (r * 5. + p + t).cos()),
        );
        band = mix(
            band,
            color(hi),
            smooth(0.05, 0.32, d + 0.08 * (r * 4. + p - t).cos()),
        );
        band = add(band, [20., 25., 36.], glow(d, 0.012));
        c = mix(c, color(hi), 0.28 * glow(d, 0.048));
        let width = 0.002 + 0.012 * (i as f32 * 1.7 + 3. * r + t).sin().abs().powi(4);
        c = mix(c, band, smooth(-width, width, d));
    }
    c
}
fn landscape(x: f32, y0: f32, t: f32, night: bool) -> C {
    let u = x - 0.5;
    let lake = if night { 0.751 } else { 0.632 };
    let depth = (y0 - lake).max(0.);
    let wave = |a: f32, b: f32| noise(x * a + t.cos(), y0 * b + t.sin());
    let ripple = if depth > 0. {
        (wave(11., 225.) - 0.5) * 0.032 + (wave(38., 401.) - 0.5) * 0.013
    } else {
        0.
    };
    let y = if depth > 0. {
        lake - depth * 1.45 + ripple
    } else {
        y0
    };
    let sy = 0.452 + 0.028 * t.cos();
    let halo = (u * u + (y - sy).powi(2)).sqrt();
    let mut c;
    if night {
        c = mix(color(0x060d2a), color(0x313d84), smooth(0.05, 0.72, y));
        c = mix(
            c,
            color(0xff969c),
            0.62 * glow(y - 0.68, 0.12) * glow(x - 0.8, 0.45),
        );
        let base = x + 0.16 * (y - 0.32) + 0.025 * t.cos();
        for i in 0..3 {
            let p = i as f32;
            let a = base + 0.022 * (14. * base + p + t).cos();
            let d = 0.30
                + 0.114 * p
                + 0.13 * (5.9 * a + p * 1.7 + 0.53 * t.sin()).sin()
                + 0.045 * (14. * a - t).sin()
                + 0.015 * (34. * a + p + t).sin()
                - y;
            let fibers =
                0.5 + 0.31 * noise(a * 132., p + 0.6 * t.cos()) + 0.3 * noise(a * 36., t.sin() + p);
            let intensity =
                glow(d, 0.18) * smooth(-0.035, 0.031, d) * fibers + 0.35 * glow(d, 0.05);
            let hue = mix(color(0x25fdb7), color(0x9a4af7), smooth(0.005, 0.22, d));
            c = add(
                c,
                hue,
                intensity * (0.2 + 0.54 * glow(x - 0.21 - 0.18 * p, 0.33)),
            );
        }
        let xi = (x * 480.) as i32;
        let yi = (y * 480.) as i32;
        let seed = hash(xi, yi);
        if seed > 0.996 {
            c = add(
                c,
                color(0xd9faff),
                0.1 + 0.65 * (0.5 + 0.5 * (t + seed * 9500.).sin()),
            );
        }
    } else {
        c = mix(color(0x7064ae), color(0xff9d99), smooth(-0.05, 0.5, y));
        c = mix(c, color(0xffd885), smooth(0.23, 0.605, y));
        c = add(c, [58., 68., 26.], glow(halo, 0.29));
        let haze = noise(4. * x + 0.45 * t.sin(), 34. * y + 0.3 * t.cos()) * noise(x * 8., y * 90.);
        c = mix(c, color(0xffdbbb), 0.44 * haze * glow(y - 0.29, 0.14));
        c = add(c, [60., 44., 63.], glow(halo, 0.133));
        c = mix(c, color(0xfffee2), smooth(0.088, 0.081, halo));
    }
    for j in 0..5 {
        let k = j as f32;
        let n = |f: f32| noise(x * f + 38. * k, 9. + k) - 0.5;
        let ridge = if night {
            n(6.) * 0.205 + n(14.) * 0.083 + n(39.) * 0.038 + n(118.) * 0.016 + n(286.) * 0.007
        } else {
            0.033 * (x * 11. + k * 2.).sin() + n(6.) * 0.059 + n(20.) * 0.015 + n(84.) * 0.003
        };
        let d =
            y - (lake - 0.112 + 0.034 * k + ridge - (if night { 0.38 } else { 0.29 }) * u.abs());
        let mut ink = if night {
            mix(color(0x5a689f), color(0x061327), k / 3.6)
        } else {
            mix(color(0xf99e88), color(0x583762), k / 4.)
        };
        if night {
            ink = add(
                ink,
                color(0x7bade9),
                0.38 * (1. - k / 4.) * glow(d, 0.037) * smooth(-0.5, 0.3, n(27.)),
            );
        } else {
            ink = mix(ink, color(0xffc68a), 0.61 * glow(u, 0.182));
        }
        let soft = 0.002 + 0.0007 * (4. - k);
        c = mix(c, ink, smooth(-soft, soft, d));
    }
    if depth > 0. {
        c = mix(
            c,
            if night {
                color(0x061331)
            } else {
                color(0x955080)
            },
            0.24 + depth,
        );
        if !night {
            c = add(
                c,
                [130., 105., 73.],
                glow(u + ripple, 0.034 + depth * 0.24) * sat(0.75 + ripple * 75.),
            );
        }
    }
    c
}
fn frame(mode: usize, index: usize) -> Vec<u8> {
    let t = TAU * index as f32 / 160.;
    let mut out = Vec::with_capacity(480 * 480 * 3);
    for j in 0..480 {
        for i in 0..480 {
            let x = (i as f32 + 0.5) / 480.;
            let y = (j as f32 + 0.5) / 480.;
            let c = if mode == 0 {
                waves(x, y, t)
            } else {
                landscape(x, y, t, mode == 1)
            };
            let shade = 1. - 0.46 * smooth(0.27, 0.51, (y - 0.5).abs()) - 0.16 * (x - 0.5).powi(2);
            let grain = hash(i, j) * 2. - 0.5;
            out.extend(c.map(|v| (v * shade + grain) as u8));
        }
    }
    out
}
fn main() {
    let shots = std::env::args().any(|s| s == "--preview");
    for (mode, name) in ["流光海岸", "极夜山岚", "晨曦微澜"].iter().enumerate() {
        let cmd = |args: &[&str]| {
            Command::new("ffmpeg")
                .args([
                    "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "480x480",
                    "-r", "20", "-i", "-",
                ])
                .args(args)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut thumb = cmd(&[
            "-frames:v",
            "1",
            "-vf",
            "scale=120:120:flags=lanczos",
            "-q:v",
            "2",
            "-pix_fmt",
            "yuvj420p",
            &format!("{name}.jpg"),
        ]);
        let poster = frame(mode, 40);
        thumb.stdin.take().unwrap().write_all(&poster).unwrap();
        assert!(thumb.wait().unwrap().success());
        if shots {
            let mut still = cmd(&["-frames:v", "1", &format!("{name}.png")]);
            still.stdin.take().unwrap().write_all(&poster).unwrap();
            assert!(still.wait().unwrap().success());
            continue;
        }
        let mut video = cmd(&[
            "-an",
            "-c:v",
            "libx264",
            "-threads",
            "4",
            "-preset",
            "fast",
            "-crf",
            "15",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            &format!("{name}.mp4"),
        ]);
        for start in (0..160).step_by(8) {
            let batch: Vec<_> = (start..start + 8)
                .map(|i| std::thread::spawn(move || frame(mode, i)))
                .collect();
            for job in batch {
                video
                    .stdin
                    .as_mut()
                    .unwrap()
                    .write_all(&job.join().unwrap())
                    .unwrap();
            }
        }
        assert!(video.wait().unwrap().success());
    }
}
