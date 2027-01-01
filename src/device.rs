//! Windows transport for the TCOMAS LX800 live LCD.
//! Wire format reference: https://github.com/12-yuba/lx800ctl/blob/main/lx800ctl.py
//! Uses only the identification request and volatile image reports.

use crate::i18n::tr;
use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    core::GUID,
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_ListW,
                CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_PropertyW,
                CM_Get_Parent, CM_Locate_DevNodeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                CR_BUFFER_SMALL, CR_SUCCESS, MAX_DEVICE_ID_LEN,
            },
            HumanInterfaceDevice::{
                HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData,
                HidD_GetProductString, HidP_GetCaps, HIDD_ATTRIBUTES, HIDP_CAPS,
                HIDP_STATUS_SUCCESS,
            },
            Properties::{
                DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_InstanceId,
                DEVPROP_TYPE_STRING,
            },
        },
        Foundation::{ERROR_IO_PENDING, WAIT_TIMEOUT},
        Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAG_OVERLAPPED},
        System::{
            Threading::CreateEventW,
            IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        },
    },
};

const HID_OUT: usize = 1025;
const HEADER: usize = 5;
const SLICE: usize = HID_OUT - HEADER;
const CONTROL: usize = 441;
const MODEL: &str = "TCOMAS LX800";

fn interfaces() -> Result<[OsString; 2], String> {
    let mut guid = GUID::default();
    // SAFETY: HID GUID is returned by value into writable local storage.
    unsafe { HidD_GetHidGuid(&mut guid) };
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    for _ in 0..3 {
        let mut size = 0;
        // SAFETY: null device ID requests all present HID interfaces.
        let rc = unsafe { CM_Get_Device_Interface_List_SizeW(&mut size, &guid, null(), flags) };
        if rc != CR_SUCCESS || size == 0 {
            return Err(format!(
                "{} ({rc:#x})",
                tr("无法枚举 HID 接口", "Could not enumerate HID interfaces")
            ));
        }
        let mut list = vec![0u16; size as usize];
        // SAFETY: size is the number of writable UTF-16 code units, including terminators.
        let rc =
            unsafe { CM_Get_Device_Interface_ListW(&guid, null(), list.as_mut_ptr(), size, flags) };
        if rc == CR_BUFFER_SMALL {
            continue;
        }
        if rc != CR_SUCCESS {
            return Err(format!(
                "{} ({rc:#x})",
                tr(
                    "无法读取 HID 接口列表",
                    "Could not read the list of HID interfaces"
                )
            ));
        }
        let mut pair = [None, None];
        for path in list.split(|&x| x == 0).take_while(|p| !p.is_empty()) {
            let path = OsString::from_wide(path);
            let lower = path.to_string_lossy().to_ascii_lowercase();
            let index = match lower.split('#').nth(1) {
                Some("vid_1a2c&pid_151d&mi_00") => 0,
                Some("vid_1a2c&pid_151d&mi_01") => 1,
                _ => continue,
            };
            if pair[index].replace(path).is_some() {
                return Err(tr(
                    "检测到多套 LX800 接口，请仅连接一块目标屏幕",
                    "Multiple LX800 displays detected. Connect only the display you want to use.",
                )
                .into());
            }
        }
        return match pair {
            [Some(ctrl), Some(video)] => Ok([ctrl, video]),
            _ => Err(tr(
                "未找到完整的 LX800 设备 (1A2C:151D，MI_00 + MI_01)",
                "Could not find both LX800 interfaces (1A2C:151D, MI_00 + MI_01).",
            )
            .into()),
        };
    }
    Err(tr(
        "HID 设备列表正在变化，请稍后重试",
        "The HID device list is changing. Try again shortly.",
    )
    .into())
}

fn pnp_string(buf: &[u16], kind: u32, bytes: u32) -> Option<&[u16]> {
    if kind != DEVPROP_TYPE_STRING || !bytes.is_multiple_of(2) {
        return None;
    }
    let (&end, text) = buf.get(..bytes as usize / 2)?.split_last()?;
    (end == 0 && !text.is_empty() && !text.contains(&0)).then_some(text)
}

