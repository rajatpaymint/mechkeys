//! macOS: global key/mouse listener (listen-only CGEventTap), permissions, login item,
//! main-thread dispatch.
//!
//! The event tap callback reads only integer fields (keycode, flags, button, autorepeat).
//! It never asks for the character a key would type: that lookup (TSM/TIS) must run on the
//! main thread on recent macOS and crashes the app when called from a listener thread.

use super::MainTask;
use crate::audio::InputSink;
use crate::keys;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::time::Duration;

pub use super::macos_ui::run;

type Ref = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: extern "C" fn(Ref, u32, Ref, *mut c_void) -> Ref,
        user_info: *mut c_void,
    ) -> Ref;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGPreflightListenEventAccess() -> bool;
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(alloc: Ref, port: Ref, order: isize) -> Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(rl: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRun();
    static kCFRunLoopCommonModes: Ref;
}

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const LISTEN_ONLY: u32 = 1;

const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const SCROLL: u32 = 22;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;
const TAP_DISABLED_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_INPUT: u32 = 0xFFFF_FFFF;

const FIELD_BUTTON: u32 = 3;
const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;
const FIELD_SCROLL_AXIS1: u32 = 11;
const FIELD_SCROLL_CONTINUOUS: u32 = 88;

static TAP: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static LISTENING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SINK: RefCell<Option<InputSink>> = const { RefCell::new(None) };
}

pub fn is_listening() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

/// Device-dependent modifier bit for each modifier keycode (left/right distinguished).
fn modifier_mask(vk: u16) -> Option<u64> {
    Some(match vk {
        0x3B => 0x0000_0001, // ControlLeft
        0x38 => 0x0000_0002, // ShiftLeft
        0x3C => 0x0000_0004, // ShiftRight
        0x37 => 0x0000_0008, // MetaLeft
        0x36 => 0x0000_0010, // MetaRight
        0x3A => 0x0000_0020, // AltLeft
        0x3D => 0x0000_0040, // AltRight
        0x3E => 0x0000_2000, // ControlRight
        _ => return None,
    })
}

