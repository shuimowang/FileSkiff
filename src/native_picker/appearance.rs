//! Shared by GPUI Component and the custom-drawn parts of the workspace.
//! Layout and hit testing use the same logical coordinates. Never scale them
//! again for Windows DPI or change the root rem to resize an individual field.
use super::*;

pub(super) const BODY: f32 = 13.;
pub(super) const META: f32 = 12.;
pub(super) const CONTROL: f32 = 32.;
pub(super) const LINE: f32 = 19.;

// The modal picker's navigation and file list use logical pixels. The
// workspace and editable fields retain their normal density.
// Give long place names room on larger displays. Keep more of the
// available width for the file list on a narrow or high-DPI monitor.
pub(super) fn picker_rail(width: f32) -> f32 {
    (width * 0.214).round().clamp(160., 206.)
}
pub(super) const PICKER_LINK: f32 = 24.;
pub(super) const PICKER_TEXT: f32 = 12.;
pub(super) const PICKER_LINE: f32 = 16.;
pub(super) const PICKER_THUMB: f32 = 24.;

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub(super) bg: Hsla,
    pub(super) panel: Hsla,
    pub(super) chrome: Hsla,
    pub(super) group: Hsla,
    pub(super) field: Hsla,
    pub(super) edge: Hsla,
    pub(super) divider: Hsla,
    pub(super) ink: Hsla,
    pub(super) dim: Hsla,
    pub(super) subtle: Hsla,
    pub(super) active: Hsla,
    pub(super) on_active: Hsla,
    pub(super) soft: Hsla,
    pub(super) selected: Hsla,
    pub(super) over: Hsla,
    pub(super) danger: Hsla,
    pub(super) warning: Hsla,
    pub(super) desktop: Hsla,
    pub(super) downloads: Hsla,
    pub(super) documents: Hsla,
    pub(super) recent: Hsla,
    pub(super) bin: Hsla,
    pub(super) titlebar: Hsla,
    pub(super) tab: Hsla,
}

impl Palette {
    pub(super) fn new(dark: bool) -> Self {
        static THEMES: OnceLock<[Palette; 2]> = OnceLock::new();
        THEMES.get_or_init(|| [Self::build(false), Self::build(true)])[dark as usize]
    }
    fn build(dark: bool) -> Self {
        let c = |day, night| rgb(if dark { night } else { day }).into();
        Self {
            bg: c(0xffffff, 0x1d232b),
            panel: c(0xf2f5f8, 0x191f27),
            chrome: c(0xf8fafb, 0x20262e),
            group: c(0xf7f9fa, 0x212831),
            field: c(0xffffff, 0x1b2129),
            edge: c(0xd5dde4, 0x37424f),
            divider: c(0xe5eaef, 0x303945),
            ink: c(0x1f2937, 0xe6edf3),
            dim: c(0x516070, 0xb2bfce),
            subtle: c(0x606f80, 0x98aabc),
            active: c(0x006e64, 0x74dfc8),
            on_active: c(0xffffff, 0x102b26),
            soft: c(0xdaf0eb, 0x20433f),
            selected: c(0xd6eee9, 0x234945),
            over: c(0xe8eff4, 0x2a343f),
            danger: c(0xb73535, 0xff9793),
            warning: c(0xa0640b, 0xeab15a),
            desktop: c(0x077f9e, 0x43bedc),
            downloads: c(0x19854f, 0x58c292),
            documents: c(0x456dc1, 0x80aaf6),
            recent: c(0x7860b1, 0xb39ae7),
            bin: c(0xab5668, 0xe48799),
            titlebar: c(0xeaf0f3, 0x151a20),
            tab: c(0xffffff, 0x2a343e),
        }
    }
}