// Follow this exact HID interface to its USB parent. Windows already read
// the product string during enumeration. Asking the controller for it again
// after idle can block for five seconds and fail with ERROR_OPERATION_ABORTED.
fn bus_name(path: &OsStr) -> Option<String> {
    let path: Vec<u16> = path.encode_wide().chain([0]).collect();
    let mut id = [0u16; MAX_DEVICE_ID_LEN as usize];
    let mut name = [0u16; 256];
    let (mut hid, mut usb, mut kind) = (0, 0, 0);
    let mut bytes = size_of_val(&id) as u32;
    // SAFETY: paths are NUL-terminated, device nodes are transient integer
    // handles, and all property buffers stay live with explicit byte lengths.
    unsafe {
        if CM_Get_Device_Interface_PropertyW(
            path.as_ptr(),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            id.as_mut_ptr().cast(),
            &mut bytes,
            0,
        ) != CR_SUCCESS
        {
            return None;
        }
        pnp_string(&id, kind, bytes)?;
        bytes = size_of_val(&name) as u32;
        if CM_Locate_DevNodeW(&mut hid, id.as_ptr(), 0) != CR_SUCCESS
            || CM_Get_Parent(&mut usb, hid, 0) != CR_SUCCESS
            || CM_Get_DevNode_PropertyW(
                usb,
                &DEVPKEY_Device_BusReportedDeviceDesc,
                &mut kind,
                name.as_mut_ptr().cast(),
                &mut bytes,
                0,
            ) != CR_SUCCESS
        {
            return None;
        }
    }
    String::from_utf16(pnp_string(&name, kind, bytes)?).ok()
}

fn product_name(file: &File, path: &OsStr) -> Result<String, String> {
    if let Some(model) = bus_name(path) {
        return Ok(model);
    }
    let mut name = [0u16; 126];
    // SAFETY: the open handle and fixed UTF-16 output buffer outlive the call.
    if !unsafe {
        HidD_GetProductString(
            file.as_raw_handle(),
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
        )
    } {
        return Err(format!(
            "{} {}",
            tr(
                "无法读取 USB 产品名称。",
                "Could not read the USB product name."
            ),
            io::Error::last_os_error()
        ));
    }
    let end = name.iter().position(|&n| n == 0).unwrap_or(name.len());
    Ok(String::from_utf16_lossy(&name[..end]))
}

fn verify(file: &File, path: &OsStr, index: usize) -> Result<u16, String> {
    let h = file.as_raw_handle();
    let mut id = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    let mut data = 0;
    let mut caps = HIDP_CAPS::default();
    // SAFETY: the file remains open, all output buffers are correctly sized and the
    // preparsed descriptor allocation is freed exactly once, including on parse failure.
    unsafe {
        if !HidD_GetAttributes(h, &mut id)
            || (id.VendorID, id.ProductID) != (0x1A2C, 0x151D)
            || !HidD_GetPreparsedData(h, &mut data)
        {
            return Err(format!(
                "{} MI_0{index}",
                tr("无法确认 LX800 接口", "Could not verify LX800 interface")
            ));
        }
        let status = HidP_GetCaps(data, &mut caps);
        HidD_FreePreparsedData(data);
        if status != HIDP_STATUS_SUCCESS {
            return Err(tr(
                "无法解析 HID 报文描述符",
                "Could not read the HID report descriptor.",
            )
            .into());
        }
    }
    let name = product_name(file, path).map_err(|e| format!("MI_0{index} {e}"))?;
    let lengths = (caps.InputReportByteLength, caps.OutputReportByteLength);
    if !name.trim().eq_ignore_ascii_case(MODEL)
        || (caps.UsagePage, caps.Usage, caps.FeatureReportByteLength) != (0xff06, 1, 0)
        || lengths != [(441, 441), (17, 1025)][index]
    {
        return Err(if crate::i18n::is_en() {
            format!("MI_0{index} failed LX800 validation. Device {name:?}, HID report lengths {lengths:?}.")
        } else {
            format!("MI_0{index} 未通过 LX800 校验，设备名 {name:?}，HID 长度 {lengths:?}")
        });
    }
    Ok(id.VersionNumber)
}

fn pair(exclusive: bool) -> Result<([File; 2], u16), String> {
    let [a, b] = interfaces()?;
    let mut opts = OpenOptions::new();
    if exclusive {
        opts.read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED);
    } else {
        opts.access_mode(0);
    }
    let open = |path| {
        opts.open(path)
            .map_err(|e| format!("{} {e}", tr("无法打开 LX800，请检查连接并退出占用屏幕的软件。","Could not open the LX800. Check the connection and close any other software using the display.")))
    };
    let files = [open(&a)?, open(&b)?];
    let version = verify(&files[0], &a, 0)?;
    if version != verify(&files[1], &b, 1)? {
        return Err(tr(
            "两个 LX800 接口的设备版本不一致",
            "The two LX800 interfaces report different device revisions.",
        )
        .into());
    }
    Ok((files, version))
}

