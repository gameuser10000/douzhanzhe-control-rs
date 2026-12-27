//! 保证控制台托盘只存在一个实例。
//!
//! 第二次启动时通知已有实例显示窗口，然后直接退出，避免托盘里堆出多个相同图标。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

type Handle = *mut std::ffi::c_void;

const ERROR_ALREADY_EXISTS: u32 = 183;
const EVENT_MODIFY_STATE: u32 = 0x0002;
const INFINITE: u32 = 0xFFFF_FFFF;
const WAIT_OBJECT_0: u32 = 0;

const MUTEX_NAME: &str = "Local\\DouzhanzheControlV3Ui";
const SHOW_EVENT_NAME: &str = "Local\\DouzhanzheControlV3UiShow";

static MUTEX: OnceLock<usize> = OnceLock::new();
static SHOW_EVENT: OnceLock<usize> = OnceLock::new();

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *const std::ffi::c_void, owner: i32, name: *const u16) -> Handle;
    fn CreateEventW(
        attrs: *const std::ffi::c_void,
        manual_reset: i32,
        initial: i32,
        name: *const u16,
    ) -> Handle;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Handle;
    fn SetEvent(handle: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}

fn wide(name: &str) -> Vec<u16> {
    OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn launched_minimized() -> bool {
    std::env::args().any(|arg| arg == "--minimized")
}

/// 拿到单实例锁时返回 true。已有实例在运行时通知它显示窗口，并返回 false。
pub fn claim_or_signal_existing() -> bool {
    let mutex_name = wide(MUTEX_NAME);
    unsafe {
        let mutex = CreateMutexW(ptr::null(), 1, mutex_name.as_ptr());
        if mutex.is_null() {
            // 锁创建失败时仍允许启动，避免控制台完全打不开。
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !launched_minimized() {
                signal_existing();
            }
            let _ = CloseHandle(mutex);
            return false;
        }
        let _ = MUTEX.set(mutex as usize);
        let event_name = wide(SHOW_EVENT_NAME);
        let event = CreateEventW(ptr::null(), 0, 0, event_name.as_ptr());
        if !event.is_null() {
            let _ = SHOW_EVENT.set(event as usize);
        }
        true
    }
}

fn signal_existing() {
    let event_name = wide(SHOW_EVENT_NAME);
    for _ in 0..40 {
        unsafe {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
            if !event.is_null() {
                let _ = SetEvent(event);
                let _ = CloseHandle(event);
                return;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn listen_for_show(callback: impl Fn() + Send + 'static) {
    thread::spawn(move || {
        let event = match SHOW_EVENT.get() {
            Some(handle) => *handle as Handle,
            None => return,
        };
        loop {
            let wait = unsafe { WaitForSingleObject(event, INFINITE) };
            if wait != WAIT_OBJECT_0 {
                break;
            }
            callback();
        }
    });
}
