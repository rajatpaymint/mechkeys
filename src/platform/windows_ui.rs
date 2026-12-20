//! Windows UI: tray icon + a settings window, built with plain Win32 controls.
//!
//! A hidden top-level window owns the tray icon and receives posted tasks. The settings
//! window only exists while it is open (closing destroys it and frees its fonts/controls).
//! All state lives in `App`; `refresh()` copies it into the controls.

use super::windows::{wide, EARLY_TASKS, MAIN_CLASS, MAIN_HWND, WM_APP_SHOW, WM_APP_TASK, WM_APP_TRAY};
use super::MainTask;
use crate::app::App;
use crate::audio::{SLOT_KEYBOARD, SLOT_MOUSE};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const SETTINGS_CLASS: &str = "MechKeysSettings";

const ID_OPEN: u16 = 100;
const ID_CHOOSE_KEYBOARD: u16 = 101;
const ID_CHOOSE_MOUSE: u16 = 102;
const ID_MUTE: u16 = 103;
const ID_STARTUP: u16 = 104;
const ID_AUTO_UPDATE: u16 = 105;
const ID_UPDATE_BUTTON: u16 = 106;
const ID_QUIT: u16 = 107;
const ID_VOLUME: u16 = 108;

// Control styles/messages, spelled out to keep the dependency surface small.
const BS_PUSHBUTTON_STYLE: u32 = 0x0000;
const BS_AUTOCHECKBOX_STYLE: u32 = 0x0003;
const SS_ENDELLIPSIS_STYLE: u32 = 0x4000;
const BM_SETCHECK_MSG: u32 = 0x00F1;
const TBS_NOTICKS_STYLE: u32 = 0x0010;
const TBM_GETPOS_MSG: u32 = WM_USER;
const TBM_SETPOS_MSG: u32 = WM_USER + 5;
const TBM_SETRANGE_MSG: u32 = WM_USER + 6;

const WIDTH: i32 = 600;
const HEIGHT: i32 = 600;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DEFERRED: RefCell<VecDeque<MainTask>> = const { RefCell::new(VecDeque::new()) };
    static WINDOW: RefCell<Option<Settings>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: RefCell<u32> = const { RefCell::new(0) };
}

struct Settings {
    hwnd: HWND,
    fonts: [HFONT; 3],
    hints: Vec<HWND>,
    keyboard_hint: HWND,
    mouse_hint: HWND,
    volume: HWND,
    volume_value: HWND,
    mute: HWND,
    startup: HWND,
    auto_update: HWND,
    update_text: HWND,
    update_button: HWND,
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let r = APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)));
    if r.is_some() {
        while let Some(task) = DEFERRED.with(|d| d.borrow_mut().pop_front()) {
            APP.with(|a| {
                if let Ok(mut a) = a.try_borrow_mut() {
                    if let Some(app) = a.as_mut() {
                        task(app);
                    }
                }
            });
        }
    }
    r
}

fn run_task(task: MainTask) {
    let mut task = Some(task);
    if with_app(|app| (task.take().unwrap())(app)).is_none() {
        // App busy under a modal dialog: queue it instead of re-posting (which would spin).
        if let Some(t) = task {
            DEFERRED.with(|d| d.borrow_mut().push_back(t));
        }
        return;
    }
    refresh();
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(null()) }
}

fn scale(v: i32) -> i32 {
    let dpi = unsafe { GetDpiForSystem() } as i32;
    v * dpi.max(96) / 96
}

fn register_class(name: &[u16], proc_: WNDPROC, background: HBRUSH) {
    unsafe {
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: proc_,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance(),
            hIcon: LoadIconW(instance(), 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: background,
            lpszMenuName: null(),
            lpszClassName: name.as_ptr(),
        };
        RegisterClassW(&wc);
    }
}