/// Loading a component theme replaces its colors. Re-apply the FileSkiff
/// palette after the load, including when following a Windows theme change.
pub(super) fn change(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    // A neutral mask avoids red/blue fringes at fractional scaling on
    // dark surfaces. No per-glyph work or extra font is needed.
    cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
    let dark = mode.is_dark();
    let p = Palette::new(dark);
    Theme::change(mode, window, cx);
    Theme::update(cx, |theme| {
        theme.font_family = "Segoe UI".into();
        // Use the library's contrasting focused border in dense rows;
        // the outer halo otherwise gets clipped by neighboring controls.
        theme.focus_ring = false;
        theme.radius = px(6.);
        theme.radius_lg = px(9.);
        let c = &mut theme.colors;
        c.foreground = p.ink;
        c.background = p.bg;
        c.group_box = p.group;
        c.group_box_foreground = p.ink;
        c.sidebar = p.panel;
        c.sidebar_foreground = p.ink;
        c.muted = p.chrome;
        c.muted_foreground = p.dim;
        c.popover = p.group;
        c.popover_foreground = p.ink;
        c.border = p.edge;
        c.input = p.edge;
        c.primary = p.active;
        c.primary_foreground = p.on_active;
        c.accent = p.soft;
        c.accent_foreground = p.active;
        c.ring = p.active;
        c.list_hover = p.over;
        c.list_active = p.selected;
        c.list_active_border = p.active;
        c.list_head = p.chrome;
        c.scrollbar_thumb = p.subtle.opacity(0.38);
        c.scrollbar_thumb_hover = p.subtle.opacity(0.76);
        c.switch = rgb(if dark { 0x8091a5 } else { 0x8292a1 }).into();
        c.switch_thumb = rgb(if dark { 0x192028 } else { 0xffffff }).into();
        c.selection = p.active.opacity(if dark { 0.30 } else { 0.18 });
    });
}

/// Apply to Input itself, as its size variant would override inherited styling.
/// GPUI still owns the focused border, IME, caret, validation and selection.
pub(super) fn field(input: Input, p: Palette) -> Input {
    input
        .h(px(CONTROL))
        .text_size(px(BODY))
        .line_height(px(20.))
        .bg(p.field)
        .text_color(p.ink)
        .border_color(p.edge)
        .rounded_md()
}

pub(super) fn interface_font() -> Font {
    // CJK faces share many code points but use different regional glyphs.
    static FONTS: [OnceLock<Font>; 4] = [const { OnceLock::new() }; 4];
    let locale = match crate::i18n::tag() {
        "zh-TW" => 1,
        "ja" => 2,
        "ko" => 3,
        _ => 0,
    };
    FONTS[locale]
        .get_or_init(|| {
            let mut ui = font("Segoe UI");
            let mut faces = [
                "Microsoft YaHei UI",
                "Microsoft JhengHei UI",
                "Yu Gothic UI",
                "Malgun Gothic",
                "Segoe UI Emoji",
            ];
            faces.swap(0, locale);
            ui.fallbacks = Some(FontFallbacks::from_fonts(
                faces.into_iter().map(Into::into).collect(),
            ));
            ui
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::{Hsla, Palette};

    fn luminance(color: Hsla) -> f32 {
        let srgb = color.to_rgb();
        let channel = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(srgb.r) + 0.7152 * channel(srgb.g) + 0.0722 * channel(srgb.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn both_palettes_preserve_legible_text_and_selection() {
        for dark in [false, true] {
            let p = Palette::new(dark);
            for surface in [
                p.bg, p.panel, p.field, p.group, p.chrome, p.selected, p.over, p.tab,
            ] {
                for text in [p.ink, p.dim] {
                    let ratio = contrast(text, surface);
                    assert!(ratio >= 4.5, "{text:?} over {surface:?} = {ratio}");
                }
            }
            for (fg, bg) in [
                (p.active, p.soft),
                (p.active, p.bg),
                (p.on_active, p.active),
                (p.danger, p.group),
            ] {
                assert!(contrast(fg, bg) >= 4.5);
            }
            assert_ne!(p.over, p.selected);
            assert_ne!(p.panel, p.group);
        }
    }

    #[test]
    fn deep_navigation_and_raised_settings_are_distinct_in_dark_mode() {
        let p = Palette::new(true);
        assert!(luminance(p.panel) < luminance(p.bg));
        assert!(luminance(p.bg) < luminance(p.group));
        assert!(contrast(p.group, p.edge) > contrast(p.group, p.divider));
    }
}
