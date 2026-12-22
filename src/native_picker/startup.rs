//! Main-window placement only. A picker, popup or desktop widget has its own geometry.
use super::{Session, favorites, placement};
use crate::preferences::Preferences;
use gpui::{App, Bounds, DisplayId, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, IsIconic, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};

// All measurements use logical pixels relative to a display, never a persisted HMONITOR.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Placement {
    display: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

impl Placement {
    pub(super) fn read(value: &Value) -> Option<Self> {
        let saved: Self = serde_json::from_value(value.clone()).ok()?;
        (saved.display.len() <= 64
            && saved.x.is_finite()
            && saved.y.is_finite()
            && (1.0..=65_536.).contains(&saved.width)
            && (1.0..=65_536.).contains(&saved.height))
        .then_some(saved)
    }

    fn capture(w: &Window, cx: &App) -> Option<Self> {
        let display = w.display(cx)?;
        let origin = display.bounds().origin;
        // GPUI uses rcNormalPosition, including when maximized. While minimized
        // the restore-to-maximized flag is the only indication of the prior state.
        let bounds = w.window_bounds();
        let normal = bounds.get_bounds();
        let handle = placement::hwnd(w)? as _;
        let mut maximized = matches!(bounds, WindowBounds::Maximized(_));
        if unsafe { IsIconic(handle) } != 0 {
            let mut pos = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if unsafe { GetWindowPlacement(handle, &mut pos) } == 0 {
                return None;
            }
            maximized = pos.flags & WPF_RESTORETOMAXIMIZED != 0;
        }
        Some(Self {
            display: display.uuid().ok()?.to_string(),
            x: (normal.origin.x - origin.x).as_f32(),
            y: (normal.origin.y - origin.y).as_f32(),
            width: normal.size.width.as_f32(),
            height: normal.size.height.as_f32(),
            maximized,
        })
    }
}

fn axis(room: f32, minimum: f32, default: f32, saved: Option<(f32, f32)>) -> (f32, f32) {
    let span = saved
        .map_or(default, |(_, length)| length)
        .max(minimum)
        .min(room);
    let space = (room - span).max(0.);
    let start = saved.map_or(space / 2., |(offset, _)| offset.clamp(0., space));
    (start, span)
}

fn maximize(mode: &str, previous: Option<bool>, force: bool, prefer: bool) -> bool {
    force
        || match mode {
            "maximized" => true,
            "centered" => false,
            _ => previous.unwrap_or(prefer),
        }
}

pub(super) fn plan(
    cx: &App,
    mode: &str,
    saved: Option<Placement>,
    force: bool,
    prefer: bool,
) -> (Option<DisplayId>, WindowBounds) {
    let max = maximize(mode, saved.as_ref().map(|s| s.maximized), force, prefer);
    let saved = saved.filter(|_| mode != "centered");
    let previous = saved.as_ref().and_then(|s| {
        cx.displays()
            .into_iter()
            .find(|d| d.uuid().is_ok_and(|u| u.to_string() == s.display))
    });
    // If a monitor was unplugged, start centered on the primary work area.
    let saved = saved.as_ref().filter(|_| previous.is_some());
    let display = previous.or_else(|| cx.primary_display());
    let bounds = if let Some(d) = display.as_ref() {
        // GPUI on Windows delegates to SetWindowPlacement, whose workspace
        // coordinates already exclude a left/top taskbar. Don't offset twice.
        let origin = d.bounds().origin;
        let room = d.visible_bounds().size;
        let (x, w) = axis(
            room.width.as_f32(),
            700.,
            1120.,
            saved.map(|s| (s.x, s.width)),
        );
        let (y, h) = axis(
            room.height.as_f32(),
            440.,
            720.,
            saved.map(|s| (s.y, s.height)),
        );
        Bounds {
            origin: point(origin.x + px(x), origin.y + px(y)),
            size: size(px(w), px(h)),
        }
    } else {
        Bounds::centered(None, size(px(1120.), px(720.)), cx)
    };
    (
        display.map(|d| d.id()),
        if max {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        },
    )
}

pub(super) fn remember(session: &Session, w: &Window, cx: &App) -> Result<(), String> {
    let Some(saved) = Placement::capture(w, cx) else {
        return Ok(());
    };
    let Ok(value) = serde_json::to_value(saved) else {
        return Ok(());
    };
    crate::preferences::record_window(&session.storage, value, || {
        let preferences = Preferences::new(session.storage.clone(), true);
        favorites::load(&preferences, &session.roots)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_maximize_wins_but_launcher_defaults_yield() {
        assert!(maximize("remember", None, false, true));
        assert!(!maximize("remember", Some(false), false, true));
        assert!(maximize("remember", Some(true), false, false));
        assert!(maximize("maximized", Some(false), false, false));
        assert!(!maximize("centered", Some(true), false, true));
        assert!(maximize("centered", Some(false), true, false));
    }

    #[test]
    fn fit_windows_after_work_area_or_scaling_changes() {
        assert_eq!(axis(1536., 700., 1120., None), (208., 1120.));
        assert_eq!(axis(1024., 700., 1120., Some((2100., 900.))), (124., 900.));
        assert_eq!(axis(900., 440., 720., Some((-45., 20.))), (0., 440.));
        assert_eq!(axis(620., 700., 1120., None), (0., 620.));
        assert_eq!(axis(1200., 700., 1120., Some((42., 965.))), (42., 965.));
        assert!(Placement::read(&serde_json::json!({"x":10,"y":0,"width":0,"height":0,"display":"gone","maximized":false})).is_none());
    }
}