pub fn run(app: App) {
    unsafe {
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES };
        InitCommonControlsEx(&icc);
        let main_class = wide(MAIN_CLASS);
        let settings_class = wide(SETTINGS_CLASS);
        register_class(&main_class, Some(main_proc), null_mut());
        register_class(&settings_class, Some(settings_proc), (COLOR_WINDOW + 1) as usize as HBRUSH);
        TASKBAR_CREATED.with(|t| *t.borrow_mut() = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));

        let title = wide("MechKeys");
        let main = CreateWindowExW(0, main_class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), instance(), null());
        if main.is_null() {
            crate::log::write("ui: couldn't create main window");
            return;
        }
        let first_run = app.settings.keyboard_pack.is_none();
        APP.with(|a| *a.borrow_mut() = Some(app));
        MAIN_HWND.store(main, Ordering::Release);
        for task in std::mem::take(&mut *EARLY_TASKS.lock().unwrap_or_else(|e| e.into_inner())) {
            super::post(task);
        }
        add_tray(main);
        if first_run {
            show_window();
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let settings = WINDOW.with(|w| w.borrow().as_ref().map(|s| s.hwnd));
            if let Some(h) = settings {
                if IsDialogMessageW(h, &msg) != 0 {
                    continue; // Tab / Space / Enter keyboard navigation between controls
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

fn add_tray(hwnd: HWND) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON);
        let icon = LoadImageW(instance(), 1 as _, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) as HICON;
        nid.hIcon = if icon.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { icon };
    }
    for (dst, src) in nid.szTip.iter_mut().zip("MechKeys".encode_utf16()) {
        *dst = src;
    }
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
}

fn remove_tray(hwnd: HWND) {
    let nid = tray_data(hwnd);
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

fn show_tray_menu(hwnd: HWND) {
    let (muted, startup) = APP.with(|a| a.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.muted, a.settings.start_at_login)))).unwrap_or_default();
    unsafe {
        let menu = CreatePopupMenu();
        let add = |id: u16, text: &str, checked: bool| {
            let t = wide(text);
            AppendMenuW(menu, MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED }, id as usize, t.as_ptr());
        };
        add(ID_OPEN, "Open MechKeys", false);
        add(ID_CHOOSE_KEYBOARD, "Open keyboard pack (.zip)…", false);
        add(ID_CHOOSE_MOUSE, "Open mouse pack (.zip)…", false);
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        add(ID_MUTE, "Mute", muted);
        add(ID_STARTUP, "Start with Windows", startup);
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        add(ID_QUIT, "Quit MechKeys", false);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd); // so the menu closes when clicking elsewhere
        TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
}