extern "C" fn tap_callback(_proxy: Ref, kind: u32, event: Ref, _user: *mut c_void) -> Ref {
    if kind == TAP_DISABLED_TIMEOUT || kind == TAP_DISABLED_INPUT {
        let tap = TAP.load(Ordering::Relaxed);
        if !tap.is_null() {
            unsafe { CGEventTapEnable(tap, true) };
        }
        return event;
    }
    let field = |f: u32| unsafe { CGEventGetIntegerValueField(event, f) };
    SINK.with(|s| {
        let Ok(mut guard) = s.try_borrow_mut() else { return };
        let Some(sink) = guard.as_mut() else { return };
        match kind {
            KEY_DOWN => {
                if field(FIELD_AUTOREPEAT) == 0 {
                    if let Some(code) = keys::from_mac(field(FIELD_KEYCODE) as u16) {
                        sink.press_fresh(code);
                    }
                }
            }
            KEY_UP => {
                if let Some(code) = keys::from_mac(field(FIELD_KEYCODE) as u16) {
                    sink.release(code);
                }
            }
            FLAGS_CHANGED => {
                let vk = field(FIELD_KEYCODE) as u16;
                let Some(code) = keys::from_mac(vk) else { return };
                if code == keys::CAPS_LOCK {
                    sink.press_fresh(code); // reported once per press, whichever way it toggles
                } else if let Some(mask) = modifier_mask(vk) {
                    if unsafe { CGEventGetFlags(event) } & mask != 0 {
                        sink.press_fresh(code);
                    } else {
                        sink.release(code);
                    }
                }
            }
            LEFT_DOWN => sink.press_fresh(keys::MOUSE_LEFT),
            LEFT_UP => sink.release(keys::MOUSE_LEFT),
            RIGHT_DOWN => sink.press_fresh(keys::MOUSE_RIGHT),
            RIGHT_UP => sink.release(keys::MOUSE_RIGHT),
            OTHER_DOWN | OTHER_UP => {
                let code = match field(FIELD_BUTTON) {
                    2 => keys::MOUSE_MIDDLE,
                    3 => keys::MOUSE_BACK,
                    4 => keys::MOUSE_FORWARD,
                    _ => return,
                };
                if kind == OTHER_DOWN { sink.press_fresh(code) } else { sink.release(code) }
            }
            SCROLL => {
                // Trackpads and Magic Mouse scroll continuously; only notched wheels click.
                if field(FIELD_SCROLL_CONTINUOUS) == 0 {
                    match field(FIELD_SCROLL_AXIS1) {
                        d if d > 0 => sink.wheel(keys::WHEEL_UP),
                        d if d < 0 => sink.wheel(keys::WHEEL_DOWN),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    });
    event
}

fn permitted() -> bool {
    unsafe { CGPreflightListenEventAccess() || AXIsProcessTrusted() }
}

/// Start the listener thread. Waits (checking every 2 s) until permission is granted, so no
/// restart is needed after the user enables MechKeys in System Settings.
pub fn start_input(sink: InputSink) {
    let _ = std::thread::Builder::new().name("mechkeys-input".into()).spawn(move || {
        SINK.with(|s| *s.borrow_mut() = Some(sink));
        let mut asked = false;
        let mut tap_failed_logged = false;
        loop {
            if permitted() {
                let mask: u64 = [LEFT_DOWN, LEFT_UP, RIGHT_DOWN, RIGHT_UP, KEY_DOWN, KEY_UP, FLAGS_CHANGED, SCROLL, OTHER_DOWN, OTHER_UP]
                    .iter()
                    .fold(0, |m, t| m | (1 << t));
                let tap = unsafe { CGEventTapCreate(SESSION_TAP, HEAD_INSERT, LISTEN_ONLY, mask, tap_callback, null_mut()) };
                if !tap.is_null() {
                    TAP.store(tap, Ordering::Relaxed);
                    unsafe {
                        let source = CFMachPortCreateRunLoopSource(null_mut(), tap, 0);
                        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
                        CGEventTapEnable(tap, true);
                    }
                    LISTENING.store(true, Ordering::Relaxed);
                    crate::log::write("input: listening");
                    post(Box::new(|_| {}));
                    unsafe { CFRunLoopRun() }; // runs for the life of the app
                    LISTENING.store(false, Ordering::Relaxed);
                    return;
                }
                if !tap_failed_logged {
                    tap_failed_logged = true;
                    crate::log::write("input: event tap creation failed; retrying every 2 s");
                }
            } else if !asked {
                asked = true;
                crate::log::write("input: waiting for Accessibility permission");
                super::macos_ui::post_permission_alert();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

extern "C" fn run_task(ctx: *mut c_void) {
    let task = unsafe { Box::from_raw(ctx as *mut MainTask) };
    super::macos_ui::run_task(*task);
}

/// Run `f` on the main thread (via the main dispatch queue), then refresh the UI.
pub fn post(f: MainTask) {
    let ctx = Box::into_raw(Box::new(f)) as *mut c_void;
    unsafe { dispatch_async_f(&_dispatch_main_q, ctx, run_task) };
}

pub fn open_url(url: &str) {
    let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn().map(|mut c| {
        // Reap it in the background so no zombie process is left behind.
        std::thread::spawn(move || c.wait());
    });
}

pub fn open_accessibility_settings() {
    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility");
}

const AGENT_LABEL: &str = "io.github.rajatpaymint.mechkeys";

fn agent_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/LaunchAgents").join(format!("{AGENT_LABEL}.plist")))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Start at login via a per-user LaunchAgent. Launches the .app through `open` so macOS treats
/// it as a normal app launch.
pub fn set_open_at_login(enable: bool) -> Result<(), String> {
    let path = agent_path().ok_or("no home folder")?;
    if !enable {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
    let args: Vec<String> = match bundle {
        Some(b) => vec!["/usr/bin/open".into(), "-a".into(), b.display().to_string()],
        None => vec![exe.display().to_string()],
    };
    let args: String = args.iter().map(|a| format!("\t\t<string>{}</string>\n", xml_escape(a))).collect();
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>{AGENT_LABEL}</string>\n\t<key>ProgramArguments</key>\n\t<array>\n{args}\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n"
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, plist).map_err(|e| e.to_string())
}

/// A second launch exits quietly; macOS itself routes Finder/Dock re-opens to the running copy.
pub fn show_existing_instance() {}
