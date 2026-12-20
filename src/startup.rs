//! Read the client theme before creating a native window.
use serde_json::Value;
use tao::window::Theme;

pub fn preference(state: &Value) -> Option<Theme> {
    match state["prefs"]["theme"].as_str() {
        Some("light") => Some(Theme::Light),
        Some("dark") => Some(Theme::Dark),
        _ => None,
    }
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
}
