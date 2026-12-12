//! Process-wide UI language shared by the WebView host and its worker threads.
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_english(english: bool) {
    ENGLISH.store(english, Ordering::Relaxed);
}

pub(crate) fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub(crate) fn t(zh: &'static str, en: &'static str) -> &'static str {
    if is_english() { en } else { zh }
}

// Both translations are checked by format! at compile time. Arguments are
// evaluated once, in the selected branch, including named captures.
macro_rules! fmt {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_english() {
            format!($en $(, $arg)*)
        } else {
            format!($zh $(, $arg)*)
        }
    };
}
pub(crate) use fmt;