fn command(id: u16) {
    match id {
        ID_OPEN => show_window(),
        ID_CHOOSE_KEYBOARD => choose_pack(SLOT_KEYBOARD),
        ID_CHOOSE_MOUSE => choose_pack(SLOT_MOUSE),
        ID_MUTE => {
            with_app(|a| a.toggle_mute());
        }
        ID_STARTUP => {
            if let Some(Err(e)) = with_app(|a| a.toggle_start_at_login()) {
                message_box("MechKeys couldn't change the startup setting", &e);
            }
        }
        ID_AUTO_UPDATE => {
            with_app(|a| a.toggle_auto_update());
        }
        ID_UPDATE_BUTTON => {
            with_app(|a| a.update_button_clicked());
        }
        ID_QUIT => unsafe {
            if let Some(h) = WINDOW.with(|w| w.borrow().as_ref().map(|s| s.hwnd)) {
                DestroyWindow(h);
            }
            DestroyWindow(MAIN_HWND.load(Ordering::Acquire));
            return;
        },
        _ => return,
    }
    refresh();
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_TASK => {
            let task = unsafe { Box::from_raw(lparam as *mut MainTask) };
            run_task(*task);
            0
        }
        WM_APP_SHOW => {
            show_window();
            0
        }
        WM_APP_TRAY => {
            match lparam as u32 {
                WM_LBUTTONUP => show_window(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_tray_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            command((wparam & 0xFFFF) as u16);
            0
        }
        WM_DESTROY => {
            remove_tray(hwnd);
            MAIN_HWND.store(null_mut(), Ordering::Release);
            unsafe { PostQuitMessage(0) };
            0
        }
        _ if msg != 0 && msg == TASKBAR_CREATED.with(|t| *t.borrow()) => {
            add_tray(hwnd); // Explorer restarted: put the icon back
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            if (wparam >> 16) as u32 == BN_CLICKED {
                command((wparam & 0xFFFF) as u16);
            }
            0
        }
        WM_HSCROLL => {
            let pos = unsafe { SendMessageW(lparam as HWND, TBM_GETPOS_MSG, 0, 0) }.clamp(0, 100) as u8;
            let changed = with_app(|a| {
                let changed = a.settings.volume != pos;
                if changed {
                    a.set_volume(pos);
                }
                changed
            });
            if changed == Some(true) {
                refresh();
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            let is_hint = WINDOW.with(|w| w.borrow().as_ref().is_some_and(|s| s.hints.contains(&(lparam as HWND))));
            unsafe {
                SetBkMode(hdc, TRANSPARENT as _);
                SetTextColor(hdc, if is_hint { 0x0070_6B66 } else { GetSysColor(COLOR_WINDOWTEXT) });
                GetSysColorBrush(COLOR_WINDOW) as LRESULT
            }
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            if let Some(s) = WINDOW.with(|w| w.borrow_mut().take()) {
                for f in s.fonts {
                    unsafe { DeleteObject(f as HGDIOBJ) };
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn font(points: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    unsafe {
        let height = -(points * GetDpiForSystem() as i32 / 72);
        CreateFontW(height, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr())
    }
}

struct Builder {
    parent: HWND,
    fonts: [HFONT; 3],
    hints: Vec<HWND>,
}

impl Builder {
    #[allow(clippy::too_many_arguments)]
    fn control(&self, class: &str, text: &str, style: u32, id: u16, x: i32, y: i32, w: i32, h: i32, font: usize) -> HWND {
        let (class, text) = (wide(class), wide(text));
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                text.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                scale(x),
                scale(y),
                scale(w),
                scale(h),
                self.parent,
                id as usize as HMENU,
                instance(),
                null(),
            );
            SendMessageW(hwnd, WM_SETFONT, self.fonts[font] as WPARAM, 1);
            hwnd
        }
    }

    fn label(&self, text: &str, x: i32, y: i32, w: i32) -> HWND {
        self.control("STATIC", text, SS_ENDELLIPSIS_STYLE, 0, x, y, w, 20, 0)
    }

    fn heading(&self, text: &str, y: i32) {
        self.control("STATIC", text, 0, 0, 24, y, 300, 22, 1);
    }

    fn hint(&mut self, text: &str, x: i32, y: i32, w: i32) -> HWND {
        let h = self.control("STATIC", text, SS_ENDELLIPSIS_STYLE, 0, x, y, w, 18, 2);
        self.hints.push(h);
        h
    }

    fn button(&self, text: &str, id: u16, y: i32) -> HWND {
        self.control("BUTTON", text, BS_PUSHBUTTON_STYLE | WS_TABSTOP, id, WIDTH - 24 - 112, y - 4, 112, 28, 0)
    }

    fn checkbox(&self, text: &str, id: u16, y: i32) -> HWND {
        self.control("BUTTON", text, BS_AUTOCHECKBOX_STYLE | WS_TABSTOP, id, 24, y, 300, 22, 0)
    }
}

fn build_window() -> Option<Settings> {
    unsafe {
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT { left: 0, top: 0, right: scale(WIDTH), bottom: scale(HEIGHT) };
        AdjustWindowRectEx(&mut r, style, 0, 0);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
        let (class, title) = (wide(SETTINGS_CLASS), wide("MechKeys"));
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), style, x, y, w, h, null_mut(), null_mut(), instance(), null());
        if hwnd.is_null() {
            return None;
        }
        let mut b = Builder { parent: hwnd, fonts: [font(9, 400), font(10, 600), font(8, 400)], hints: Vec::new() };
        let right_text = WIDTH - 24 - 112 - 36;

        let mut y = 20;
        b.heading("Sounds", y);
        y += 36;
        b.label("Keyboard pack", 24, y, 300);
        b.button("Choose ZIP", ID_CHOOSE_KEYBOARD, y);
        let keyboard_hint = b.hint("", 24, y + 22, right_text);
        y += 52;
        b.label("Mouse pack", 24, y, 300);
        b.button("Choose ZIP", ID_CHOOSE_MOUSE, y);
        let mouse_hint = b.hint("", 24, y + 22, right_text);
        y += 52;
        b.label("Volume", 24, y, 200);
        b.hint("How loud key presses play.", 24, y + 22, 240);
        let volume = b.control("msctls_trackbar32", "", WS_TABSTOP | TBS_NOTICKS_STYLE, ID_VOLUME, 276, y + 4, WIDTH - 276 - 24 - 44, 30, 0);
        SendMessageW(volume, TBM_SETRANGE_MSG, 1, (100 << 16) as LPARAM);
        let volume_value = b.label("70", WIDTH - 24 - 36, y + 10, 36);
        y += 52;
        let mute = b.checkbox("Mute", ID_MUTE, y);
        b.hint("Silence key sounds without unloading the pack.", 44, y + 24, 440);

        y += 60;
        b.heading("General", y);
        y += 32;
        let startup = b.checkbox("Start with Windows", ID_STARTUP, y);
        b.hint("Open MechKeys when you sign in.", 44, y + 24, 440);

        y += 60;
        b.heading("Updates", y);
        y += 32;
        let auto_update = b.checkbox("Check automatically", ID_AUTO_UPDATE, y);
        b.hint("Once a day, from GitHub releases.", 44, y + 24, 440);
        y += 52;
        b.label("Update status", 24, y, 300);
        let update_button = b.button("Check again", ID_UPDATE_BUTTON, y);
        let update_text = b.hint("", 24, y + 22, right_text);

        y += 60;
        b.heading("About", y);
        y += 30;
        b.label(&format!("MechKeys {}", crate::app::VERSION), 24, y, 300);
        b.hint("Mechanical keyboard sounds from any sound pack.", 24, y + 22, 440);

        Some(Settings {
            hwnd,
            fonts: b.fonts,
            hints: b.hints,
            keyboard_hint,
            mouse_hint,
            volume,
            volume_value,
            mute,
            startup,
            auto_update,
            update_text,
            update_button,
        })
    }
}

fn show_window() {
    let existing = WINDOW.with(|w| w.borrow().as_ref().map(|s| s.hwnd));
    let hwnd = match existing {
        Some(h) => h,
        None => {
            let Some(s) = build_window() else { return };
            let h = s.hwnd;
            WINDOW.with(|w| *w.borrow_mut() = Some(s));
            h
        }
    };
    refresh();
    unsafe {
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let t = wide(text);
    unsafe { SetWindowTextW(hwnd, t.as_ptr()) };
}

fn set_check(hwnd: HWND, on: bool) {
    unsafe { SendMessageW(hwnd, BM_SETCHECK_MSG, on as WPARAM, 0) };
}

fn refresh() {
    APP.with(|a| {
        let Ok(guard) = a.try_borrow() else { return };
        let Some(app) = guard.as_ref() else { return };
        WINDOW.with(|w| {
            let Ok(w) = w.try_borrow() else { return };
            let Some(s) = w.as_ref() else { return };
            set_text(s.keyboard_hint, &app.pack_hint(SLOT_KEYBOARD));
            set_text(s.mouse_hint, &app.pack_hint(SLOT_MOUSE));
            unsafe { SendMessageW(s.volume, TBM_SETPOS_MSG, 1, app.settings.volume as LPARAM) };
            set_text(s.volume_value, &app.settings.volume.to_string());
            set_check(s.mute, app.settings.muted);
            set_check(s.startup, app.settings.start_at_login);
            set_check(s.auto_update, app.settings.auto_update);
            set_text(s.update_text, &app.update_text());
            set_text(s.update_button, app.update_button_title());
        });
    });
}

fn owner() -> HWND {
    WINDOW.with(|w| w.borrow().as_ref().map(|s| s.hwnd)).unwrap_or(null_mut())
}

fn message_box(title: &str, text: &str) {
    let (title, text) = (wide(title), wide(text));
    unsafe { MessageBoxW(owner(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING) };
}

fn choose_pack(slot: usize) {
    let mut file = [0u16; 2048];
    let filter: Vec<u16> = "Sound pack (*.zip)\0*.zip\0All files\0*.*\0\0".encode_utf16().collect();
    let title = wide(if slot == SLOT_MOUSE { "Choose a mouse sound pack (.zip)" } else { "Choose a keyboard sound pack (.zip)" });
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner();
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    // No App borrow is held while the modal dialog runs its own message loop.
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    let path = PathBuf::from(String::from_utf16_lossy(&file[..len]));
    let result = with_app(|a| a.load_pack(slot, &path));
    refresh();
    if let Some(Err(e)) = result {
        message_box("MechKeys couldn't load that sound pack", &format!("{}\n\n{e}", path.display()));
    }
}
