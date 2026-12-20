//! One table describing every key/button MechKeys knows about.
//!
//! Each row links the pack name (W3C `KeyboardEvent.code`, used by v2 packs), the legacy
//! numeric code (used by v1 packs: PC set-1 scancodes, `0xE000 |` for extended keys), the
//! macOS virtual keycode and the Windows virtual-key code. Platform hooks only ever turn a
//! raw code into an index into this table — no keyboard-layout lookups happen anywhere.

pub type Code = u8;

pub struct KeyDef {
    pub name: &'static str,
    pub legacy: u16,
    pub mac: u16,
    pub win: u16,
}

const NONE: u16 = 0xFFFF;

macro_rules! keys {
    ($($name:literal, $legacy:expr, $mac:expr, $win:expr;)*) => {
        pub const KEYS: &[KeyDef] = &[$(KeyDef { name: $name, legacy: $legacy, mac: $mac, win: $win }),*];
    };
}

keys! {
    "Escape", 0x01, 0x35, 0x1B;
    "Digit1", 0x02, 0x12, 0x31;
    "Digit2", 0x03, 0x13, 0x32;
    "Digit3", 0x04, 0x14, 0x33;
    "Digit4", 0x05, 0x15, 0x34;
    "Digit5", 0x06, 0x17, 0x35;
    "Digit6", 0x07, 0x16, 0x36;
    "Digit7", 0x08, 0x1A, 0x37;
    "Digit8", 0x09, 0x1C, 0x38;
    "Digit9", 0x0A, 0x19, 0x39;
    "Digit0", 0x0B, 0x1D, 0x30;
    "Minus", 0x0C, 0x1B, 0xBD;
    "Equal", 0x0D, 0x18, 0xBB;
    "Backspace", 0x0E, 0x33, 0x08;
    "Tab", 0x0F, 0x30, 0x09;
    "KeyQ", 0x10, 0x0C, 0x51;
    "KeyW", 0x11, 0x0D, 0x57;
    "KeyE", 0x12, 0x0E, 0x45;
    "KeyR", 0x13, 0x0F, 0x52;
    "KeyT", 0x14, 0x11, 0x54;
    "KeyY", 0x15, 0x10, 0x59;
    "KeyU", 0x16, 0x20, 0x55;
    "KeyI", 0x17, 0x22, 0x49;
    "KeyO", 0x18, 0x1F, 0x4F;
    "KeyP", 0x19, 0x23, 0x50;
    "BracketLeft", 0x1A, 0x21, 0xDB;
    "BracketRight", 0x1B, 0x1E, 0xDD;
    "Enter", 0x1C, 0x24, 0x0D;
    "ControlLeft", 0x1D, 0x3B, 0xA2;
    "KeyA", 0x1E, 0x00, 0x41;
    "KeyS", 0x1F, 0x01, 0x53;
    "KeyD", 0x20, 0x02, 0x44;
    "KeyF", 0x21, 0x03, 0x46;
    "KeyG", 0x22, 0x05, 0x47;
    "KeyH", 0x23, 0x04, 0x48;
    "KeyJ", 0x24, 0x26, 0x4A;
    "KeyK", 0x25, 0x28, 0x4B;
    "KeyL", 0x26, 0x25, 0x4C;
    "Semicolon", 0x27, 0x29, 0xBA;
    "Quote", 0x28, 0x27, 0xDE;
    "Backquote", 0x29, 0x32, 0xC0;
    "ShiftLeft", 0x2A, 0x38, 0xA0;
    "Backslash", 0x2B, 0x2A, 0xDC;
    "KeyZ", 0x2C, 0x06, 0x5A;
    "KeyX", 0x2D, 0x07, 0x58;
    "KeyC", 0x2E, 0x08, 0x43;
    "KeyV", 0x2F, 0x09, 0x56;
    "KeyB", 0x30, 0x0B, 0x42;
    "KeyN", 0x31, 0x2D, 0x4E;
    "KeyM", 0x32, 0x2E, 0x4D;
    "Comma", 0x33, 0x2B, 0xBC;
    "Period", 0x34, 0x2F, 0xBE;
    "Slash", 0x35, 0x2C, 0xBF;
    "ShiftRight", 0x36, 0x3C, 0xA1;
    "NumpadMultiply", 0x37, 0x43, 0x6A;
    "AltLeft", 0x38, 0x3A, 0xA4;
    "Space", 0x39, 0x31, 0x20;
    "CapsLock", 0x3A, 0x39, 0x14;
    "F1", 0x3B, 0x7A, 0x70;
    "F2", 0x3C, 0x78, 0x71;
    "F3", 0x3D, 0x63, 0x72;
    "F4", 0x3E, 0x76, 0x73;
    "F5", 0x3F, 0x60, 0x74;
    "F6", 0x40, 0x61, 0x75;
    "F7", 0x41, 0x62, 0x76;
    "F8", 0x42, 0x64, 0x77;
    "F9", 0x43, 0x65, 0x78;
    "F10", 0x44, 0x6D, 0x79;
    "NumLock", 0x45, 0x47, 0x90;
    "ScrollLock", 0x46, NONE, 0x91;
    "Numpad7", 0x47, 0x59, 0x67;
    "Numpad8", 0x48, 0x5B, 0x68;
    "Numpad9", 0x49, 0x5C, 0x69;
    "NumpadSubtract", 0x4A, 0x4E, 0x6D;
    "Numpad4", 0x4B, 0x56, 0x64;
    "Numpad5", 0x4C, 0x57, 0x65;
    "Numpad6", 0x4D, 0x58, 0x66;
    "NumpadAdd", 0x4E, 0x45, 0x6B;
    "Numpad1", 0x4F, 0x53, 0x61;
    "Numpad2", 0x50, 0x54, 0x62;
    "Numpad3", 0x51, 0x55, 0x63;
    "Numpad0", 0x52, 0x52, 0x60;
    "NumpadDecimal", 0x53, 0x41, 0x6E;
    "IntlBackslash", 0x56, 0x0A, 0xE2;
    "F11", 0x57, 0x67, 0x7A;
    "F12", 0x58, 0x6F, 0x7B;
    "NumpadEqual", 0x59, 0x51, NONE;
    "NumpadEnter", 0xE01C, 0x4C, NONE;
    "ControlRight", 0xE01D, 0x3E, 0xA3;
    "NumpadDivide", 0xE035, 0x4B, 0x6F;
    "PrintScreen", 0xE037, NONE, 0x2C;
    "AltRight", 0xE038, 0x3D, 0xA5;
    "Pause", 0x0E45, NONE, 0x13;
    "Home", 0xE047, 0x73, 0x24;
    "ArrowUp", 0xE048, 0x7E, 0x26;
    "PageUp", 0xE049, 0x74, 0x21;
    "ArrowLeft", 0xE04B, 0x7B, 0x25;
    "ArrowRight", 0xE04D, 0x7C, 0x27;
    "End", 0xE04F, 0x77, 0x23;
    "ArrowDown", 0xE050, 0x7D, 0x28;
    "PageDown", 0xE051, 0x79, 0x22;
    "Insert", 0xE052, 0x72, 0x2D;
    "Delete", 0xE053, 0x75, 0x2E;
    "MetaLeft", 0xE05B, 0x37, 0x5B;
    "MetaRight", 0xE05C, 0x36, 0x5C;
    "ContextMenu", 0xE05D, 0x6E, 0x5D;
    "MouseLeft", NONE, NONE, NONE;
    "MouseRight", NONE, NONE, NONE;
    "MouseMiddle", NONE, NONE, NONE;
    "MouseBack", NONE, NONE, NONE;
    "MouseForward", NONE, NONE, NONE;
    "MouseWheelUp", NONE, NONE, NONE;
    "MouseWheelDown", NONE, NONE, NONE;
}

