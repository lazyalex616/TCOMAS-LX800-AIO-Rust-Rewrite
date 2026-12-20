//! A per-process waitable timer avoids changing global Windows timer resolution.
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
    time::Duration,
};
use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::*};
pub struct Pacer(Option<OwnedHandle>);
impl Pacer {
    pub fn new() -> Self {
        let h = unsafe {
            CreateWaitableTimerExW(
                null(),
                null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        Self((!h.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(h) }))
    }
    pub fn wait(&self, delay: Duration) {
        if delay.is_zero() {
            return;
        }
        if let Some(handle) = &self.0 {
            let h = handle.as_raw_handle();
            let t = -((delay.as_nanos() / 100).max(1) as i64);
            if unsafe { SetWaitableTimer(h, &t, 0, None, null(), 0) } != 0
                && unsafe { WaitForSingleObject(h, 100) } == WAIT_OBJECT_0
            {
                return;
            }
        }
        std::thread::sleep(delay)
    }
}
