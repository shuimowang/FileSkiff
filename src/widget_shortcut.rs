//! A single opt-in hotkey owned by the desktop process. No keyboard hook.
//! A disabled desktop, an empty shortcut and ordinary scoped sessions never
//! take a key. Registration is released by Drop or process termination.
use crate::i18n::t;
use std::ptr::null_mut;
use windows_sys::{
    Win32::{
        Foundation::HWND,
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
                VK_F1, VK_SPACE,
            },
            WindowsAndMessaging::{GetPropW, RemovePropW, SetPropW},
        },
    },
    core::w,
};

pub(crate) const RECOMMENDED: &str = "Ctrl+Alt+Space";
pub(crate) const ID: i32 = 0x4853;
const STATUS: *const u16 = w!("FileSkiff.WidgetShortcut.1");
const OCCUPIED: usize = 1;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) struct Chord {
    mods: u32,
    key: u32,
}

fn invalid() -> String {
    t(
        "请组合使用 Ctrl、Alt、Shift 中的两个键和字母、数字、空格或功能键。",
        "Use two modifiers from Ctrl, Alt and Shift with a letter, number, Space or function key.",
    )
    .into()
}
pub(crate) fn conflict() -> String {
    t(
        "这个快捷键已被占用，请换一个。",
        "This shortcut is already in use. Choose another.",
    )
    .into()
}

pub(crate) fn parse(raw: &str) -> Result<Option<Chord>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    let mut tail = raw;
    let mut mods = 0u32;
    for (part, flag) in [
        ("Ctrl+", MOD_CONTROL),
        ("Alt+", MOD_ALT),
        ("Shift+", MOD_SHIFT),
    ] {
        if let Some(s) = tail.strip_prefix(part) {
            mods |= flag;
            tail = s
        }
    }
    if raw == "Ctrl+Shift+O" {
        return Err(conflict());
    }
    if matches!(tail, "F12") || raw == "Ctrl+Alt+F4" {
        return Err(t(
            "该组合键由 Windows 使用，请换一个。",
            "Windows uses this shortcut. Try another.",
        )
        .into());
    }
    if mods.count_ones() < 2 {
        return Err(invalid());
    }
    let key = match tail.as_bytes() {
        [c] if c.is_ascii_uppercase() || c.is_ascii_digit() => u32::from(*c),
        b"Space" => u32::from(VK_SPACE),
        [b'F', n, ..] if (b'1'..=b'9').contains(n) => {
            let f = tail[1..]
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=24).contains(n))
                .ok_or_else(invalid)?;
            u32::from(VK_F1) + f - 1
        }
        _ => return Err(invalid()),
    };
    Ok(Some(Chord { mods, key }))
}
impl Chord {
    fn packed(self) -> usize {
        ((self.key << 16) | self.mods) as usize
    }
    fn register(self, hwnd: HWND, id: i32) -> bool {
        unsafe { RegisterHotKey(hwnd, id, self.mods | MOD_NOREPEAT, self.key) != 0 }
    }
}

pub(crate) fn available(text: &str) -> Result<(), String> {
    if let Some(chord) = parse(text)? {
        // Do not overwrite another application's binding or a prior setting
        // if the new chord cannot be claimed.
        if !chord.register(null_mut(), ID + 1) {
            return Err(conflict());
        }
        unsafe {
            UnregisterHotKey(null_mut(), ID + 1);
        }
    }
    Ok(())
}

pub(crate) fn reported(window: HWND, text: &str) -> Option<bool> {
    let desired = parse(text).ok().flatten()?;
    if window.is_null() {
        return None;
    }
    match unsafe { GetPropW(window, STATUS) } as usize {
        OCCUPIED => Some(false),
        value if value == desired.packed() => Some(true),
        _ => None,
    }
}

pub(crate) struct Binding {
    owner: HWND,
    requested: String,
    current: Option<Chord>,
}
impl Binding {
    pub(crate) fn new(window: isize) -> Self {
        Self {
            owner: window as _,
            requested: String::new(),
            current: None,
        }
    }
    pub(crate) fn retry_failed(&mut self) {
        // A user may have just freed the combination in another application.
        // Only an explicit settings reload retries, never the idle timer.
        if self.current.is_none() {
            self.requested.clear()
        }
    }
    pub(crate) fn sync(&mut self, raw: &str) {
        if raw == self.requested {
            return;
        }
        self.clear();
        self.requested = raw.into();
        if raw.is_empty() {
            return;
        }
        self.current = parse(raw)
            .ok()
            .flatten()
            .filter(|v| v.register(self.owner, ID));
        let state = self.current.map_or(OCCUPIED, Chord::packed);
        unsafe {
            SetPropW(self.owner, STATUS, state as _);
        }
    }
    pub(crate) fn accepts(&self, owner: isize, detail: isize) -> bool {
        self.owner as isize == owner
            && self
                .current
                .is_some_and(|key| key.packed() == (detail as usize & !(MOD_NOREPEAT as usize)))
    }
    fn clear(&mut self) {
        if self.current.take().is_some() {
            unsafe {
                UnregisterHotKey(self.owner, ID);
            }
        }
        if !self.owner.is_null() {
            unsafe {
                RemovePropW(self.owner, STATUS);
            }
        }
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        self.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_an_unambiguous_global_combination() {
        let key = parse(RECOMMENDED).unwrap().unwrap();
        assert_eq!(key.packed(), 0x200003);
        assert!(parse("").unwrap().is_none());
        for good in [
            "Ctrl+Alt+J",
            "Ctrl+Shift+9",
            "Alt+Shift+Space",
            "Ctrl+Alt+Shift+F24",
        ] {
            assert!(parse(good).unwrap().is_some())
        }
        for bad in [
            "Space",
            "Alt+Space",
            "Ctrl+V",
            "Ctrl+Ctrl+Alt+Q",
            "Alt+Ctrl+Space",
            "Ctrl+Alt+Delete",
            "Ctrl+Alt+F4",
            "Ctrl+Shift+O",
            "Ctrl+Alt+F12",
            "Ctrl+Alt+F01",
            "Shift+Win+M",
            "Ctrl+Alt+F35",
            "Ctrl+Alt+F+1",
        ] {
            assert!(parse(bad).is_err(), "{bad}")
        }
    }
}