pub const COUNT: usize = KEYS.len();
const _: () = assert!(COUNT <= 128, "held-key bitset holds 128 codes");

/// Look up a code by its pack name. Called only while loading packs.
pub fn by_name(name: &str) -> Option<Code> {
    KEYS.iter().position(|k| k.name == name).map(|i| i as Code)
}

const fn find(name: &str) -> Code {
    let mut i = 0;
    while i < KEYS.len() {
        if const_eq(KEYS[i].name, name) {
            return i as Code;
        }
        i += 1;
    }
    panic!("unknown key name");
}

const fn const_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub const MOUSE_LEFT: Code = find("MouseLeft");
pub const MOUSE_RIGHT: Code = find("MouseRight");
pub const MOUSE_MIDDLE: Code = find("MouseMiddle");
pub const MOUSE_BACK: Code = find("MouseBack");
pub const MOUSE_FORWARD: Code = find("MouseForward");
pub const WHEEL_UP: Code = find("MouseWheelUp");
pub const WHEEL_DOWN: Code = find("MouseWheelDown");
pub const CAPS_LOCK: Code = find("CapsLock");
pub const ENTER: Code = find("Enter");
pub const NUMPAD_ENTER: Code = find("NumpadEnter");

pub fn is_mouse(code: Code) -> bool {
    code >= MOUSE_LEFT
}

static MAC_TABLE: [Code; 128] = build_table(true);
static WIN_TABLE: [Code; 256] = build_table(false);

const fn build_table<const N: usize>(mac: bool) -> [Code; N] {
    let mut table = [Code::MAX; N];
    let mut i = 0;
    while i < KEYS.len() {
        let raw = if mac { KEYS[i].mac } else { KEYS[i].win };
        if raw != NONE {
            table[raw as usize] = i as Code;
        }
        i += 1;
    }
    table
}

