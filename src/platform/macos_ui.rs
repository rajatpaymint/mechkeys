//! macOS UI: menu-bar item + a settings window, built with AppKit.
//!
//! The window is created once and kept (not released on close), so "Open MechKeys" can always
//! bring it back. All state lives in `App`; `refresh()` copies it into the controls.

use super::MainTask;
use crate::app::App;
use crate::audio::{SLOT_KEYBOARD, SLOT_MOUSE};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBackingStoreType,
    NSButton, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSImage, NSMenu, NSMenuItem, NSModalResponseOK,
    NSOpenPanel, NSSlider, NSStatusBar, NSStatusItem, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;

const WIDTH: f64 = 600.0;
const HEIGHT: f64 = 620.0;
const LEFT: f64 = 24.0;
const BUTTON_X: f64 = WIDTH - 24.0 - 112.0;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static UI: OnceCell<Ui> = const { OnceCell::new() };
    static WINDOW: OnceCell<Window> = const { OnceCell::new() };
    static DEFERRED: RefCell<VecDeque<MainTask>> = const { RefCell::new(VecDeque::new()) };
}

struct Ui {
    target: Retained<Target>,
    _status: Retained<NSStatusItem>,
    mute_item: Retained<NSMenuItem>,
    startup_item: Retained<NSMenuItem>,
}

struct Window {
    window: Retained<NSWindow>,
    keyboard_hint: Retained<NSTextField>,
    mouse_hint: Retained<NSTextField>,
    volume: Retained<NSSlider>,
    volume_value: Retained<NSTextField>,
    mute: Retained<NSButton>,
    startup: Retained<NSButton>,
    auto_update: Retained<NSButton>,
    update_text: Retained<NSTextField>,
    update_button: Retained<NSButton>,
    permission_text: Retained<NSTextField>,
    permission_button: Retained<NSButton>,
}

/// Borrow the app mutably. Returns None if it's already borrowed (a modal dialog is open
/// further up the stack), so re-entrant calls can't panic. Tasks that arrived meanwhile run
/// as soon as the borrow ends.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let r = APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)));
    if r.is_some() {
        drain_deferred();
    }
    r
}

fn drain_deferred() {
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

pub fn run_task(task: MainTask) {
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

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MechKeysTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSApplicationDelegate for Target {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            show_window();
            true
        }
    }

    impl Target {
        #[unsafe(method(openWindow:))]
        fn open_window(&self, _sender: Option<&AnyObject>) {
            show_window();
        }

        #[unsafe(method(chooseKeyboard:))]
        fn choose_keyboard(&self, _sender: Option<&AnyObject>) {
            choose_pack(SLOT_KEYBOARD);
        }

        #[unsafe(method(chooseMouse:))]
        fn choose_mouse(&self, _sender: Option<&AnyObject>) {
            choose_pack(SLOT_MOUSE);
        }

        #[unsafe(method(toggleMute:))]
        fn toggle_mute(&self, _sender: Option<&AnyObject>) {
            with_app(|a| a.toggle_mute());
            refresh();
        }

        #[unsafe(method(toggleStartup:))]
        fn toggle_startup(&self, _sender: Option<&AnyObject>) {
            if let Some(Err(e)) = with_app(|a| a.toggle_start_at_login()) {
                alert("MechKeys couldn't change the login setting", &e);
            }
            refresh();
        }

        #[unsafe(method(toggleAutoUpdate:))]
        fn toggle_auto_update(&self, _sender: Option<&AnyObject>) {
            with_app(|a| a.toggle_auto_update());
            refresh();
        }

        #[unsafe(method(volumeChanged:))]
        fn volume_changed(&self, sender: Option<&AnyObject>) {
            let Some(slider) = sender.and_then(|s| s.downcast_ref::<NSSlider>()) else { return };
            let v = slider.intValue().clamp(0, 100) as u8;
            with_app(|a| a.set_volume(v));
            refresh();
        }

        #[unsafe(method(updateClicked:))]
        fn update_clicked(&self, _sender: Option<&AnyObject>) {
            with_app(|a| a.update_button_clicked());
            refresh();
        }

        #[unsafe(method(openPermissions:))]
        fn open_permissions(&self, _sender: Option<&AnyObject>) {
            super::open_accessibility_settings();
        }

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn menu_item(mtm: MainThreadMarker, target: &Target, title: &str, action: Option<Sel>, key: &str) -> Retained<NSMenuItem> {
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), action, &ns(key)) };
    unsafe { item.setTarget(Some(target)) };
    item
}

