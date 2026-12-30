//! App-local shortcuts. A slot identifies an existing command in its own
//! context and one of its factory bindings. Only overrides go to settings.
use crate::i18n::t;
use gpui::{App, Global, KeyDownEvent, Keystroke, Modifiers};
use serde_json::Value;
use std::{borrow::Cow, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Scope {
    Main,
    Preview,
    Media,
    Image,
    Bin,
    Shelf,
    Picker,
}
use Scope::*;

const SLOTS: &[(Scope, &str, &[&str])] = &[
    (
        Main,
        "main",
        &[
            "Ctrl+,",
            "F10",
            "F12",
            "Ctrl+Enter",
            "Ctrl+Shift+Enter",
            "Ctrl+Space",
            "Ctrl+K",
            "Alt+S",
            "Alt+↓",
            "Alt+PageUp",
            "Alt+PageDown",
            "Ctrl+N",
            "Ctrl+T",
            "Ctrl+W",
            "Ctrl+F4",
            "Ctrl+Shift+T",
            "Ctrl+Shift+Tab",
            "Ctrl+PageUp",
            "Ctrl+Tab",
            "Ctrl+PageDown",
            "Ctrl+1",
            "Ctrl+2",
            "Ctrl+3",
            "Ctrl+4",
            "Ctrl+5",
            "Ctrl+6",
            "Ctrl+7",
            "Ctrl+8",
            "Ctrl+9",
            "Ctrl+L",
            "Alt+D",
            "F4",
            "Alt+←",
            "Alt+→",
            "Alt+↑",
            "Backspace",
            "Ctrl+R",
            "F5",
            "Ctrl+F",
            "Ctrl+Shift+P",
            "Ctrl+D",
            "Ctrl+B",
            "Ctrl+H",
            "F7",
            "F8",
            "Alt+P",
            "F9",
            "F6",
            "Enter",
            "Ctrl+A",
            "Shift+↑",
            "Shift+↓",
            "Home",
            "End",
            "Ctrl+Shift+N",
            "Ctrl+X",
            "Ctrl+C",
            "Ctrl+V",
            "Ctrl+Shift+C",
            "F2",
            "Delete",
            "Ctrl+Shift+Z",
            "Ctrl+Shift+E",
            "Ctrl+Z",
            "Ctrl+Y",
            "Alt+Enter",
            "Shift+F10",
            "F3",
            "Ctrl+Shift+S",
            "Space",
        ],
    ),
    (
        Preview,
        "preview",
        &[
            "←",
            "→",
            "↑",
            "↓",
            "Home",
            "End",
            "F11",
            "PageUp",
            "PageDown",
            "Ctrl+F",
            "F3",
            "Shift+F3",
            "Ctrl+C",
            "Ctrl+E",
            "Ctrl+S",
            "Ctrl+Shift+S",
            "Ctrl+G",
            "Ctrl+Home",
            "Ctrl+End",
            "Shift+↑",
            "Shift+↓",
            "Alt+PageUp",
            "Alt+PageDown",
        ],
    ),
    (Media, "media", &["K", "M", "J", "L", "[", "]", "R"]),
    (
        Image,
        "image",
        &["+", "−", "R", "Shift+R", "0", "Ctrl+Shift+S"],
    ),
    (Bin, "bin", &["Ctrl+C", "Delete", "Backspace"]),
    (Shelf, "shelf", &["Delete"]),
    (
        Picker,
        "picker",
        &["Alt+N", "Alt+A", "Alt+B", "F8", "F11", "F12"],
    ),
];

fn slots() -> impl Iterator<Item = (Scope, &'static str)> {
    SLOTS
        .iter()
        .flat_map(|&(scope, _, names)| names.iter().map(move |&n| (scope, n)))
}

pub(crate) fn in_picker(key: &str) -> bool {
    matches!(
        key,
        "Ctrl+L"
            | "Ctrl+A"
            | "Ctrl+Enter"
            | "Alt+PageUp"
            | "Alt+PageDown"
            | "Alt+D"
            | "F4"
            | "Alt+←"
            | "Alt+→"
            | "Alt+↑"
            | "Alt+↓"
            | "Ctrl+K"
            | "Ctrl+Space"
            | "Backspace"
            | "Ctrl+R"
            | "F5"
            | "Ctrl+F"
            | "Ctrl+Shift+N"
            | "Space"
    )
}

fn overlaps((a, key): (Scope, &str), (b, other): (Scope, &str)) -> bool {
    if a == b {
        return true;
    }
    if b == Main {
        return overlaps((b, other), (a, key));
    }
    match (a, b) {
        (Main, Picker) => in_picker(key),
        (Main, Bin) => !matches!(key, "Ctrl+C" | "Delete" | "Backspace"),
        (Main, Shelf) => key != "Delete",
        (Main, Media) | (Media, Bin | Shelf) | (Bin | Shelf, Media) => true,
        (Main, Image | Preview) => key == "Space",
        // Text editing and image/media controls are never active together.
        (Preview, Image | Media) => !matches!(key, "Ctrl+S" | "Ctrl+Shift+S"),
        (Image | Media, Preview) => !matches!(other, "Ctrl+S" | "Ctrl+Shift+S"),
        _ => false,
    }
}

fn key_name(key: &str) -> Option<String> {
    let special = match key {
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "home" => "Home",
        "end" => "End",
        "delete" => "Delete",
        "insert" => "Insert",
        "backspace" => "Backspace",
        "space" => "Space",
        "enter" => "Enter",
        "tab" => "Tab",
        "comma" => ",",
        "period" => ".",
        "minus" | "-" | "subtract" => "−",
        "equal" | "=" | "add" => "+",
        "bracketleft" => "[",
        "bracketright" => "]",
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_graphic() => {
            return Some(key.to_ascii_uppercase());
        }
        _ if is_function(key) => return Some(key.to_ascii_uppercase()),
        _ => return None,
    };
    Some(special.to_owned())
}

fn is_function(key: &str) -> bool {
    key.strip_prefix(['f', 'F'])
        .and_then(|s| s.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

fn chord(k: &Keystroke) -> Option<String> {
    let m = k.modifiers;
    if m.platform || m.function {
        return None;
    }
    let key = key_name(&k.key)?;
    let mut text = String::new();
    if m.control {
        text.push_str("Ctrl+")
    }
    if m.alt {
        text.push_str("Alt+")
    }
    if m.shift && key != "+" {
        text.push_str("Shift+")
    }
    text.push_str(&key);
    Some(text)
}

fn parse(text: &str) -> Option<Keystroke> {
    let mut k = text;
    let mut m = Modifiers::default();
    if let Some(rest) = k.strip_prefix("Ctrl+") {
        m.control = true;
        k = rest;
    }
    if let Some(rest) = k.strip_prefix("Alt+") {
        m.alt = true;
        k = rest;
    }
    if let Some(rest) = k.strip_prefix("Shift+") {
        m.shift = true;
        k = rest;
    }
    let key = match k {
        "←" => "left".into(),
        "→" => "right".into(),
        "↑" => "up".into(),
        "↓" => "down".into(),
        "−" => "-".into(),
        _ => k.to_ascii_lowercase(),
    };
    let out = Keystroke {
        key,
        modifiers: m,
        key_char: None,
    };
    (chord(&out).as_deref() == Some(text)).then_some(out)
}

fn invalid() -> String {
    t(
        "请使用 Ctrl 或 Alt 组合键，或 F1 至 F24。",
        "Use a Ctrl or Alt shortcut, or F1–F24.",
    )
    .into()
}
fn valid_binding(scope: Scope, original: &str, name: &str) -> Result<(), String> {
    if original == name || name.is_empty() {
        return Ok(());
    }
    if name.len() > 48 {
        return Err(invalid());
    }
    validate(name)?;
    if matches!(scope, Picker | Preview)
        && matches!(
            name,
            "Ctrl+A" | "Ctrl+C" | "Ctrl+X" | "Ctrl+V" | "Ctrl+Z" | "Ctrl+Y"
        )
    {
        return Err(t(
            "此按键用于编辑文本，请换一个。",
            "This key is used for editing text. Try another.",
        )
        .into());
    }
    Ok(())
}
fn validate(text: &str) -> Result<Keystroke, String> {
    let k = parse(text).ok_or_else(invalid)?;
    if matches!(
        text,
        "Alt+F4"
            | "Alt+Tab"
            | "Alt+Shift+Tab"
            | "Alt+Space"
            | "Ctrl+Alt+Delete"
            | "Ctrl+Alt+Tab"
            | "Ctrl+Alt+F4"
            | "Ctrl+Shift+Esc"
    ) {
        return Err(t(
            "该组合键由 Windows 使用，请换一个。",
            "Windows uses this shortcut. Try another.",
        )
        .into());
    }
    if !k.modifiers.control && !k.modifiers.alt && !is_function(&k.key) {
        return Err(invalid());
    }
    Ok(k)
}

pub(crate) fn record(e: &KeyDownEvent) -> Result<Option<String>, String> {
    let k = &e.keystroke;
    if e.is_held
        || matches!(
            k.key.as_str(),
            "control" | "ctrl" | "shift" | "alt" | "altgraph" | "win" | "super" | "platform"
        )
    {
        return Ok(None);
    }
    if e.prefer_character_input {
        return Err(invalid());
    }
    let name = chord(k).ok_or_else(invalid)?;
    // An existing single-key binding can still be restored with the reset button.
    validate(&name)?;
    Ok(Some(name))
}

#[derive(Clone, Debug, PartialEq)]
struct Change {
    scope: Scope,
    original: &'static str,
    bound: Vec<String>,
    command: Keystroke,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Keymap(Arc<Vec<Change>>);
impl Global for Keymap {}

fn storage_key(scope: Scope, default: &str) -> String {
    let name = SLOTS.iter().find(|s| s.0 == scope).unwrap().1;
    format!("{name}:{default}")
}

impl Keymap {
    pub(crate) fn read(val: &Value) -> Self {
        let Some(obj) = val.as_object().filter(|v| !v.is_empty()) else {
            return Self::default();
        };
        let mut edits = vec![];
        for (scope, original) in slots() {
            // Keep existing single-key and explicitly cleared preferences. A
            // list is needed only when a command has additional bindings.
            let bound = match obj.get(&storage_key(scope, original)) {
                Some(Value::String(s)) if s.is_empty() => Vec::new(),
                Some(Value::String(s)) => vec![s.clone()],
                Some(Value::Array(entries)) => {
                    let mut seen = std::collections::HashSet::new();
                    if !entries
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| !s.is_empty() && seen.insert(s)))
                    {
                        continue;
                    }
                    entries
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                }
                _ => continue,
            };
            if bound == [original]
                || bound
                    .iter()
                    .any(|v| valid_binding(scope, original, v).is_err())
            {
                continue;
            }
            let Some(command) = parse(original) else {
                continue;
            };
            edits.push(Change {
                scope,
                original,
                bound,
                command,
            });
        }
        // These defaults were added after customization shipped. If an
        // older profile already uses one of them, keep the user's binding
        // and leave just the new command unassigned. Explicit conflicts
        // still go through the validation below.
        for (scope, original) in [
            (Picker, "Alt+A"),
            (Picker, "Alt+B"),
            (Picker, "F8"),
            (Picker, "F11"),
            (Main, "Ctrl+Shift+Enter"),
            (Main, "Ctrl+Shift+P"),
            (Main, "Ctrl+Space"),
            (Main, "Ctrl+K"),
            (Main, "Alt+S"),
            (Main, "Alt+↓"),
            (Main, "Ctrl+Shift+S"),
            (Image, "Ctrl+Shift+S"),
            (Preview, "Ctrl+G"),
            (Preview, "Ctrl+Home"),
            (Preview, "Ctrl+End"),
            (Preview, "Shift+↑"),
            (Preview, "Shift+↓"),
            (Preview, "Ctrl+Shift+S"),
            (Preview, "Alt+PageUp"),
            (Preview, "Alt+PageDown"),
        ] {
            if !obj.contains_key(&storage_key(scope, original))
                && edits.iter().any(|c| {
                    overlaps((scope, original), (c.scope, c.original))
                        && c.bound.iter().any(|v| v == original)
                })
                && let Some(command) = parse(original)
            {
                edits.push(Change {
                    scope,
                    original,
                    bound: vec![],
                    command,
                });
            }
        }
        let map = Self(Arc::new(edits));
        // A damaged or hand-edited profile must never dispatch an ambiguous
        // (possibly destructive) command. Validate the entire final assignment.
        if map.0.iter().any(|c| {
            c.bound
                .iter()
                .any(|key| map.conflict(c.scope, c.original, key).is_some())
        }) {
            return Self::default();
        }
        map
    }
    pub(crate) fn value(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|c| (storage_key(c.scope, c.original), Self::encoded(&c.bound)))
                .collect(),
        )
    }
    pub(crate) fn is_default(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn editable(&self, scope: Scope, default: &str) -> bool {
        slots().any(|s| s == (scope, default))
    }
    pub(crate) fn changed(&self, scope: Scope, default: &str) -> bool {
        self.0
            .iter()
            .any(|c| c.scope == scope && c.original == default)
    }
    fn encoded(keys: &[String]) -> Value {
        match keys {
            [] => Value::String(String::new()),
            [one] => Value::String(one.clone()),
            _ => Value::Array(keys.iter().cloned().map(Value::String).collect()),
        }
    }
    pub(crate) fn bindings<'a>(
        &'a self,
        scope: Scope,
        default: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        let change = self
            .0
            .iter()
            .find(|c| c.scope == scope && c.original == default);
        change.is_none().then_some(default).into_iter().chain(
            change
                .into_iter()
                .flat_map(|c| c.bound.iter().map(String::as_str)),
        )
    }
    pub(crate) fn label(&self, scope: Scope, default: &str) -> String {
        self.bindings(scope, default)
            .collect::<Vec<_>>()
            .join(" · ")
    }
    /// A Windows hotkey preempts every window, even when the same chord is
    /// otherwise valid in independent contexts (e.g. the image viewer).
    pub(crate) fn uses_chord(&self, candidate: &str) -> bool {
        !candidate.is_empty()
            && slots()
                .any(|(scope, name)| self.bindings(scope, name).any(|bound| bound == candidate))
    }
    pub(crate) fn conflict(
        &self,
        scope: Scope,
        default: &str,
        new: &str,
    ) -> Option<(Scope, String)> {
        if new.is_empty() {
            return None;
        }
        slots()
            .find(|&(s, k)| {
                (s, k) != (scope, default)
                    && overlaps((scope, default), (s, k))
                    && self.bindings(s, k).any(|other| other == new)
            })
            .map(|(s, k)| (s, k.to_owned()))
    }
    /// None appends, Some(previous) edits just the clicked chip. Never
    /// identify that chip by its current position in the filtered list.
    pub(crate) fn assign(
        &self,
        scope: Scope,
        default: &str,
        previous: Option<&str>,
        new: &str,
    ) -> Result<Self, String> {
        if !self.editable(scope, default) || (previous.is_none() && new.is_empty()) {
            return Err(invalid());
        }
        let mut keys: Vec<String> = self.bindings(scope, default).map(str::to_owned).collect();
        if previous == Some(new) {
            return Ok(self.clone());
        }
        valid_binding(scope, default, new)?;
        if keys.iter().any(|k| k == new) || self.conflict(scope, default, new).is_some() {
            return Err(t("这个快捷键已被占用。", "This shortcut is already in use.").into());
        }
        if let Some(old) = previous {
            let pos = keys.iter().position(|k| k == old).ok_or_else(invalid)?;
            if new.is_empty() {
                keys.remove(pos);
            } else {
                keys[pos] = new.to_owned();
            }
        } else {
            keys.push(new.to_owned());
        }
        let mut v = self.value();
        v[storage_key(scope, default)] = Self::encoded(&keys);
        Ok(Self::read(&v))
    }

    /// Restore a whole command atomically, including all factory aliases.
    /// Check other commands before applying the reset so a key reassigned
    /// elsewhere can never silently displace the user's other bindings.
    pub(crate) fn restore(&self, scope: Scope, defaults: &[&str]) -> Result<Self, (Scope, String)> {
        let mut remaining = self.clone();
        Arc::make_mut(&mut remaining.0)
            .retain(|c| c.scope != scope || !defaults.contains(&c.original));
        for key in defaults {
            if let Some(taken) = remaining.conflict(scope, key, key) {
                return Err(taken);
            }
        }
        Ok(remaining)
    }

    #[cfg(test)]
    pub(crate) fn edit(
        &self,
        scope: Scope,
        default: &str,
        new: Option<&str>,
    ) -> Result<Self, String> {
        if let Some(new) = new {
            self.assign(scope, default, self.bindings(scope, default).next(), new)
        } else {
            self.restore(scope, &[default]).map_err(|_| invalid())
        }
    }
}