/// Map a macOS virtual keycode (CGEvent field 9) to a code.
#[allow(dead_code)]
pub fn from_mac(vk: u16) -> Option<Code> {
    MAC_TABLE.get(vk as usize).copied().filter(|&c| c != Code::MAX)
}

/// Map a Windows low-level hook key to a code. `extended` is LLKHF_EXTENDED.
#[allow(dead_code)]
pub fn from_win(vk: u32, extended: bool) -> Option<Code> {
    if vk == 0x0D && extended {
        return Some(NUMPAD_ENTER);
    }
    // With NumLock off the numpad reports navigation keys without the extended flag.
    let vk = if !extended {
        match vk {
            0x24 => 0x67, // Home   -> Numpad7
            0x26 => 0x68, // Up     -> Numpad8
            0x21 => 0x69, // PageUp -> Numpad9
            0x25 => 0x64, // Left   -> Numpad4
            0x0C => 0x65, // Clear  -> Numpad5
            0x27 => 0x66, // Right  -> Numpad6
            0x23 => 0x61, // End    -> Numpad1
            0x28 => 0x62, // Down   -> Numpad2
            0x22 => 0x63, // PageDn -> Numpad3
            0x2D => 0x60, // Insert -> Numpad0
            0x2E => 0x6E, // Delete -> NumpadDecimal
            other => other,
        }
    } else {
        vk
    };
    // Generic modifier VKs (rare in LL hooks) fall back to the left-hand key.
    let vk = match vk {
        0x10 => 0xA0,
        0x11 => 0xA2,
        0x12 => 0xA4,
        other => other,
    };
    WIN_TABLE.get(vk as usize).copied().filter(|&c| c != Code::MAX)
}

/// Map a v1 pack numeric code to a code.
pub fn from_legacy(raw: u16) -> Option<Code> {
    KEYS.iter().position(|k| k.legacy == raw).map(|i| i as Code)
}

/// Pick the code whose sound should stand in for `code` when a pack doesn't define it.
pub fn fallback_chain(code: Code) -> [Option<Code>; 2] {
    let name = KEYS[code as usize].name;
    let sibling = if let Some(base) = name.strip_suffix("Right") {
        by_name(&format!("{base}Left"))
    } else if let Some(d) = name.strip_prefix("Numpad").filter(|d| d.len() == 1) {
        by_name(&format!("Digit{d}"))
    } else {
        match name {
            "NumpadEnter" => Some(ENTER),
            "NumpadAdd" | "NumpadEqual" => by_name("Equal"),
            "NumpadSubtract" => by_name("Minus"),
            "NumpadDivide" => by_name("Slash"),
            "NumpadDecimal" => by_name("Period"),
            "NumpadMultiply" => by_name("Digit8"),
            "ContextMenu" | "MetaLeft" => by_name("AltLeft"),
            "MouseBack" | "MouseForward" => Some(MOUSE_MIDDLE),
            _ => None,
        }
    };
    let second = match name {
        "MetaRight" => by_name("AltLeft"),
        _ => None,
    };
    [sibling, second]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_raw_codes_are_unique() {
        for (i, a) in KEYS.iter().enumerate() {
            for b in &KEYS[i + 1..] {
                assert_ne!(a.name, b.name);
                if a.legacy != NONE {
                    assert_ne!(a.legacy, b.legacy, "{} / {}", a.name, b.name);
                }
                if a.mac != NONE {
                    assert_ne!(a.mac, b.mac, "{} / {}", a.name, b.name);
                }
                if a.win != NONE {
                    assert_ne!(a.win, b.win, "{} / {}", a.name, b.name);
                }
            }
        }
    }

    #[test]
    fn platform_lookups() {
        assert_eq!(KEYS[from_mac(0x00).unwrap() as usize].name, "KeyA");
        assert_eq!(KEYS[from_mac(0x31).unwrap() as usize].name, "Space");
        assert_eq!(KEYS[from_win(0x41, false).unwrap() as usize].name, "KeyA");
        assert_eq!(from_win(0x0D, true), Some(NUMPAD_ENTER));
        assert_eq!(KEYS[from_win(0x24, false).unwrap() as usize].name, "Numpad7");
        assert_eq!(KEYS[from_win(0x24, true).unwrap() as usize].name, "Home");
        assert_eq!(KEYS[from_legacy(57416).unwrap() as usize].name, "ArrowUp");
        assert!(from_mac(0x7F).is_none());
    }

    #[test]
    fn fallbacks() {
        assert_eq!(fallback_chain(by_name("ShiftRight").unwrap())[0], by_name("ShiftLeft"));
        assert_eq!(fallback_chain(by_name("Numpad3").unwrap())[0], by_name("Digit3"));
        assert!(is_mouse(WHEEL_DOWN) && !is_mouse(by_name("ContextMenu").unwrap()));
    }
}
