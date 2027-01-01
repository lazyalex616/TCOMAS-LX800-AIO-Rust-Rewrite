//! LX800 offline animation container. Wire format reference:
//! https://github.com/12-yuba/lx800ctl/blob/main/bootanim.py
//! The device clocks the animation; the index has no per-frame delay field.
use crate::{device::is_screen_jpeg, i18n::tr};

pub const MAX_FRAMES: usize = 0xfff;
const RECORD: usize = 16;
// The negative end offset occupies a signed 32-bit word shifted by eight.
// Its largest magnitude is 0x80000000. The footer is outside that offset.
const END_LIMIT: usize = 1 << 23;
pub const MAX_BYTES: usize = END_LIMIT + RECORD;

fn words(dst: &mut [u8], values: [u32; 4]) {
    for (field, value) in dst.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *field = value.to_le_bytes();
    }
}

/// Pack already oriented 480×480 JPEGs, in playback order. The source fps
/// determines sampling upstream; changing it alone cannot alter the device clock.
pub fn build(frames: &[Vec<u8>], _fps: u32) -> Result<Vec<u8>, String> {
    let count = frames.len();
    if !(1..=MAX_FRAMES).contains(&count) {
        return Err(tr(
            "开机动画需要 1 至 4095 帧",
            "Boot animation requires 1 to 4095 frames.",
        )
        .into());
    }
    let index = count * RECORD;
    let data_start = RECORD + index + 1;
    let mut end = data_start;
    for (i, frame) in frames.iter().enumerate() {
        if !is_screen_jpeg(frame) {
            return Err(format!(
                "{} {}",
                tr("开机动画帧格式无效", "Invalid boot frame"),
                i + 1
            ));
        }
        // Decimal frame number, ".jpg", NUL, and the JPEG itself.
        end += i.checked_ilog10().unwrap_or(0) as usize + 6 + frame.len();
        if end + RECORD > MAX_BYTES {
            return Err(tr(
                "开机动画超出索引容量，请缩短动画或减少帧数",
                "Boot animation exceeds the index capacity. Shorten it or use fewer frames.",
            )
            .into());
        }
    }
    let mut out = Vec::with_capacity(end + RECORD);
    out.resize(data_start, 0);
    words(
        &mut out[..RECORD],
        [
            ((end + index + count + 1) as u32).wrapping_neg(),
            end as u32,
            index as u32,
            0x1000_0001 | (count as u32) << 16,
        ],
    );
    for (i, frame) in frames.iter().enumerate() {
        let start = out.len() as u32;
        let name = format!("{i}.jpg\0");
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(frame);
        let next = out.len() as u32;
        let entry = (i + 1) * RECORD;
        words(
            &mut out[entry..entry + RECORD],
            [
                (next << 8).wrapping_neg(),
                (start << 8) | 0xff,
                (frame.len() as u32) << 8,
                (name.len() as u32) << 8,
            ],
        );
    }
    debug_assert_eq!(out.len(), end);
    out.resize(end + RECORD - 1, 0);
    out.push(RECORD as u8);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg() -> Vec<u8> {
        let mut frame = Vec::new();
        crate::media::encode(&vec![0; 480 * 480 * 3], 0, &mut frame).unwrap();
        frame
    }

    #[test]
    fn index_and_payload_round_trip() {
        let image = jpeg();
        for n in [1_usize, 11, 101] {
            let frames = vec![image.clone(); n];
            let out = build(&frames, 30).unwrap();
            let field = |pos: usize| u32::from_le_bytes(out[pos..pos + 4].try_into().unwrap());
            let end = out.len() - 16;
            assert_eq!(field(0) as i32, -((end + 17 * n + 1) as i32));
            assert_eq!(field(4) as usize, end);
            assert_eq!(field(8) as usize, 16 * n);
            assert_eq!(field(12), 0x1000_0001 + (n as u32) * 65536);
            let mut p = 17 + n * 16;
            assert_eq!(out[p - 1], 0);
            for (i, frame) in frames.iter().enumerate() {
                let k = 16 * (i + 1);
                let name = format!("{i}.jpg\0");
                assert_eq!(field(k + 4) as usize, p * 256 + 255);
                assert_eq!(field(k + 8) as usize, frame.len() * 256);
                assert_eq!(field(k + 12) as usize, name.len() * 256);
                assert_eq!(&out[p..p + name.len()], name.as_bytes());
                p += name.len();
                assert_eq!(&out[p..p + frame.len()], frame);
                p += frame.len();
                assert_eq!(field(k) as i32, -(p as i32) * 256);
            }
            assert_eq!(p, end);
            assert_eq!(&out[end..end + 15], &[0; 15]);
            assert_eq!(out[end + 15], 16);
        }
    }

    #[test]
    fn invalid_and_oversized_inputs() {
        assert!(build(&[], 30).is_err());
        assert!(build(&[vec![0; 128]], 30).is_err());
        assert!(build(&vec![Vec::new(); MAX_FRAMES + 1], 30).is_err());
        let image = jpeg();
        let count = END_LIMIT / image.len() + 1;
        assert!(count <= MAX_FRAMES);
        assert!(build(&vec![image; count], 30).is_err());
    }
}