/// Only opens access-mode-zero descriptor handles. Never sends a HID output report.
pub fn probe() -> Result<String, String> {
    let (_, version) = pair(false)?;
    Ok(format!(
        "{MODEL}  ·  1A2C:151D  ·  REV_{version:04X}  ·  MI_00 441/441  ·  MI_01 17/1025"
    ))
}

// App budget, not a claim about the controller's maximum frame size.
const MAX_FRAME: usize = 255 * SLICE;

// Sanity check our own encoder output, not a JPEG decoder. Never forward arbitrary
// uploaded JPEG files directly: decode, resize, and encode them in the renderer.
pub(crate) fn is_screen_jpeg(frame: &[u8]) -> bool {
    if frame.len() > MAX_FRAME
        || !frame.starts_with(&[0xff, 0xd8])
        || !frame.ends_with(&[0xff, 0xd9])
    {
        return false;
    }
    let mut rest = &frame[2..frame.len() - 2];
    let mut baseline = false;
    while let [0xff, marker, hi, lo, ..] = rest {
        let length = u16::from_be_bytes([*hi, *lo]) as usize;
        if length < 2 || length + 2 > rest.len() {
            return false;
        }
        let section = &rest[4..2 + length];
        rest = &rest[2 + length..];
        match marker {
            0xc0 if !baseline
                && section.len() == 15
                && section.starts_with(&[8, 1, 224, 1, 224, 3]) =>
            {
                baseline = true
            }
            0xda => return baseline && section.len() == 10 && section[0] == 3 && !rest.is_empty(),
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => (),
            _ => return false,
        }
    }
    false
}

// Reuse one fixed-size HID report. The first sequence field gives the chunk
// count. The remaining sequence fields increase from 1 through count - 1.
fn packetize(
    frame: &[u8],
    mut output: impl FnMut(&[u8; HID_OUT]) -> Result<(), String>,
) -> Result<(), String> {
    if frame.is_empty() || frame.len() > MAX_FRAME {
        return Err(tr(
            "LX800 帧大小超出范围",
            "The frame size is outside the supported LX800 range.",
        )
        .into());
    }
    let mut report = [0u8; HID_OUT];
    let fragments = frame.chunks(SLICE);
    let total = fragments.len() as u16;
    report[1] = 8;
    for (index, bytes) in fragments.enumerate() {
        let sequence = if index == 0 { total } else { index as u16 };
        report[2..4].copy_from_slice(&sequence.to_le_bytes());
        report[4] = if index == 0 { 0x80 } else { 0 };
        let end = HEADER + bytes.len();
        report[HEADER..end].copy_from_slice(bytes);
        report[end..].fill(0);
        output(&report)?;
    }
    Ok(())
}

