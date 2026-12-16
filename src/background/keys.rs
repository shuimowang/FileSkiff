//! User-defined shortcuts use RegisterHotKey. Win+E has a separate, opt-in path.
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};

pub(super) fn parse(chord: &str) -> Option<(u32, u32)> {
    if chord.len() > 36 {
        return None;
    }
    let mut parts = chord.split('+');
    let key = parts.next_back()?;
    let mut flags = 0;
    let mut last = 0;
    for name in parts {
        let (index, flag) = match name {
            "Ctrl" => (1, MOD_CONTROL),
            "Alt" => (2, MOD_ALT),
            "Shift" => (3, MOD_SHIFT),
            "Win" => (4, MOD_WIN),
            _ => return None,
        };
        if index <= last {
            return None;
        }
        last = index;
        flags |= flag;
    }
    let vk = match key {
        k if k.len() == 1
            && (k.as_bytes()[0].is_ascii_uppercase() || k.as_bytes()[0].is_ascii_digit()) =>
        {
            k.as_bytes()[0] as u32
        }
        "Space" => 0x20,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Enter" => 13,
        "Backspace" => 8,
        "," => 0xBC,
        "." => 0xBE,
        "/" => 0xBF,
        "\\" => 0xDC,
        ";" => 0xBA,
        "'" => 0xDE,
        "[" => 0xDB,
        "]" => 0xDD,
        "-" => 0xBD,
        "=" => 0xBB,
        "\u{60}" => 0xC0,
        k if k.starts_with('F') => {
            let n = k[1..].parse::<u32>().ok()?;
            if !(1..=24).contains(&n) || n == 12 || k != format!("F{n}") {
                return None;
            }
            0x70 + n - 1
        }
        _ => return None,
    };
    // Never claim plain typing keys or Windows' standard Explorer shortcut.
    if flags & (MOD_CONTROL | MOD_ALT | MOD_WIN) == 0
        || matches!(
            chord,
            "Alt+F4"
                | "Ctrl+Alt+Delete"
                | "Alt+Space"
                | "Win+E"
                | "Win+L"
                | "Ctrl+Space"
                | "Ctrl+Shift+Space"
        )
    {
        return None;
    }
    Some((flags | MOD_NOREPEAT, vk))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn register_only_explicit_combinations() {
        assert_eq!(
            parse("Ctrl+Alt+E"),
            Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 69))
        );
        assert_eq!(parse("Ctrl+Shift+F9").unwrap().1, 0x78);
        for s in [
            "A",
            "Shift+S",
            "Ctrl+Ctrl+F",
            "Alt+Ctrl+F",
            "Ctrl+F12",
            "Ctrl+F99",
            "Win+E",
            "Alt+F4",
            "Ctrl+",
            "Ctrl+Alt+Delete",
            "Ctrl+F01",
            "Ctrl+Tab",
            "Space",
        ] {
            assert!(parse(s).is_none(), "{s}");
        }
    }
}