pub(crate) fn install(map: Keymap, cx: &mut App) {
    cx.set_global(map);
}

pub(crate) fn label(cx: &App, scope: Scope, default: &str) -> String {
    cx.try_global::<Keymap>()
        .map_or_else(|| default.to_string(), |m| m.label(scope, default))
}
pub(crate) fn browser<'a>(
    e: &'a KeyDownEvent,
    cx: &App,
    source: &str,
    list: bool,
    media: bool,
) -> Option<Cow<'a, KeyDownEvent>> {
    let k = &e.keystroke;
    if !list
        && k.modifiers.control
        && !k.modifiers.alt
        && matches!(k.key.as_str(), "a" | "c" | "x" | "v" | "z" | "y")
    {
        return Some(Cow::Borrowed(e));
    }
    route(e, cx, |scope, slot| match scope {
        Main => {
            if slot == "Ctrl+Shift+P" && source != "search" {
                return false;
            }
            if !list
                && matches!(
                    slot,
                    "Home"
                        | "End"
                        | "Shift+↑"
                        | "Shift+↓"
                        | "Backspace"
                        | "Space"
                        | "Enter"
                        | "Ctrl+C"
                        | "Ctrl+X"
                        | "Ctrl+V"
                        | "Ctrl+A"
                        | "Ctrl+Z"
                        | "Ctrl+Y"
                        | "Ctrl+Shift+C"
                        | "Ctrl+Shift+Z"
                        | "Ctrl+Shift+E"
                        | "F2"
                        | "Delete"
                        | "Alt+Enter"
                        | "Shift+F10"
                        | "Ctrl+Space"
                        | "Alt+S"
                )
            {
                return false;
            }
            if source == "bin" && matches!(slot, "Ctrl+C" | "Delete" | "Backspace") {
                return false;
            }
            if source == "shelf" && slot == "Delete" {
                return false;
            }
            true
        }
        Media => media,
        Bin => source == "bin" && list,
        Shelf => source == "shelf" && list,
        _ => false,
    })
}