pub fn run(app: App) {
    let mtm = MainThreadMarker::new().expect("UI must start on the main thread");
    let nsapp = NSApplication::sharedApplication(mtm);
    nsapp.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let target = Target::new(mtm);
    nsapp.setDelegate(Some(ProtocolObject::from_ref(&*target)));

    // Main menu: gives the settings window the standard ⌘W / ⌘Q shortcuts.
    let main_menu = NSMenu::new(mtm);
    let app_item = NSMenuItem::new(mtm);
    let app_menu = NSMenu::new(mtm);
    app_menu.addItem(&menu_item(mtm, &target, "Quit MechKeys", Some(sel!(quitApp:)), "q"));
    app_item.setSubmenu(Some(&app_menu));
    main_menu.addItem(&app_item);
    let window_item = NSMenuItem::new(mtm);
    let window_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("Window"));
    let close = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns("Close Window"), Some(sel!(performClose:)), &ns("w")) };
    window_menu.addItem(&close);
    window_item.setSubmenu(Some(&window_menu));
    main_menu.addItem(&window_item);
    nsapp.setMainMenu(Some(&main_menu));

    // Menu-bar item.
    let status = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
    if let Some(button) = status.button(mtm) {
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns("keyboard"), Some(&ns("MechKeys")));
        match image {
            Some(img) => {
                img.setTemplate(true);
                button.setImage(Some(&img));
            }
            None => button.setTitle(&ns("MechKeys")),
        }
        button.setToolTip(Some(&ns("MechKeys")));
    }
    let menu = NSMenu::new(mtm);
    menu.addItem(&menu_item(mtm, &target, "Open MechKeys", Some(sel!(openWindow:)), ""));
    menu.addItem(&menu_item(mtm, &target, "Open keyboard pack (.zip)…", Some(sel!(chooseKeyboard:)), ""));
    menu.addItem(&menu_item(mtm, &target, "Open mouse pack (.zip)…", Some(sel!(chooseMouse:)), ""));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let mute_item = menu_item(mtm, &target, "Mute", Some(sel!(toggleMute:)), "");
    menu.addItem(&mute_item);
    let startup_item = menu_item(mtm, &target, "Start at login", Some(sel!(toggleStartup:)), "");
    menu.addItem(&startup_item);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, &target, "Quit MechKeys", Some(sel!(quitApp:)), ""));
    status.setMenu(Some(&menu));

    let first_run = app.settings.keyboard_pack.is_none();
    APP.with(|a| *a.borrow_mut() = Some(app));
    UI.with(|u| {
        let _ = u.set(Ui { target, _status: status, mute_item, startup_item });
    });
    refresh();
    if first_run {
        show_window();
    }
    nsapp.run();
}

fn label(view: &NSView, text: &str, frame: NSRect, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&ns(text), mtm);
    l.setFrame(frame);
    view.addSubview(&l);
    l
}

fn hint(view: &NSView, text: &str, frame: NSRect, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = label(view, text, frame, mtm);
    l.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    l
}

fn heading(view: &NSView, text: &str, y: f64, mtm: MainThreadMarker) {
    let l = label(view, text, rect(LEFT, y, 300.0, 20.0), mtm);
    l.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
}

fn button(view: &NSView, target: &Target, title: &str, action: Sel, frame: NSRect, mtm: MainThreadMarker) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) };
    b.setFrame(frame);
    view.addSubview(&b);
    b
}

fn checkbox(view: &NSView, target: &Target, title: &str, action: Sel, frame: NSRect, mtm: MainThreadMarker) -> Retained<NSButton> {
    let b = unsafe { NSButton::checkboxWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) };
    b.setFrame(frame);
    view.addSubview(&b);
    b
}

