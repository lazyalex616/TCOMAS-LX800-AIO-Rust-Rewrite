//! Optional per-login player, independent of the GUI and service registration.
use crate::i18n::tr;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0},
        System::Threading::*,
    },
};
const NAME: *const u16 = w!(r"Local\LX800Studio.Display.Stop");
const PLAYING: *const u16 = w!(r"Local\LX800Studio.Display.Ready");
pub struct Signal(OwnedHandle);
impl Signal {
    pub fn create() -> Result<Self, String> {
        Self::unique(NAME)
    }
    pub fn mark_ready() -> Result<Self, String> {
        Self::unique(PLAYING)
    }
    fn unique(name: *const u16) -> Result<Self, String> {
        unsafe {
            let h = CreateEventW(null(), 1, 0, name);
            if h.is_null() {
                let e = std::io::Error::last_os_error();
                return Err(format!(
                    "{} {e}",
                    tr(
                        "无法创建后台播放事件。",
                        "Could not create the background playback event."
                    )
                ));
            }
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let signal = Self(OwnedHandle::from_raw_handle(h));
            if exists {
                Err(tr("已在后台播放", "Background playback is already running.").into())
            } else {
                Ok(signal)
            }
        }
    }
    fn existing(name: *const u16) -> Option<Self> {
        let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name) };
        (!h.is_null()).then(|| Self(unsafe { OwnedHandle::from_raw_handle(h) }))
    }
    pub fn running() -> bool {
        Self::existing(NAME).is_some()
    }
    pub fn ready() -> bool {
        Self::existing(PLAYING).is_some()
    }
    pub fn stop() -> bool {
        let Some(event) = Self::existing(NAME) else {
            return false;
        };
        let ok = unsafe { SetEvent(event.0.as_raw_handle()) != 0 };
        drop(event);
        ok
    }
    pub fn requested(&self) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }
}