pub(crate) fn preview_label(cx: &App) -> String {
    let key = label(cx, Main, "Space");
    match key.as_str() {
        "Space" => t("空格预览", "Space to preview").into(),
        "" => String::new(),
        _ => format!("{}  {}", key, t("预览", "Preview")),
    }
}

pub(crate) fn caption(cx: &App, scope: Scope, raw: &str) -> String {
    let Some(map) = cx.try_global::<Keymap>().filter(|m| !m.is_default()) else {
        return raw.into();
    };
    raw.split(" · ")
        .flat_map(|part| part.split(" / "))
        .filter_map(|key| {
            let (scope, slot) = match key {
                "Del" => (scope, "Delete"),
                k if k == t("空格", "Space") || k == "Space" => (Main, "Space"),
                _ => (scope, key),
            };
            let label = if map.changed(scope, slot) {
                return Some(map.label(scope, slot)).filter(|s| !s.is_empty());
            } else {
                key
            };
            (!label.is_empty()).then(|| label.to_owned())
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Remap once at a command boundary. Physical events from text fields stay
/// intact for IME, editing and selection; disabled keys do not fall through.
pub(crate) fn route<'a>(
    e: &'a KeyDownEvent,
    cx: &App,
    active: impl Fn(Scope, &'static str) -> bool,
) -> Option<Cow<'a, KeyDownEvent>> {
    let Some(map) = cx.try_global::<Keymap>() else {
        return Some(Cow::Borrowed(e));
    };
    translate(e, map, active)
}
fn translate<'a>(
    e: &'a KeyDownEvent,
    map: &Keymap,
    active: impl Fn(Scope, &'static str) -> bool,
) -> Option<Cow<'a, KeyDownEvent>> {
    if map.is_default() || e.prefer_character_input {
        return Some(Cow::Borrowed(e));
    }
    let Some(key) = chord(&e.keystroke) else {
        return Some(Cow::Borrowed(e));
    };
    let mut masked = false;
    for c in map.0.iter().filter(|c| active(c.scope, c.original)) {
        if c.bound.contains(&key) {
            if c.original == key {
                return Some(Cow::Borrowed(e));
            }
            let mut event = e.clone();
            event.keystroke = c.command.clone();
            return Some(Cow::Owned(event));
        }
        masked |= c.original == key;
    }
    (!masked).then_some(Cow::Borrowed(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(key: &str) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        }
    }
    fn press(map: &Keymap, scope: Scope, key: &str) -> Option<String> {
        translate(&event(key), map, |s, _| s == scope).and_then(|e| chord(&e.keystroke))
    }
    #[test]
    fn aliases_survive_restart_edit_and_individual_removal() {
        let list = Keymap::default()
            .assign(Main, "Ctrl+T", None, "F1")
            .unwrap()
            .assign(Main, "Ctrl+T", None, "Ctrl+Shift+U")
            .unwrap();
        let list = Keymap::read(&list.value());
        assert_eq!(
            list.value()["main:Ctrl+T"],
            serde_json::json!(["Ctrl+T", "F1", "Ctrl+Shift+U"])
        );
        for trigger in ["Ctrl+T", "F1", "Ctrl+Shift+U"] {
            assert_eq!(press(&list, Main, trigger).as_deref(), Some("Ctrl+T"));
        }
        assert!(list.assign(Main, "Ctrl+T", None, "F1").is_err());
        assert!(list.assign(Main, "F5", None, "F1").is_err());
        let edited = list.assign(Main, "Ctrl+T", Some("F1"), "F13").unwrap();
        assert_eq!(press(&edited, Main, "F13").as_deref(), Some("Ctrl+T"));
        assert_eq!(press(&edited, Main, "F1").as_deref(), Some("F1"));
        let single = edited
            .assign(Main, "Ctrl+T", Some("Ctrl+T"), "")
            .unwrap()
            .assign(Main, "Ctrl+T", Some("Ctrl+Shift+U"), "")
            .unwrap();
        assert_eq!(single.value()["main:Ctrl+T"], "F13");
        assert_eq!(press(&single, Main, "Ctrl+T"), None);
        assert_eq!(press(&single, Main, "F13").as_deref(), Some("Ctrl+T"));
        let empty = single.assign(Main, "Ctrl+T", Some("F13"), "").unwrap();
        assert_eq!(empty.bindings(Main, "Ctrl+T").count(), 0);
        assert_eq!(empty.value()["main:Ctrl+T"], "");
        assert!(
            empty
                .assign(Main, "Ctrl+T", None, "Ctrl+T")
                .unwrap()
                .is_default()
        );
    }

    #[test]
    fn row_reset_protects_keys_reassigned_to_other_commands() {
        let m = Keymap::default()
            .assign(Main, "F5", Some("F5"), "")
            .unwrap()
            .assign(Main, "Ctrl+R", None, "F1")
            .unwrap()
            .assign(Main, "Ctrl+T", None, "F5")
            .unwrap();
        assert_eq!(
            m.restore(Main, &["Ctrl+R", "F5"]).unwrap_err(),
            (Main, "Ctrl+T".into())
        );
        let released = m.assign(Main, "Ctrl+T", Some("F5"), "").unwrap();
        assert!(
            released
                .restore(Main, &["Ctrl+R", "F5"])
                .unwrap()
                .is_default()
        );
        assert!(Keymap::read(&serde_json::json!({"main:Delete":["Ctrl+C","F1"]})).is_default());
        assert!(Keymap::read(&serde_json::json!({"main:Delete":["F1","F1"]})).is_default());
    }
    #[test]
    fn search_pin_respects_an_existing_binding() {
        let map = Keymap::read(&serde_json::json!({"main:Ctrl+T":["Ctrl+T","Ctrl+Shift+P"]}));
        assert_eq!(map.label(Main, "Ctrl+Shift+P"), "");
        assert_eq!(press(&map, Main, "Ctrl+Shift+P").as_deref(), Some("Ctrl+T"));
    }
    #[test]
    fn previously_assigned_new_default_preserves_user_shortcuts() {
        let map = Keymap::read(
            &serde_json::json!({"main:Ctrl+T":["Ctrl+T","Ctrl+K"],"main:Ctrl+W":"F1"}),
        );
        assert_eq!(map.label(Main, "Ctrl+K"), "");
        assert_eq!(press(&map, Main, "Ctrl+K").as_deref(), Some("Ctrl+T"));
        assert_eq!(press(&map, Main, "F1").as_deref(), Some("Ctrl+W"));
        let saved = Keymap::read(&map.value());
        assert_eq!(press(&saved, Main, "Ctrl+K").as_deref(), Some("Ctrl+T"));
    }

    #[test]
    fn new_picker_bindings_respect_existing_assignments() {
        let map =
            Keymap::read(&serde_json::json!({"main:Ctrl+A":["Ctrl+A","F11"], "picker:Alt+N":"F8"}));
        assert_eq!(map.label(Picker, "F11"), "");
        assert_eq!(map.label(Picker, "F8"), "");
        assert_eq!(press(&map, Picker, "F8").as_deref(), Some("Alt+N"));
        assert_eq!(press(&map, Main, "F11").as_deref(), Some("Ctrl+A"));
    }

    #[test]
    fn image_export_preserves_existing_custom_shortcuts_and_main_actions() {
        let map = Keymap::read(&serde_json::json!({"image:R":"Ctrl+Shift+S","main:Ctrl+T":"F1"}));
        assert_eq!(map.label(Image, "Ctrl+Shift+S"), "");
        assert_eq!(press(&map, Image, "Ctrl+Shift+S").as_deref(), Some("R"));
        assert_eq!(press(&map, Main, "F1").as_deref(), Some("Ctrl+T"));
        assert_eq!(
            press(&map, Main, "Ctrl+Shift+S").as_deref(),
            Some("Ctrl+Shift+S")
        );
        let saved = Keymap::read(&map.value());
        assert_eq!(press(&saved, Image, "Ctrl+Shift+S").as_deref(), Some("R"));
    }
    #[test]
    fn draft_copy_is_limited_to_the_editor_and_preserves_other_bindings() {
        let map = Keymap::read(
            &serde_json::json!({"preview:Ctrl+Shift+S":"F8","image:Ctrl+Shift+S":"F9"}),
        );
        assert_eq!(press(&map, Preview, "F8").as_deref(), Some("Ctrl+Shift+S"));
        assert_eq!(press(&map, Image, "F9").as_deref(), Some("Ctrl+Shift+S"));
        assert_eq!(
            press(&map, Main, "Ctrl+Shift+S").as_deref(),
            Some("Ctrl+Shift+S")
        );
        assert!(map.edit(Preview, "Ctrl+S", Some("F8")).is_err());
        let old = Keymap::read(&serde_json::json!({"preview:Ctrl+F":"Ctrl+Shift+S"}));
        assert_eq!(old.label(Preview, "Ctrl+Shift+S"), "");
        assert_eq!(
            press(&old, Preview, "Ctrl+Shift+S").as_deref(),
            Some("Ctrl+F")
        );
    }
    #[test]
    fn new_worksheet_shortcuts_do_not_replace_existing_actions() {
        let map =
            Keymap::read(&serde_json::json!({"preview:Ctrl+F":["Alt+PageDown","Alt+PageUp"]}));
        let reloaded = Keymap::read(&map.value());
        for key in ["Alt+PageDown", "Alt+PageUp"] {
            assert_eq!(reloaded.label(Preview, key), "");
            assert_eq!(press(&reloaded, Preview, key).as_deref(), Some("Ctrl+F"));
        }
    }
    #[test]
    fn every_slot_is_round_trippable_and_independently_remappable() {
        let original = Keymap::default();
        for (scope, key) in slots() {
            assert_eq!(chord(&parse(key).unwrap()).as_deref(), Some(key));
            let edited = original.edit(scope, key, Some("F1")).unwrap();
            assert_eq!(Keymap::read(&edited.value()), edited);
            assert_eq!(press(&edited, scope, "F1").as_deref(), Some(key));
            assert_eq!(press(&edited, scope, key), None);
            assert_eq!(edited.edit(scope, key, None).unwrap(), original);
        }
    }
    #[test]
    fn valid_shortcuts_protect_windows_and_normal_text_entry() {
        for key in [
            "Alt+F4",
            "Ctrl+Alt+Delete",
            "Alt+Tab",
            "Alt+Space",
            "Tab",
            "K",
            "Delete",
            "Shift+X",
        ] {
            assert!(record(&event(key)).is_err(), "{key}");
        }
        for key in [
            "Ctrl+Shift+U",
            "Ctrl+Alt+S",
            "Alt+↑",
            "F1",
            "F12",
            "Shift+F3",
        ] {
            assert_eq!(record(&event(key)).unwrap().as_deref(), Some(key));
        }
        assert!(!Keymap::default().editable(Main, "Esc"));
        assert!(
            Keymap::default()
                .edit(Preview, "Ctrl+S", Some("Ctrl+V"))
                .is_err()
        );
    }
    #[test]
    fn global_widget_shortcuts_account_for_non_browser_bindings() {
        let shortcut = crate::widget_shortcut::RECOMMENDED;
        assert_eq!(record(&event(shortcut)).unwrap().as_deref(), Some(shortcut));
        let m = Keymap::default();
        assert!(!m.uses_chord(shortcut));
        let m = m.edit(Preview, "Ctrl+F", Some(shortcut)).unwrap();
        assert!(m.uses_chord(shortcut));
        assert!(
            !m.edit(Preview, "Ctrl+F", None)
                .unwrap()
                .uses_chord(shortcut)
        );
    }
    #[test]
    fn conflict_check_clear_reassign_and_restore_do_not_lose_other_bindings() {
        let map = Keymap::default().edit(Main, "F5", Some("F1")).unwrap();
        assert_eq!(press(&map, Main, "Ctrl+R").as_deref(), Some("Ctrl+R"));
        assert!(map.edit(Main, "Ctrl+T", Some("F1")).is_err());
        assert!(map.edit(Main, "Ctrl+T", Some("Ctrl+W")).is_err());
        let map = map.edit(Main, "Ctrl+T", Some("F5")).unwrap();
        assert_eq!(press(&map, Main, "F5").as_deref(), Some("Ctrl+T"));
        assert!(map.edit(Main, "F5", None).is_err());
        let map = map.edit(Main, "Ctrl+T", Some("")).unwrap();
        assert_eq!(press(&map, Main, "Ctrl+T"), None);
        assert_eq!(press(&map, Main, "F5"), None);
        assert_eq!(
            map.edit(Main, "F5", None).unwrap().value(),
            serde_json::json!({"main:Ctrl+T":""})
        );
    }
    #[test]
    fn identical_keys_in_different_views_are_independent() {
        let m = Keymap::default().edit(Main, "Ctrl+F", Some("F1")).unwrap();
        assert_eq!(press(&m, Preview, "Ctrl+F").as_deref(), Some("Ctrl+F"));
        assert_eq!(press(&m, Main, "Ctrl+F"), None);
        assert!(m.edit(Preview, "Ctrl+F", Some("F1")).is_ok());
        assert!(m.edit(Bin, "Delete", Some("F1")).is_err());
        assert!(m.edit(Picker, "Alt+N", Some("F1")).is_err());
        assert!(m.edit(Media, "K", Some("F1")).is_err());
        assert!(m.edit(Image, "R", Some("F11")).is_err());
        let m = m.edit(Image, "R", Some("Ctrl+U")).unwrap();
        assert!(m.edit(Media, "R", Some("Ctrl+U")).is_ok());
        assert_eq!(press(&m, Image, "R"), None);
        assert_eq!(press(&m, Media, "R").as_deref(), Some("R"));
    }
    #[test]
    fn untrusted_or_ambiguous_preferences_are_not_executed() {
        for raw in [
            serde_json::json!({"main:Delete":"Ctrl+C"}),
            serde_json::json!({"unknown:F1":"Ctrl+N"}),
            serde_json::json!({"main:Delete":"x"}),
            serde_json::json!({"main:F5":"F1","main:Delete":"F1"}),
        ] {
            assert!(Keymap::read(&raw).is_default());
        }
    }
}
