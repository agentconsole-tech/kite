//! Key types for the GPUI port of Lapce's keymap engine, plus the GPUI `Keystroke` adapter.
//!
//! The enums have the same names and shape as the winit types `lapce-app/src/keypress*` uses
//! (`Key::Named(NamedKey::X)`, `Key::Character(..)`, `PhysicalKey::Code(KeyCode::X)`), restricted to
//! the variants Lapce references, so the keymap code ports with import changes only.
//!
//! ## The adapter's one hard problem: Shift folding (gap G27)
//! winit reports `shift+9` as key_without_modifiers `"9"` + SHIFT; Lapce keymaps are written that
//! way (`shift+;`, `shift+4`, `[ shift+9`, ...). GPUI on macOS folds Shift into the character for
//! non-letters: the same press arrives as key `"("` with `shift = false` (gpui-pre-macos
//! events.rs `parse_keystroke`). Which base key produced `"("` depends on the keyboard layout, so
//! the adapter uses a [`ShiftMap`] built from the OS layout (macOS: `UCKeyTranslate`, the same call
//! GPUI uses) to restore `("9", SHIFT)`.

use std::collections::HashMap;

pub use smol_str::SmolStr;

bitflags::bitflags! {
    /// Same bits as `floem::keyboard::Modifiers`.
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Modifiers: u32 {
        const SHIFT = 0b100;
        const CONTROL = 0b100 << 3;
        const ALT = 0b100 << 6;
        const META = 0b100 << 9;
        const ALTGR = 0b100 << 12;
    }
}