fn build_window(mtm: MainThreadMarker, target: &Target) -> Window {
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect(0.0, 0.0, WIDTH, HEIGHT), style, NSBackingStoreType::Buffered, false)
    };
    window.setTitle(&ns("MechKeys"));
    // Keep the window object alive after closing so it can be shown again.
    unsafe { window.setReleasedWhenClosed(false) };
    let view = window.contentView().expect("window has a content view");
    let v = &*view;

    let mut y = HEIGHT - 44.0;
    heading(v, "Sounds", y, mtm);

    y -= 36.0;
    label(v, "Keyboard pack", rect(LEFT, y, 300.0, 20.0), mtm);
    button(v, target, "Choose ZIP", sel!(chooseKeyboard:), rect(BUTTON_X, y - 4.0, 112.0, 28.0), mtm);
    let keyboard_hint = hint(v, "", rect(LEFT, y - 20.0, BUTTON_X - LEFT - 12.0, 18.0), mtm);

    y -= 52.0;
    label(v, "Mouse pack", rect(LEFT, y, 300.0, 20.0), mtm);
    button(v, target, "Choose ZIP", sel!(chooseMouse:), rect(BUTTON_X, y - 4.0, 112.0, 28.0), mtm);
    let mouse_hint = hint(v, "", rect(LEFT, y - 20.0, BUTTON_X - LEFT - 12.0, 18.0), mtm);

    y -= 52.0;
    label(v, "Volume", rect(LEFT, y, 200.0, 20.0), mtm);
    hint(v, "How loud key presses play.", rect(LEFT, y - 20.0, 240.0, 18.0), mtm);
    let volume = unsafe { NSSlider::sliderWithValue_minValue_maxValue_target_action(70.0, 0.0, 100.0, Some(target), Some(sel!(volumeChanged:)), mtm) };
    volume.setFrame(rect(280.0, y - 10.0, WIDTH - 280.0 - 24.0 - 40.0, 24.0));
    volume.setContinuous(true);
    v.addSubview(&volume);
    let volume_value = label(v, "70", rect(WIDTH - 24.0 - 32.0, y - 8.0, 32.0, 20.0), mtm);

    y -= 52.0;
    let mute = checkbox(v, target, "Mute", sel!(toggleMute:), rect(LEFT, y, 300.0, 20.0), mtm);
    hint(v, "Silence key sounds without unloading the pack.", rect(LEFT + 20.0, y - 20.0, 440.0, 18.0), mtm);

    y -= 56.0;
    heading(v, "General", y, mtm);
    y -= 32.0;
    let startup = checkbox(v, target, "Start at login", sel!(toggleStartup:), rect(LEFT, y, 300.0, 20.0), mtm);
    hint(v, "Open MechKeys when you sign in.", rect(LEFT + 20.0, y - 20.0, 440.0, 18.0), mtm);

    y -= 56.0;
    heading(v, "Updates", y, mtm);
    y -= 32.0;
    let auto_update = checkbox(v, target, "Check automatically", sel!(toggleAutoUpdate:), rect(LEFT, y, 300.0, 20.0), mtm);
    hint(v, "Once a day, from GitHub releases.", rect(LEFT + 20.0, y - 20.0, 440.0, 18.0), mtm);
    y -= 48.0;
    label(v, "Update status", rect(LEFT, y, 300.0, 20.0), mtm);
    let update_button = button(v, target, "Check again", sel!(updateClicked:), rect(BUTTON_X, y - 4.0, 112.0, 28.0), mtm);
    let update_text = hint(v, "", rect(LEFT, y - 20.0, BUTTON_X - LEFT - 12.0, 18.0), mtm);

    y -= 56.0;
    heading(v, "About", y, mtm);
    y -= 30.0;
    label(v, &format!("MechKeys {}", crate::app::VERSION), rect(LEFT, y, 300.0, 20.0), mtm);
    hint(v, "Mechanical keyboard sounds from any sound pack.", rect(LEFT, y - 20.0, 440.0, 18.0), mtm);
    y -= 48.0;
    let permission_text = hint(v, "", rect(LEFT, y, BUTTON_X - LEFT - 12.0, 18.0), mtm);
    let permission_button = button(v, target, "Open Settings", sel!(openPermissions:), rect(BUTTON_X, y - 6.0, 112.0, 28.0), mtm);

    window.center();
    Window {
        window,
        keyboard_hint,
        mouse_hint,
        volume,
        volume_value,
        mute,
        startup,
        auto_update,
        update_text,
        update_button,
        permission_text,
        permission_button,
    }
}