enum Transfer<'a> {
    Out(&'a [u8]),
    In(&'a mut [u8]),
}

struct Connection {
    ctrl: File,
    video: File,
    event: OwnedHandle,
}

impl Connection {
    /// One request at a time. Serial access also permits a single reusable event.
    fn transfer(&self, file: &File, op: Transfer<'_>, timeout_ms: u32) -> io::Result<()> {
        let handle = file.as_raw_handle();
        let mut ov = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..Default::default()
        };
        let request = &raw mut ov;
        let mut transferred = 0u32;
        // SAFETY: buffers, event and request remain live until completion. On timeout
        // CancelIoEx merely requests cancellation, so drain before releasing anything.
        unsafe {
            let (len, ok) = match op {
                Transfer::Out(b) => (
                    b.len(),
                    WriteFile(handle, b.as_ptr(), b.len() as u32, null_mut(), request),
                ),
                Transfer::In(b) => {
                    let n = b.len();
                    (
                        n,
                        ReadFile(handle, b.as_mut_ptr(), n as u32, null_mut(), request),
                    )
                }
            };
            if ok == 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                    return Err(e);
                }
            }
            if GetOverlappedResultEx(handle, request, &mut transferred, timeout_ms, 0) == 0 {
                let error = io::Error::last_os_error();
                CancelIoEx(handle, request);
                GetOverlappedResult(handle, request, &mut transferred, 1);
                return Err(error);
            }
            if transferred as usize != len {
                return Err(io::Error::other(format!(
                    "{} ({transferred}/{len})",
                    tr("HID 报文不完整", "Incomplete HID report")
                )));
            }
        }
        Ok(())
    }

    fn identify(&self) -> Result<bool, String> {
        let mut report = [0u8; CONTROL];
        report[..5].copy_from_slice(&[0, 0x81, 1, 0, 0x80]);
        self.transfer(&self.ctrl, Transfer::Out(&report), 300)
            .map_err(|e| format!("{} {e}", tr("LX800 握手失败。", "LX800 handshake failed.")))?;
        let mut reply = [0u8; CONTROL];
        let result = self.transfer(&self.ctrl, Transfer::In(&mut reply), 150);
        match result {
            Ok(()) => Ok(reply[0] == 0 && reply[1..].iter().any(|&x| x != 0)),
            // A control response is optional in the published implementation.
            Err(e) if e.raw_os_error() == Some(WAIT_TIMEOUT as i32) => Ok(false),
            Err(e) => Err(format!(
                "{} {e}",
                tr(
                    "读取 LX800 握手应答失败。",
                    "Could not read the LX800 handshake response."
                )
            )),
        }
    }

    fn push(&self, jpeg: &[u8]) -> Result<(), String> {
        let start = Instant::now();
        packetize(jpeg, |report| {
            if start.elapsed() > Duration::from_secs(2) {
                return Err(tr(
                    "LX800 整帧传输超时",
                    "The LX800 timed out while receiving a frame.",
                )
                .into());
            }
            self.transfer(&self.video, Transfer::Out(report), 300)
                .map_err(|e| {
                    format!(
                        "{} {e}",
                        tr(
                            "LX800 画面发送失败。",
                            "Failed to send a frame to the LX800."
                        )
                    )
                })
        })
    }
}

pub struct Device {
    connection: Option<Connection>,
    response: Option<bool>,
}

