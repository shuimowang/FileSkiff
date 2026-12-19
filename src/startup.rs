//! One palette for the native client area, WebView2 controller and initial DOM.
//! The HTML must already have the correct scheme while the page loads settings.
use serde_json::Value;
use tao::window::{Theme, Window};

pub fn preference(state: &Value) -> Option<Theme> {
    match state["prefs"]["theme"].as_str() {
        Some("light") => Some(Theme::Light),
        Some("dark") => Some(Theme::Dark),
        _ => None,
    }
}

pub fn background(theme: Theme) -> wry::RGBA {
    if theme == Theme::Dark {
        (29, 35, 43, 255)
    } else {
        (255, 255, 255, 255)
    }
}

pub fn document(theme: Theme) -> String {
    let (class, scheme) = if theme == Theme::Dark {
        ("dark", "dark")
    } else {
        ("", "light")
    };
    include_str!("../ui/index.html")
        .replacen(
            "<html lang=\"zh-CN\">",
            &format!("<html lang=\"zh-CN\" class=\"{class}\">"),
            1,
        )
        .replacen(
            "content=\"light dark\"",
            &format!("content=\"{scheme}\""),
            1,
        )
}

// A hidden maximized HWND still reports its *restored* client rectangle
// until ShowWindow. Prepare only the WebView at its eventual size so that
// the first rows are not laid out twice. Leave normal restore bounds intact.
// Wry continues to handle all real WM_SIZE / DPI changes after showing.
pub fn size_for_maximize(window: &Window, web: &wry::WebView) {
    use tao::platform::windows::WindowExtWindows;
    use windows_sys::Win32::{
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::{
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            WindowsAndMessaging::{SM_CYBORDER, SM_CYCAPTION},
        },
    };
    let hwnd = window.hwnd() as _;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let caption = unsafe {
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return;
        }
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYCAPTION, dpi) - GetSystemMetricsForDpi(SM_CYBORDER, dpi)
    };
    let work = info.rcWork;
    let width = work.right - work.left;
    let height = work.bottom - work.top - caption;
    if width > 0 && height > 0 {
        let _ = web.set_bounds(wry::Rect {
            position: wry::dpi::PhysicalPosition::new(0, 0).into(),
            size: wry::dpi::PhysicalSize::new(width as u32, height as u32).into(),
        });
    }
}

pub fn show(window: &Window, background: bool) {
    use tao::platform::windows::WindowExtWindows;
    if background {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};
        unsafe {
            ShowWindow(window.hwnd() as _, SW_SHOWNOACTIVATE);
        }
    } else {
        window.set_visible(true);
    }
    crate::automation::shown(window.hwnd() as isize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_explicit_schemes_override_windows() {
        for (name, want) in [
            ("dark", Some(Theme::Dark)),
            ("light", Some(Theme::Light)),
            ("system", None),
            ("invalid", None),
        ] {
            assert_eq!(preference(&json!({"prefs":{"theme":name}})), want);
        }
        assert_eq!(preference(&Value::Null), None);
    }

    #[test]
    fn initial_surface_matches_file_pane_in_both_schemes() {
        let css = include_str!("../ui/style.css");
        let (light, dark) = css.split_once(":root.dark {").unwrap();
        for (theme, class, scheme, sheet) in [
            (Theme::Dark, "dark", "dark", dark),
            (Theme::Light, "", "light", light),
        ] {
            let page = document(theme);
            assert!(page.starts_with(&format!(
                "<!doctype html>\n<html lang=\"zh-CN\" class=\"{class}\">"
            )));
            assert!(page.contains(&format!("name=\"color-scheme\" content=\"{scheme}\"")));
            let (r, g, b, a) = background(theme);
            assert_eq!(a, 255);
            let actual = sheet
                .split_once("--white: ")
                .unwrap()
                .1
                .split(';')
                .next()
                .unwrap();
            let expected = if actual == "#fff" { "#ffffff" } else { actual };
            assert_eq!(format!("#{r:02x}{g:02x}{b:02x}"), expected);
        }
    }
}