#[allow(deprecated)]
fn activate(mtm: MainThreadMarker) {
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
}

fn show_window() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    UI.with(|u| {
        let Some(ui) = u.get() else { return };
        WINDOW.with(|w| {
            let win = w.get_or_init(|| build_window(mtm, &ui.target));
            activate(mtm);
            win.window.makeKeyAndOrderFront(None);
            // Menu-bar apps can otherwise open the window behind the frontmost app.
            win.window.orderFrontRegardless();
        });
    });
    refresh();
}

fn state(on: bool) -> isize {
    if on { NSControlStateValueOn } else { NSControlStateValueOff }
}

/// Copy App state into the menu and (if it exists) the window.
fn refresh() {
    APP.with(|a| {
        let Ok(guard) = a.try_borrow() else { return };
        let Some(app) = guard.as_ref() else { return };
        UI.with(|u| {
            if let Some(ui) = u.get() {
                ui.mute_item.setState(state(app.settings.muted));
                ui.startup_item.setState(state(app.settings.start_at_login));
            }
        });
        WINDOW.with(|w| {
            let Some(win) = w.get() else { return };
            win.keyboard_hint.setStringValue(&ns(&app.pack_hint(SLOT_KEYBOARD)));
            win.mouse_hint.setStringValue(&ns(&app.pack_hint(SLOT_MOUSE)));
            win.volume.setIntValue(app.settings.volume as i32);
            win.volume_value.setStringValue(&ns(&app.settings.volume.to_string()));
            win.mute.setState(state(app.settings.muted));
            win.startup.setState(state(app.settings.start_at_login));
            win.auto_update.setState(state(app.settings.auto_update));
            win.update_text.setStringValue(&ns(&app.update_text()));
            win.update_button.setTitle(&ns(app.update_button_title()));
            let listening = super::is_listening();
            win.permission_text.setStringValue(&ns(if listening {
                "Listening for key presses."
            } else {
                "Needs Accessibility permission in System Settings > Privacy & Security."
            }));
            win.permission_button.setHidden(listening);
        });
    });
}

fn alert(title: &str, text: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    activate(mtm);
    let a = NSAlert::new(mtm);
    a.setMessageText(&ns(title));
    a.setInformativeText(&ns(text));
    a.runModal();
}

/// Show the permission alert on the main thread without holding the App borrow.
pub fn post_permission_alert() {
    extern "C" fn show(_: *mut std::ffi::c_void) {
        show_permission_alert();
    }
    unsafe extern "C" {
        static _dispatch_main_q: std::ffi::c_void;
        fn dispatch_async_f(queue: *const std::ffi::c_void, context: *mut std::ffi::c_void, work: extern "C" fn(*mut std::ffi::c_void));
    }
    unsafe { dispatch_async_f(&_dispatch_main_q, std::ptr::null_mut(), show) };
}

fn show_permission_alert() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    activate(mtm);
    let a = NSAlert::new(mtm);
    a.setMessageText(&ns("Allow MechKeys to hear your keys"));
    a.setInformativeText(&ns(
        "Key sounds need Accessibility permission. Turn on MechKeys in System Settings > Privacy & Security > Accessibility. \
         Sounds start within a few seconds, no restart needed.\n\nIf MechKeys is already listed but sounds don't play, select it, \
         click \u{2212} to remove it, then click + and add MechKeys from Applications again (an updated app needs its entry refreshed).",
    ));
    a.addButtonWithTitle(&ns("Open Accessibility Settings"));
    a.addButtonWithTitle(&ns("Later"));
    if a.runModal() == NSAlertFirstButtonReturn {
        super::open_accessibility_settings();
    }
}

fn choose_pack(slot: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    activate(mtm);
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&ns(if slot == SLOT_MOUSE {
        "Choose a mouse sound pack (.zip). Don't unzip it."
    } else {
        "Choose a keyboard sound pack (.zip). Don't unzip it."
    })));
    // No App borrow is held while the modal panel runs its own event loop.
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
    let result = with_app(|a| a.load_pack(slot, &path));
    refresh();
    if let Some(Err(e)) = result {
        alert("MechKeys couldn't load that sound pack", &format!("{}\n\n{e}", path.display()));
    }
}
