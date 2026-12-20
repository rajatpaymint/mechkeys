//! Windows: global key/mouse listener (low-level hooks), login item (HKCU Run key),
//! main-thread dispatch, URL opening.
//!
//! The hooks run on their own thread with their own message loop. Each callback does O(1)
//! work (table lookup + lock-free push) so Windows never times them out, and the hooks are
//! re-installed every few minutes in case Windows silently removed them under heavy load.

use super::MainTask;
use crate::audio::InputSink;
use crate::keys;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub use super::windows_ui::run;

pub const MAIN_CLASS: &str = "MechKeysMain";
pub const WM_APP_TASK: u32 = WM_APP + 1;
pub const WM_APP_SHOW: u32 = WM_APP + 2;
pub const WM_APP_TRAY: u32 = WM_APP + 3;

const REHOOK_TIMER_MS: u32 = 5 * 60 * 1000;
const LLKHF_EXTENDED: u32 = 0x01;

/// The hidden main window that receives posted tasks. Null until the UI has started.
pub static MAIN_HWND: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
/// Tasks posted before the main window existed; drained once it does.
pub static EARLY_TASKS: Mutex<Vec<MainTask>> = Mutex::new(Vec::new());

thread_local! {
    static SINK: RefCell<Option<InputSink>> = const { RefCell::new(None) };
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn with_sink(f: impl FnOnce(&mut InputSink)) {
    SINK.with(|s| {
        if let Ok(mut g) = s.try_borrow_mut() {
            if let Some(sink) = g.as_mut() {
                f(sink);
            }
        }
    });
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if let Some(key) = keys::from_win(k.vkCode, k.flags & LLKHF_EXTENDED != 0) {
            match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => with_sink(|s| s.press(key)),
                WM_KEYUP | WM_SYSKEYUP => with_sink(|s| s.release(key)),
                _ => {}
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let m = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let high = (m.mouseData >> 16) as u16;
        let xbutton = if high == 1 { keys::MOUSE_BACK } else { keys::MOUSE_FORWARD };
        match wparam as u32 {
            WM_LBUTTONDOWN => with_sink(|s| s.press(keys::MOUSE_LEFT)),
            WM_LBUTTONUP => with_sink(|s| s.release(keys::MOUSE_LEFT)),
            WM_RBUTTONDOWN => with_sink(|s| s.press(keys::MOUSE_RIGHT)),
            WM_RBUTTONUP => with_sink(|s| s.release(keys::MOUSE_RIGHT)),
            WM_MBUTTONDOWN => with_sink(|s| s.press(keys::MOUSE_MIDDLE)),
            WM_MBUTTONUP => with_sink(|s| s.release(keys::MOUSE_MIDDLE)),
            WM_XBUTTONDOWN => with_sink(|s| s.press(xbutton)),
            WM_XBUTTONUP => with_sink(|s| s.release(xbutton)),
            WM_MOUSEWHEEL => {
                let delta = high as i16;
                if delta > 0 {
                    with_sink(|s| s.wheel(keys::WHEEL_UP));
                } else if delta < 0 {
                    with_sink(|s| s.wheel(keys::WHEEL_DOWN));
                }
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

struct Hooks {
    keyboard: HHOOK,
    mouse: HHOOK,
}

impl Hooks {
    fn install() -> Hooks {
        unsafe {
            let module = GetModuleHandleW(null());
            Hooks {
                keyboard: SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0),
                mouse: SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0),
            }
        }
    }

    fn remove(&self) {
        unsafe {
            if !self.keyboard.is_null() {
                UnhookWindowsHookEx(self.keyboard);
            }
            if !self.mouse.is_null() {
                UnhookWindowsHookEx(self.mouse);
            }
        }
    }
}

pub fn start_input(sink: InputSink) {
    let _ = std::thread::Builder::new().name("mechkeys-input".into()).spawn(move || {
        SINK.with(|s| *s.borrow_mut() = Some(sink));
        let mut hooks = Hooks::install();
        if hooks.keyboard.is_null() {
            crate::log::write(&format!("input: keyboard hook failed ({})", unsafe { GetLastError() }));
        } else {
            crate::log::write("input: listening");
        }
        unsafe {
            let timer = SetTimer(null_mut(), 0, REHOOK_TIMER_MS, None);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if msg.message == WM_TIMER && msg.wParam == timer {
                    hooks.remove();
                    hooks = Hooks::install();
                    continue;
                }
                DispatchMessageW(&msg);
            }
        }
        hooks.remove();
    });
}

/// Run `f` on the main thread (posted to the hidden main window), then refresh the UI.
pub fn post(f: MainTask) {
    let hwnd = MAIN_HWND.load(Ordering::Acquire);
    if hwnd.is_null() {
        EARLY_TASKS.lock().unwrap_or_else(|e| e.into_inner()).push(f);
        return;
    }
    let ptr = Box::into_raw(Box::new(f));
    if unsafe { PostMessageW(hwnd, WM_APP_TASK, 0, ptr as LPARAM) } == 0 {
        drop(unsafe { Box::from_raw(ptr) }); // queue full or window gone: don't leak it
    }
}

pub fn open_url(url: &str) {
    let (verb, url) = (wide("open"), wide(url));
    unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), url.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

/// A second launch asks the running copy to show its window, then exits.
pub fn show_existing_instance() {
    let class = wide(MAIN_CLASS);
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_APP_SHOW, 0, 0);
        }
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub fn set_open_at_login(enable: bool) -> Result<(), String> {
    let (key, name) = (wide(RUN_KEY), wide("MechKeys"));
    let status = unsafe {
        if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = wide(&format!("\"{}\"", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                value.as_ptr() as *const _,
                (value.len() * 2) as u32,
            )
        } else {
            match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                other => other,
            }
        }
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Windows registry error {status}"))
    }
}
