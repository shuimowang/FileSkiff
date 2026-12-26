//! The WebView and native workers share a single language choice and catalog.
//! Keys are English message templates, never rendered text or file names.
use std::{
    collections::BTreeMap,
    fmt::{Display, Write},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

type Catalog = BTreeMap<String, String>;

// Store this choice verbatim. Only a resolved language may reach the
// catalog, Intl formatters, worker processes and CLI response metadata.
pub(crate) const FOLLOW_SYSTEM: &str = "system";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

struct Language {
    tag: &'static str,
    name: &'static str,
    data: &'static [u8],
    strings: OnceLock<Catalog>,
}

macro_rules! pack {
    ($tag:literal, $name:literal, $data:expr) => {
        Language {
            tag: $tag,
            name: $name,
            data: $data,
            strings: OnceLock::new(),
        }
    };
    ($tag:literal, $name:literal) => {
        pack!(
            $tag,
            $name,
            include_bytes!(concat!(env!("OUT_DIR"), "/", $tag, ".z"))
        )
    };
}

static LANGUAGES: [Language; 5] = [
    pack!("zh-CN", "简体中文", &[]),
    pack!("en", "English", &[]),
    pack!("zh-TW", "繁體中文"),
    pack!("ja", "日本語"),
    pack!("ko", "한국어"),
];

impl Language {
    fn catalog(&self) -> &Catalog {
        self.strings.get_or_init(|| {
            if self.data.is_empty() {
                return Catalog::new();
            }
            let input = flate2::read::ZlibDecoder::new(self.data);
            serde_json::from_reader(input).unwrap_or_default()
        })
    }
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

fn current() -> &'static Language {
    &LANGUAGES[ACTIVE.load(Ordering::Relaxed)]
}

pub(crate) fn tag() -> &'static str {
    current().tag
}

fn language_index(tag: &str) -> Option<usize> {
    LANGUAGES.iter().position(|lang| lang.tag == tag)
}

pub(crate) fn supported_preference(value: &str) -> Option<&'static str> {
    match value {
        FOLLOW_SYSTEM => Some(FOLLOW_SYSTEM),
        _ => language_index(value).map(|index| LANGUAGES[index].tag),
    }
}

fn resolve(value: &str, system_id: impl FnOnce() -> u16) -> Option<usize> {
    if value == FOLLOW_SYSTEM {
        language_index(system_language(system_id()))
    } else {
        language_index(value)
    }
}

pub(crate) fn select(value: &str) -> bool {
    let Some(index) = resolve(value, || unsafe { GetUserDefaultUILanguage() }) else {
        return false;
    };
    ACTIVE.store(index, Ordering::Relaxed);
    true
}

pub(crate) fn matches_windows() -> bool {
    static SYSTEM: OnceLock<&'static str> = OnceLock::new();
    tag() == *SYSTEM.get_or_init(|| system_language(unsafe { GetUserDefaultUILanguage() }))
}

fn system_language(id: u16) -> &'static str {
    // The primary language ID occupies the low ten bits of a Windows LANGID.
    match id & 0x03ff {
        0x04 if matches!(id >> 10, 1 | 3 | 5 | 31) => "zh-TW",
        0x04 => "zh-CN",
        0x11 => "ja",
        0x12 => "ko",
        _ => "en",
    }
}

pub(crate) fn choices() -> Vec<(&'static str, &'static str)> {
    let mut choices = Vec::with_capacity(LANGUAGES.len() + 1);
    choices.push((FOLLOW_SYSTEM, t("跟随系统", "System")));
    choices.extend(LANGUAGES.iter().map(|l| (l.tag, l.name)));
    choices[1..].sort_by_key(|(code, _)| !code.starts_with("zh-"));
    choices
}

pub(crate) fn t(zh: &'static str, en: &'static str) -> &'static str {
    let lang = current();
    match lang.tag {
        "zh-CN" => zh,
        "en" => en,
        _ => lang.catalog().get(en).map(String::as_str).unwrap_or(en),
    }
}

// Values are inserted in a single pass. Braces in user paths and error
// messages are literal, even when they resemble another placeholder.
pub(crate) fn render(
    template: &str,
    positional: &[&dyn Display],
    named: &[(&str, &dyn Display)],
) -> String {
    let mut output = String::with_capacity(template.len());
    let mut parts = template.split('{');
    output.push_str(parts.next().unwrap_or_default());
    let mut next = positional.iter().copied();
    for part in parts {
        let Some((key, rest)) = part.split_once('}') else {
            output.push('{');
            output.push_str(part);
            continue;
        };
        let value = if key.is_empty() {
            next.next()
        } else {
            named.iter().find(|(name, _)| *name == key).map(|(_, v)| *v)
        };
        if let Some(value) = value {
            let _ = write!(output, "{value}");
        } else {
            let _ = write!(output, "{{{key}}}");
        }
        output.push_str(rest);
    }
    output
}

// Both source templates stay compile-time checked, including named arguments.
// The translated branch receives values, never a format string assembled from user input.
macro_rules! fmt {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)? $(; $($name:ident),+ )?) => {{
        let template = $crate::i18n::t($zh, $en);
        match template {
            $zh => format!($zh $(, $arg)* $($(, $name = $name)+)?),
            $en => format!($en $(, $arg)* $($(, $name = $name)+)?),
            _ => $crate::i18n::render(template, &[$(&$arg),*], &[$($((stringify!($name), &$name)),+)?]),
        }
    }};
}
pub(crate) use fmt;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn following_windows_tracks_changes_but_a_manual_choice_stays_fixed() {
        assert_eq!(supported_preference("system"), Some(FOLLOW_SYSTEM));
        let effective = |choice: &str, id| LANGUAGES[resolve(choice, || id).unwrap()].tag;
        assert_eq!(effective(FOLLOW_SYSTEM, 0x0411), "ja");
        assert_eq!(effective(FOLLOW_SYSTEM, 0x0804), "zh-CN");
        assert_eq!(effective(FOLLOW_SYSTEM, 0x0407), "en");
        assert_eq!(effective("ja", 0x0804), "ja");
        assert_eq!(effective("zh-CN", 0x0411), "zh-CN");
        assert_eq!(supported_preference("invalid"), None);
    }

    #[test]
    fn resolves_windows_language_regions() {
        for (id, expected) in [
            (0x0804, "zh-CN"),
            (0x1004, "zh-CN"),
            (0x0404, "zh-TW"),
            (0x0c04, "zh-TW"),
            (0x1404, "zh-TW"),
            (0x0411, "ja"),
            (0x0412, "ko"),
            (0x0409, "en"),
            (0x0809, "en"),
            (0x0408, "en"),
        ] {
            assert_eq!(system_language(id), expected);
        }
    }

    #[test]
    fn embedded_catalogs_decode_and_preserve_literals() {
        assert_eq!(
            LANGUAGES.each_ref().map(|language| language.tag),
            ["zh-CN", "en", "zh-TW", "ja", "ko"]
        );
        for lang in &LANGUAGES[2..] {
            let catalog = lang.catalog();
            assert!(catalog.len() > 1100, "{}", lang.tag);
            for key in [
                "Settings",
                "Language",
                "The folder view has changed. Refresh the folder.",
                "The operation timed out. Please try again.",
                "Missing parameter: {key}.",
            ] {
                assert!(catalog.contains_key(key), "{} - {key}", lang.tag);
            }
        }
        assert_eq!(
            render("“{}” {error}", &[&"a{error}.txt"], &[("error", &"{}")]),
            "“a{error}.txt” {}"
        );
        assert!(!select("../default"));
    }
}