impl Device {
    /// Exclusive handles also prevent two instances from interleaving reports.
    /// Identification is deferred until the first valid live frame.
    pub fn open() -> Result<Self, String> {
        let ([ctrl, video], _) = pair(true)?;
        // SAFETY: anonymous manual-reset event, non-inheritable. Close on drop.
        let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
        if handle.is_null() {
            return Err(format!(
                "{} {}",
                tr("无法创建 HID 事件。", "Could not create the HID event."),
                io::Error::last_os_error()
            ));
        }
        let event = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Self {
            connection: Some(Connection { ctrl, video, event }),
            response: None,
        })
    }

    pub(crate) fn control_write(&self, p: &[u8; CONTROL]) -> Result<(), String> {
        let c = self.connection.as_ref().ok_or("LX800 disconnected")?;
        c.transfer(&c.ctrl, Transfer::Out(p), 1500)
            .map_err(|e| format!("TX {:02X}: {e}", p[1]))
    }
    pub(crate) fn control_read(&self, code: u8) -> Result<[u8; CONTROL], String> {
        let c = self.connection.as_ref().ok_or("LX800 disconnected")?;
        let mut buf = [0u8; CONTROL];
        c.transfer(&c.ctrl, Transfer::In(&mut buf), 3000)
            .map_err(|e| format!("RX {code:02X}: {e}"))?;
        if buf[0] != 0 || buf[1] != code || buf[4] != 0x80 {
            return Err(format!("LX800 {code:02X} / {:02X?}", &buf[..17]));
        }
        Ok(buf)
    }

    pub fn brightness(&self, level: u8) -> Result<(), String> {
        let conn = self.connection.as_ref().ok_or("LX800 disconnected")?;
        let mut report = [0; CONTROL];
        report[..6].copy_from_slice(&[0, 0x12, 1, 0, 0x80, level.min(100)]);
        conn.transfer(&conn.ctrl, Transfer::Out(&report), 300)
            .map_err(|e| e.to_string())
    }

    pub fn send(&mut self, jpeg: &[u8]) -> Result<(), String> {
        if !is_screen_jpeg(jpeg) {
            return Err(if crate::i18n::is_en() {
                format!("Expected a 480 × 480 three-channel baseline JPEG up to {MAX_FRAME} bytes.")
            } else {
                format!("需要 480×480 三通道基线 JPEG，最大 {MAX_FRAME} 字节")
            });
        }
        // Reinsert only on success. An interrupted stream must be reopened.
        let conn = self.connection.take().ok_or(tr(
            "LX800 已断开，请重新连接",
            "The LX800 is disconnected. Reconnect the display.",
        ))?;
        if self.response.is_none() {
            self.response = Some(conn.identify()?);
        }
        conn.push(jpeg)?;
        self.connection = Some(conn);
        Ok(())
    }

    /// True if a nonempty control report was received, not an image acknowledgement.
    pub fn handshake_received(&self) -> bool {
        self.response == Some(true)
    }

    /// Stop sending and let the controller resume its own idle behavior.
    pub fn finish(&mut self) -> Result<(), String> {
        self.connection = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pnp_names_require_a_complete_single_string() {
        let valid = [65, 66, 0, 0];
        assert_eq!(
            pnp_string(&valid, DEVPROP_TYPE_STRING, 6),
            Some(&valid[..2])
        );
        for bytes in [0, 2, 4, 5, 8, 10, u32::MAX] {
            assert_eq!(pnp_string(&valid, DEVPROP_TYPE_STRING, bytes), None);
        }
        assert_eq!(pnp_string(&valid, 0, 6), None);
        assert_eq!(pnp_string(&[0], DEVPROP_TYPE_STRING, 2), None);
    }

    #[test]
    #[ignore = "requires a connected LX800, reads only the PnP tree"]
    fn live_usb_parents() {
        for path in interfaces().unwrap() {
            assert_eq!(bus_name(&path).as_deref(), Some(MODEL));
        }
    }

    #[test]
    fn three_packets_use_count_then_one_then_two() {
        let bytes = vec![0xa5; 2041];
        let mut out = Vec::new();
        packetize(&bytes, |r| {
            out.push(*r);
            Ok(())
        })
        .unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(&out[0][..5], &[0, 8, 3, 0, 0x80]);
        assert_eq!(&out[1][..5], &[0, 8, 1, 0, 0]);
        assert_eq!(&out[2][..6], &[0, 8, 2, 0, 0, 0xa5]);
        assert_eq!(&out[2][6..], &[0; 1019]);
    }

    #[test]
    fn no_truncation_or_extra_report_at_boundaries() {
        for n in [1, 2, 1019, 1020, 1021, 2039, 2040, 2041, MAX_FRAME] {
            let bytes: Vec<_> = (0..n).map(|i| i as u8).collect();
            let mut joined = Vec::new();
            packetize(&bytes, |r| {
                if joined.is_empty() {
                    assert_eq!(u16::from_le_bytes([r[2], r[3]]) as usize, n.div_ceil(1020));
                }
                joined.extend_from_slice(&r[5..]);
                Ok(())
            })
            .unwrap();
            assert_eq!(joined.len(), n.div_ceil(1020) * 1020);
            assert_eq!(joined[..n], bytes);
            assert!(joined[n..].iter().all(|&x| x == 0));
        }
    }

    #[test]
    fn refuses_empty_and_oversized_before_first_packet() {
        for n in [0, MAX_FRAME + 1] {
            assert!(packetize(&vec![0; n], |_| panic!("unexpected output")).is_err());
        }
    }

    #[test]
    fn errors_stop_partial_frames() {
        let mut sent = 0;
        assert!(packetize(&[0; 5000], |_| {
            sent += 1;
            if sent > 1 {
                Err("write failure".into())
            } else {
                Ok(())
            }
        })
        .is_err());
        assert_eq!(sent, 2);
    }

    #[test]
    fn validates_baseline_header_and_dimensions() {
        // Synthetic header with one dummy entropy byte. This tests framing only.
        let frame = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 0xff, 0xc0, 0xff, 0xc0, 0, 17, 8, 1, 224, 1, 224, 3, 1,
            0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xff, 0xda, 0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 63,
            0, 0, 0xff, 0xd9,
        ];
        assert!(is_screen_jpeg(&frame));
        for i in 0..frame.len() {
            assert!(!is_screen_jpeg(&frame[..i]));
        }
        for (idx, value) in [
            (5, 1),
            (5, 255),
            (9, 0xc2),
            (14, 225),
            (16, 0),
            (17, 1),
            (28, 0xc4),
        ] {
            let mut bad = frame;
            bad[idx] = value;
            assert!(!is_screen_jpeg(&bad));
        }
    }
}
