//! LX800 offline content. Prepare on the desktop, hand off the validated
//! LXV, then use the same exclusive HID connection as the live player.
use crate::{
    boot,
    device::{is_screen_jpeg, Device},
    i18n::tr,
    media::{self, Res},
    service, Settings, Shared,
};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Options {
    pub mode: u8,
    pub temp: bool,
    pub level: u8,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            mode: 0,
            temp: false,
            level: service::MIN_LIGHT,
        }
    }
}
impl Options {
    pub fn pack(self) -> u32 {
        u32::from_le_bytes([
            self.mode,
            self.temp as u8,
            self.level.max(service::MIN_LIGHT),
            1,
        ])
    }
    pub fn parse(word: u32) -> Res<Self> {
        let [mode, temp, level, version] = word.to_le_bytes();
        if mode > 2 || temp > 1 || level > 100 || version != 1 {
            return Err("Invalid offline options".into());
        }
        Ok(Self {
            mode,
            temp: temp == 1,
            level: level.max(service::MIN_LIGHT),
        })
    }
}

pub fn apply(opt: Options, source: Option<Settings>, st: &Shared) -> Res<String> {
    let path = std::env::temp_dir().join(format!(
        "LX800-offline-{}-{}.lxv",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(crate::fail)?
            .as_nanos()
    ));
    let upload = source.is_some();
    if let Some(mut cfg) = source {
        if cfg.source.is_clock() {
            if opt.mode != 0 {
                return Err(tr("请先选择开机动画", "Choose a boot animation first.").into());
            }
            media::store_standby(&path)?;
        } else {
            cfg.rotation = 0;
            cfg.overlay = 0;
            media::load(&cfg, opt.mode == 0, Some(&path), |i| {
                if i as usize >= boot::MAX_FRAMES {
                    return Err(tr("请缩短动画", "Shorten the animation.").into());
                }
                if i % 30 == 0 {
                    crate::status(
                        st,
                        false,
                        format!("{} {i}", tr("正在准备帧", "Preparing frame")),
                    )
                }
                Ok(())
            })?;
        }
    }
    let run = (|| {
        if upload {
            prepare(&path, opt.mode)?;
        }
        crate::status(
            st,
            false,
            tr(
                "正在应用脱机设置，完成后恢复服务…",
                "Applying offline display settings…",
            ),
        );
        service::elevate(service::Action::Offline(opt, upload.then(|| path.clone())))?;
        Ok(if upload {
            tr(
                "设备素材已读回校验，脱机设置已发送",
                "Media verified by readback. Offline settings sent.",
            )
        } else {
            tr(
                "已发送脱机设置，未重写素材",
                "Offline settings sent. Media unchanged.",
            )
        }
        .into())
    })();
    if upload {
        let _ = std::fs::remove_file(path);
    }
    run
}
pub fn prepare(path: &Path, mode: u8) -> Res<Vec<u8>> {
    let mut clip = media::Clip::open(path)?;
    if mode > 1 || clip.layer == 15 || clip.count as usize > boot::MAX_FRAMES {
        return Err(tr("脱机素材格式不匹配", "Invalid offline media.").into());
    }
    let mut frames = Vec::new();
    let mut total = 0;
    for _ in 0..clip.count {
        let mut data = Vec::new();
        clip.next(&mut data)?;
        if !is_screen_jpeg(&data) {
            return Err("Invalid 480x480 JPEG".into());
        }
        if clip.angle != 0 && clip.layer == 0 && clip.dial == 0 {
            let rgb = media::decode(&data)?;
            media::encode(&rgb, 360 - clip.angle, &mut data)?;
        }
        if mode == 0 {
            return Ok(data);
        }
        total += data.len();
        if total > boot::MAX_BYTES {
            return Err(tr(
                "动画过大，请缩短或降低帧率",
                "Shorten the animation or reduce its frame rate.",
            )
            .into());
        }
        frames.push(data);
    }
    boot::build(&frames, clip.fps)
}
pub const REPORT: usize = 441;
fn cmd(code: u8, value: u32) -> [u8; REPORT] {
    let mut p = [0; REPORT];
    p[1..5].copy_from_slice(&[code, 1, 0, 0x80]);
    p[5..9].copy_from_slice(&value.to_le_bytes());
    p
}
fn packets(data: &[u8], mode: u8, mut send: impl FnMut(&[u8; REPORT], bool) -> Res<()>) -> Res<()> {
    if data.is_empty()
        || mode > 1
        || data.len()
            > if mode == 0 {
                950 * 1024
            } else {
                boot::MAX_BYTES
            }
    {
        return Err("LX800: invalid payload size".into());
    }
    let mut start = cmd(10, mode.into());
    start[9..13].copy_from_slice(&(data.len() as u32).to_le_bytes());
    send(&start, true)?;
    const BLOCK: usize = 10240;
    for (index, group) in data.chunks(BLOCK).enumerate() {
        let offset = index * BLOCK;
        let mut head = cmd(11, offset as u32);
        head[2] = 1 + group.len().saturating_sub(424).div_ceil(436) as u8;
        head[9..13].copy_from_slice(&(group.len() as u32).to_le_bytes());
        let progress = ((offset + group.len()) * 100 / data.len()).max(1) as u32;
        head[13..17].copy_from_slice(&progress.to_le_bytes());
        let n = group.len().min(424);
        head[17..17 + n].copy_from_slice(&group[..n]);
        send(&head, head[2] == 1)?;
        for (j, part) in group[n..].chunks(436).enumerate() {
            let mut p = [0; REPORT];
            p[1] = 11;
            p[2] = (j + 1) as u8;
            p[5..5 + part.len()].copy_from_slice(part);
            send(&p, j + 2 == head[2] as usize)?;
        }
    }
    Ok(())
}
fn query(d: &Device, p: &[u8; REPORT]) -> Res<[u8; REPORT]> {
    d.control_write(p)?;
    d.control_read(p[1])
}
fn word(p: &[u8; REPORT], offset: usize) -> u32 {
    u32::from_le_bytes(p[offset..offset + 4].try_into().unwrap())
}
// Firmware 78: 0x0C selects the object and 0x0D returns at most 424 bytes
// per single report. Never use 0x0A (begin replacement) for discovery.
fn select(d: &Device, mode: u8) -> Res<usize> {
    let reply = query(d, &cmd(12, mode.into()))?;
    if word(&reply, 5) != u32::from(mode) {
        return Err("LX800: incorrect object".into());
    }
    Ok(word(&reply, 9) as usize)
}
fn read_part(d: &Device, offset: usize, n: usize) -> Res<[u8; REPORT]> {
    let mut req = cmd(13, offset as u32);
    req[9..13].copy_from_slice(&(n as u32).to_le_bytes());
    let r = query(d, &req)?;
    if word(&r, 5) != offset as u32 || word(&r, 9) != n as u32 || word(&r, 13) != 0 {
        return Err(format!("LX800: read {offset} {:02X?}", &r[..17]));
    }
    Ok(r)
}
pub fn inspect() -> Res<String> {
    let d = Device::open()?;
    let id = query(&d, &cmd(0x81, 0))?;
    let probe = word(&query(&d, &cmd(0x82, 0))?, 5) as i32;
    let mut result = format!("orientation={} temp_c_x100={probe} ", id[5]);
    for mode in 0..=1 {
        let len = select(&d, mode)?;
        result.push_str(&format!("type={mode} size={len} "));
        if len > 0 && len < 16 * 1024 * 1024 {
            let mut hash = crc32fast::Hasher::new();
            for pos in (0..len).step_by(424) {
                let n = 424.min(len - pos);
                let r = read_part(&d, pos, n)?;
                hash.update(&r[17..17 + n]);
            }
            result.push_str(&format!("crc32={:08X} ", hash.finalize()));
        }
    }
    Ok(result)
}
fn verify(d: &Device, mode: u8, data: &[u8]) -> Res<bool> {
    if select(d, mode)? != data.len() {
        return Ok(false);
    }
    for (i, part) in data.chunks(424).enumerate() {
        let r = read_part(d, i * 424, part.len())?;
        if &r[17..17 + part.len()] != part {
            return Ok(false);
        }
    }
    Ok(true)
}
fn check_echo(sent: &[u8; REPORT], reply: &[u8; REPORT]) -> Res<()> {
    let end = if sent[1] == 10 { 13 } else { 17 };
    if sent[5..end] != reply[5..end] {
        return Err(format!(
            "LX800 {:02X} mismatch: {:02X?}",
            sent[1],
            &reply[..end]
        ));
    }
    Ok(())
}
pub fn program(opt: Options, data: Option<&[u8]>) -> Res<()> {
    let d = Device::open()?;
    query(&d, &cmd(0x81, 0))?;
    if let Some(blob) = data {
        if !verify(&d, opt.mode, blob)? {
            let mut head = [0; REPORT];
            packets(blob, opt.mode, |p, ack| {
                if p[4] == 128 {
                    head = *p;
                }
                d.control_write(p)?;
                if ack {
                    check_echo(&head, &d.control_read(p[1])?)?;
                }
                Ok(())
            })?;
            std::thread::sleep(Duration::from_millis(350));
            if !verify(&d, opt.mode, blob)? {
                return Err(tr("设备读回内容不一致", "Device readback mismatch").into());
            }
        }
    }
    d.control_write(&cmd(0x18, if opt.temp { 0 } else { 2 }))?;
    std::thread::sleep(Duration::from_millis(50));
    d.control_write(&cmd(0x1e, opt.mode.into()))?;
    std::thread::sleep(Duration::from_millis(50));
    d.brightness(if opt.mode == 2 {
        0
    } else {
        opt.level.max(service::MIN_LIGHT)
    })?;
    std::thread::sleep(Duration::from_millis(650));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packet_roundtrip() {
        for n in [1, 424, 425, 860, 861, 10240, 10241, 972800] {
            let bytes = (0..n).map(|v| v as u8).collect::<Vec<_>>();
            let mut out = vec![];
            let mut end = 0;
            let mut replies = 0;
            packets(&bytes, 0, |p, ack| {
                if p[1] == 10 {
                    assert_eq!(&p[9..13], &(n as u32).to_le_bytes());
                    return Ok(());
                }
                let start = if p[4] == 128 {
                    assert_eq!(
                        out.len(),
                        u32::from_le_bytes(p[5..9].try_into().unwrap()) as usize
                    );
                    end = out.len() + u32::from_le_bytes(p[9..13].try_into().unwrap()) as usize;
                    17
                } else {
                    5
                };
                out.extend_from_slice(&p[start..REPORT.min(start + end - out.len())]);
                assert_eq!(out.len() == end, ack);
                replies += usize::from(ack);
                Ok(())
            })
            .unwrap();
            assert_eq!(out, bytes);
            assert_eq!(replies, bytes.len().div_ceil(10240));
        }
    }
    #[test]
    fn standby_and_boot_exports() {
        let p = std::env::temp_dir().join(format!("LumaArc-standby-{}.lxv", std::process::id()));
        media::store_standby(&p).unwrap();
        let jpg = prepare(&p, 0).unwrap();
        let animation = prepare(&p, 1).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(media::decode(&jpg).unwrap().len(), 480 * 480 * 3);
        assert_eq!(animation, boot::build(&[jpg], 1).unwrap());
        assert_eq!(
            Options::parse(Options::default().pack()).unwrap(),
            Options::default()
        );
    }
    #[test]
    fn invalid_responses() {
        for code in [10, 11] {
            let head = cmd(code, 0);
            let mut reply = head;
            assert!(check_echo(&head, &reply).is_ok());
            let pos = if code == 10 { 9 } else { 13 };
            reply[pos..pos + 4].fill(255);
            assert!(check_echo(&head, &reply).is_err());
        }
    }
    #[test]
    fn interruption() {
        let mut count = 0;
        assert!(packets(&vec![1; 20000], 0, |p, ack| {
            count += 1;
            if ack && p[1] == 11 {
                Err("no ACK".into())
            } else {
                Ok(())
            }
        })
        .is_err());
        assert_eq!(count, 25);
        assert!(Options::parse(0).is_err());
        assert!(packets(&[0; 4], 2, |_, _| unreachable!()).is_err());
    }
}