impl Modifiers {
    pub fn shift(&self) -> bool {
        self.intersects(Self::SHIFT)
    }
    pub fn control(&self) -> bool {
        self.intersects(Self::CONTROL)
    }
    pub fn alt(&self) -> bool {
        self.intersects(Self::ALT)
    }
    pub fn meta(&self) -> bool {
        self.intersects(Self::META)
    }
    pub fn altgr(&self) -> bool {
        self.intersects(Self::ALTGR)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Named(NamedKey),
    Character(SmolStr),
    Unidentified(NativeKey),
    Dead(Option<char>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NativeKey {
    Unidentified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NativeKeyCode {
    Unidentified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhysicalKey {
    Code(KeyCode),
    Unidentified(NativeKeyCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyLocation {
    Standard,
    Left,
    Right,
    Numpad,
}

macro_rules! simple_enum {
    ($name:ident { $($v:ident),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($v),* }
    };
}

// exactly the NamedKey variants referenced by lapce-app/src/keypress*
simple_enum!(NamedKey {
    Again,
    Alt,
    AltGraph,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Backspace,
    CapsLock,
    ContextMenu,
    Control,
    Convert,
    Copy,
    Cut,
    Delete,
    Eject,
    End,
    Enter,
    Escape,
    F1,
    F10,
    F11,
    F12,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    Find,
    Fn,
    FnLock,
    Help,
    Hiragana,
    Home,
    Hyper,
    Insert,
    Katakana,
    MediaPlayPause,
    MediaStop,
    Meta,
    NonConvert,
    NumLock,
    Open,
    PageDown,
    PageUp,
    Paste,
    Pause,
    Power,
    PrintScreen,
    Props,
    ScrollLock,
    Select,
    Shift,
    Space,
    Super,
    Tab,
    Undo,
    WakeUp,
});

// exactly the KeyCode variants referenced by lapce-app/src/keypress*
simple_enum!(KeyCode {
    Abort,
    Again,
    AltLeft,
    AltRight,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    AudioVolumeDown,
    AudioVolumeMute,
    AudioVolumeUp,
    Backquote,
    Backslash,
    Backspace,
    BracketLeft,
    BracketRight,
    BrowserBack,
    BrowserFavorites,
    BrowserForward,
    BrowserHome,
    BrowserRefresh,
    BrowserSearch,
    BrowserStop,
    CapsLock,
    Comma,
    ContextMenu,
    ControlLeft,
    ControlRight,
    Convert,
    Copy,
    Cut,
    Delete,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Eject,
    End,
    Enter,
    Equal,
    Escape,
    F1,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F2,
    F20,
    F21,
    F22,
    F23,
    F24,
    F25,
    F26,
    F27,
    F28,
    F29,
    F3,
    F30,
    F31,
    F32,
    F33,
    F34,
    F35,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    Find,
    Fn,
    FnLock,
    Help,
    Hiragana,
    Home,
    Hyper,
    Insert,
    IntlBackslash,
    IntlRo,
    IntlYen,
    KanaMode,
    Katakana,
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Lang1,
    Lang2,
    Lang3,
    Lang4,
    Lang5,
    LaunchApp1,
    LaunchApp2,
    LaunchMail,
    MediaPlayPause,
    MediaSelect,
    MediaStop,
    MediaTrackNext,
    MediaTrackPrevious,
    Meta,
    Minus,
    NonConvert,
    NumLock,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadBackspace,
    NumpadClear,
    NumpadClearEntry,
    NumpadComma,
    NumpadDecimal,
    NumpadDivide,
    NumpadEnter,
    NumpadEqual,
    NumpadHash,
    NumpadMemoryAdd,
    NumpadMemoryClear,
    NumpadMemoryRecall,
    NumpadMemoryStore,
    NumpadMemorySubtract,
    NumpadMultiply,
    NumpadParenLeft,
    NumpadParenRight,
    NumpadStar,
    NumpadSubtract,
    Open,
    PageDown,
    PageUp,
    Paste,
    Pause,
    Period,
    Power,
    PrintScreen,
    Props,
    Quote,
    Resume,
    ScrollLock,
    Select,
    Semicolon,
    ShiftLeft,
    ShiftRight,
    Slash,
    Sleep,
    Space,
    SuperLeft,
    SuperRight,
    Suspend,
    Tab,
    Turbo,
    Undo,
    WakeUp,
});

/// Layout table: shifted character → base character of the same physical key
/// (US: "(" → "9", ":" → ";", "|" → "\\").
#[derive(Debug, Clone, Default)]
pub struct ShiftMap {
    pub shifted_to_base: HashMap<String, String>,
    pub base_to_shifted: HashMap<String, String>,
}

impl ShiftMap {
    /// The cached table for the current layout (built on first use).
    ///
    /// macOS aborts the process if Text Input Source APIs run on two threads at once, and a UI
    /// app must call them on the main thread (gap G29). So the table is built once, cached, and
    /// rebuilt only via [`ShiftMap::refresh`], which the app calls on the main thread at startup and
    /// from GPUI's keyboard-layout-changed callback.
    pub fn current() -> Self {
        let mut cache = CACHE.lock().unwrap();
        cache.get_or_insert_with(Self::build).clone()
    }

    /// Rebuild from the OS layout. Call on the main thread.
    pub fn refresh() -> Self {
        let map = Self::build();
        *CACHE.lock().unwrap() = Some(map.clone());
        map
    }

    fn build() -> Self {
        Self::from_pairs(platform::layout_pairs())
    }

    /// A table from (base, shifted) pairs (letters are skipped: GPUI keeps their Shift flag).
    pub fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        let mut map = Self::default();
        for (base, shifted) in pairs {
            if base.is_empty() || shifted.is_empty() || base == shifted {
                continue;
            }
            // letters keep their Shift flag in GPUI (key "a" + shift), so only map non-letters
            if base.chars().all(|c| c.is_ascii_lowercase()) {
                continue;
            }
            map.shifted_to_base
                .entry(shifted.clone())
                .or_insert(base.clone());
            map.base_to_shifted.entry(base).or_insert(shifted);
        }
        map
    }
}

static CACHE: std::sync::Mutex<Option<ShiftMap>> = std::sync::Mutex::new(None);

/// GPUI's macOS key names → Lapce `NamedKey` (names from gpui-pre-macos events.rs).
fn named(key: &str) -> Option<NamedKey> {
    Some(match key {
        "enter" => NamedKey::Enter,
        "escape" => NamedKey::Escape,
        "backspace" => NamedKey::Backspace,
        "tab" => NamedKey::Tab,
        "space" => NamedKey::Space,
        "up" => NamedKey::ArrowUp,
        "down" => NamedKey::ArrowDown,
        "left" => NamedKey::ArrowLeft,
        "right" => NamedKey::ArrowRight,
        "pageup" => NamedKey::PageUp,
        "pagedown" => NamedKey::PageDown,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "delete" => NamedKey::Delete,
        "insert" => NamedKey::Insert,
        "f1" => NamedKey::F1,
        "f2" => NamedKey::F2,
        "f3" => NamedKey::F3,
        "f4" => NamedKey::F4,
        "f5" => NamedKey::F5,
        "f6" => NamedKey::F6,
        "f7" => NamedKey::F7,
        "f8" => NamedKey::F8,
        "f9" => NamedKey::F9,
        "f10" => NamedKey::F10,
        "f11" => NamedKey::F11,
        "f12" => NamedKey::F12,
        _ => return None,
    })
}

/// What Lapce's `KeyPressData::keypress()` extracted from a winit event, rebuilt from GPUI.
pub struct Converted {
    pub logical: Key,
    pub key_without_modifiers: Key,
    pub physical: PhysicalKey,
    pub location: KeyLocation,
    pub repeat: bool,
    pub mods: Modifiers,
}

pub fn from_gpui(
    ks: &gpui::Keystroke,
    is_held: bool,
    shift_map: &ShiftMap,
) -> Converted {
    let m = &ks.modifiers;
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::CONTROL, m.control);
    mods.set(Modifiers::ALT, m.alt);
    mods.set(Modifiers::SHIFT, m.shift);
    mods.set(Modifiers::META, m.platform);

    // GPUI has no scan codes: Lapce only uses physical keys for non-ASCII characters (which no
    // binding can match today) and for `[..]` bindings (unparsable today, see G28).
    let physical = PhysicalKey::Unidentified(NativeKeyCode::Unidentified);

    let (logical, without) = if let Some(n) = named(&ks.key) {
        (Key::Named(n), Key::Named(n))
    } else if !m.shift
        && let Some(base) = shift_map.shifted_to_base.get(&ks.key)
    {
        // undo GPUI's Shift folding: "(" → ("9", SHIFT), logical stays "("
        mods.set(Modifiers::SHIFT, true);
        (
            Key::Character(ks.key.as_str().into()),
            Key::Character(base.as_str().into()),
        )
    } else {
        let logical = ks
            .key_char
            .clone()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| ks.key.clone());
        (
            Key::Character(logical.into()),
            Key::Character(ks.key.as_str().into()),
        )
    };

    Converted {
        logical,
        key_without_modifiers: without,
        physical,
        location: KeyLocation::Standard,
        repeat: is_held,
        mods,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    //! Same OS calls GPUI uses for keystrokes (gpui-pre-macos events.rs `chars_for_modified_key`),
    //! applied to every key code, so the table agrees with what GPUI reports.
    use std::ffi::c_void;

    type CFDataRef = *const c_void;
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(
            source: *mut c_void,
            key: *const c_void,
        ) -> *mut c_void;
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;
        fn UCKeyTranslate(
            layout: *const c_void,
            code: u16,
            action: u16,
            modifiers: u32,
            keyboard_type: u32,
            options: u32,
            dead_key_state: *mut u32,
            max_len: usize,
            actual_len: *mut usize,
            chars: *mut u16,
        ) -> i32;
        fn LMGetKbdType() -> u8;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
        fn CFRelease(cf: *const c_void);
    }

    const SHIFT_MOD: u32 = 2; // shiftKey >> 8

    pub fn layout_pairs() -> Vec<(String, String)> {
        let mut out = Vec::new();
        unsafe {
            let source = TISCopyCurrentKeyboardLayoutInputSource();
            if source.is_null() {
                return out;
            }
            let data =
                TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)
                    as CFDataRef;
            if !data.is_null() {
                let layout = CFDataGetBytePtr(data) as *const c_void;
                let kbd = LMGetKbdType() as u32;
                let tr = |code: u16, mods: u32| {
                    let mut dead = 0u32;
                    let mut buf = [0u16; 4];
                    let mut len = 0usize;
                    UCKeyTranslate(
                        layout,
                        code,
                        0,
                        mods,
                        kbd,
                        0,
                        &mut dead,
                        4,
                        &mut len,
                        buf.as_mut_ptr(),
                    );
                    if dead != 0 {
                        UCKeyTranslate(
                            layout,
                            49,
                            0,
                            mods,
                            kbd,
                            0,
                            &mut dead,
                            4,
                            &mut len,
                            buf.as_mut_ptr(),
                        );
                    }
                    String::from_utf16(&buf[..len]).unwrap_or_default()
                };
                for code in 0u16..128 {
                    let base = tr(code, 0);
                    let shifted = tr(code, SHIFT_MOD);
                    if base.chars().count() == 1
                        && shifted.chars().count() == 1
                        && !base.chars().next().unwrap().is_control()
                    {
                        out.push((base, shifted));
                    }
                }
            }
            CFRelease(source);
        }
        out
    }
}

/// The US layout's (base, shifted) pairs for the non-letter keys.
///
/// GPUI on Linux (`keystroke_from_xkb`) and Windows (`get_keystroke_key`) folds Shift into
/// symbols exactly like macOS (`shift+9` arrives as `"("` with shift off), so those platforms need
/// a table too. Until it is read from the OS layout (xkb keymap / `ToUnicodeEx`), they use the US
/// one: right for US and US-like layouts; on others a binding written as `shift+<key>` for a key
/// whose shifted symbol differs from US doesn't match (the same symbol binding, e.g. `(`, does).
pub fn us_layout_pairs() -> Vec<(String, String)> {
    const PAIRS: &[(&str, &str)] = &[
        ("`", "~"),
        ("1", "!"),
        ("2", "@"),
        ("3", "#"),
        ("4", "$"),
        ("5", "%"),
        ("6", "^"),
        ("7", "&"),
        ("8", "*"),
        ("9", "("),
        ("0", ")"),
        ("-", "_"),
        ("=", "+"),
        ("[", "{"),
        ("]", "}"),
        ("\\", "|"),
        (";", ":"),
        ("'", "\""),
        (",", "<"),
        (".", ">"),
        ("/", "?"),
    ];
    PAIRS
        .iter()
        .map(|(b, s)| (b.to_string(), s.to_string()))
        .collect()
}

#[cfg(not(target_os = "macos"))]
mod platform {
    // TODO(10.3): read the OS layout (Linux: the xkb keymap GPUI gets from the compositor / X11;
    // Windows: `ToUnicodeEx` over VK codes) instead of assuming US.
    pub fn layout_pairs() -> Vec<(String, String)> {
        super::us_layout_pairs()
    }
}

/// Floem `KeyEvent` (winit's key event + modifiers), rebuilt from a GPUI key-down. Lapce's
/// terminal reads `key.key.logical_key` and `key.modifiers` to encode escape sequences.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub key: WinitKeyEvent,
    pub modifiers: Modifiers,
}

/// The fields of `winit::event::KeyEvent` that Lapce reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WinitKeyEvent {
    pub physical_key: PhysicalKey,
    pub logical_key: Key,
    pub text: Option<SmolStr>,
    pub location: KeyLocation,
    pub repeat: bool,
    key_without_modifiers: Key,
}

impl WinitKeyEvent {
    /// winit `KeyEventExtModifierSupplement::key_without_modifiers`.
    pub fn key_without_modifiers(&self) -> Key {
        self.key_without_modifiers.clone()
    }
}

impl KeyEvent {
    pub fn from_gpui(ev: &gpui::KeyDownEvent, shift_map: &ShiftMap) -> Self {
        let c = from_gpui(&ev.keystroke, ev.is_held, shift_map);
        KeyEvent {
            key: WinitKeyEvent {
                physical_key: c.physical,
                logical_key: c.logical,
                text: ev.keystroke.key_char.as_deref().map(SmolStr::from),
                location: c.location,
                repeat: c.repeat,
                key_without_modifiers: c.key_without_modifiers,
            },
            modifiers: c.mods,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key-down as GPUI's Linux / Windows backends report it: Shift folded into symbols.
    fn folded(key: &str, ctrl: bool) -> gpui::Keystroke {
        gpui::Keystroke {
            modifiers: gpui::Modifiers {
                control: ctrl,
                ..Default::default()
            },
            key: key.into(),
            key_char: Some(key.into()),
        }
    }

    #[test]
    fn us_table_restores_shift_for_folded_symbols() {
        let map = ShiftMap::from_pairs(us_layout_pairs());
        assert_eq!(map.shifted_to_base.len(), 21);
        for (base, shifted) in us_layout_pairs() {
            let c = from_gpui(&folded(&shifted, false), false, &map);
            assert_eq!(c.key_without_modifiers, Key::Character(base.as_str().into()));
            assert_eq!(c.logical, Key::Character(shifted.as_str().into()));
            assert_eq!(c.mods, Modifiers::SHIFT, "{shifted}");
        }
        // ctrl+shift+9 (folded to ctrl + "(") keeps ctrl
        let c = from_gpui(&folded("(", true), false, &map);
        assert_eq!(c.key_without_modifiers, Key::Character("9".into()));
        assert_eq!(c.mods, Modifiers::SHIFT | Modifiers::CONTROL);
        // unshifted symbols and letters are untouched
        let c = from_gpui(&folded("9", false), false, &map);
        assert_eq!(c.key_without_modifiers, Key::Character("9".into()));
        assert!(c.mods.is_empty());
        let c = from_gpui(&folded("a", false), false, &map);
        assert!(c.mods.is_empty());
    }
}
