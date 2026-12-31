//! A view over the same monitor status and event history used by the main
//! window. All desktop cards share one client, including in temporary mode.
mod folder;
#[cfg(test)]
mod tests;
use super::{
    Duration, HashMap, HashSet, Path, PathBuf, Value, array, desktop_data, files, i18n, json, mpsc,
    strval, t, thread,
};
use std::{fs, os::windows::fs::MetadataExt, path::Component};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
    },
};

const LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Loading,
    Ready,
    NoRules,
    Paused,
    Removed,
    Unavailable,
}
#[derive(Default, PartialEq)]
struct Page {
    rows: Vec<Value>,
    state: State,
    rule: Option<Value>,
}

#[derive(Default, PartialEq)]
struct Snapshot {
    version: Option<u64>,
    state: State,
    active: u64,
    rules: Vec<Value>,
    rows: Vec<Value>,
}

fn same(a: &str, b: &str) -> bool {
    a == b || files::path_key(Path::new(a)) == files::path_key(Path::new(b))
}

impl Snapshot {
    fn unavailable() -> Self {
        Self {
            state: State::Unavailable,
            ..Self::default()
        }
    }
    fn from(answer: &Value, roots: &[String]) -> Self {
        let rules: Vec<_> = array(&answer["rules"])
            .iter()
            .filter(|r| roots.is_empty() || in_scope(Path::new(strval(r, "folder")), roots))
            .cloned()
            .collect();
        let state = if !strval(answer, "problem").is_empty()
            || answer["control"] == false && answer["paused"] != true
        {
            State::Unavailable
        } else if rules.is_empty() {
            State::NoRules
        } else if answer["paused"] == true || !rules.iter().any(|r| r["enabled"] == true) {
            State::Paused
        } else {
            State::Ready
        };
        Self {
            state,
            rules,
            active: answer["active"].as_u64().unwrap_or(0),
            version: answer["version"].as_u64().filter(|v| *v != 0),
            rows: log_rows(answer, roots),
        }
    }
    fn rule(&self, id: &str, path: &str) -> Option<&Value> {
        if !id.is_empty() {
            // Never fall back to a path when a previous rule was deleted.
            self.rules.iter().find(|r| r["ruleId"] == id)
        } else if !path.is_empty() {
            self.rules.iter().find(|r| same(strval(r, "folder"), path))
        } else {
            None
        }
    }
    fn page(&self, win: &str, id: &str, path: &str, day: Date) -> Page {
        let rule = self.rule(id, path);
        let mut state = self.state;
        if state != State::Unavailable && state != State::Loading {
            if let Some(rule) = rule {
                if rule["enabled"] != true {
                    state = State::Paused;
                }
            } else if !id.is_empty() || !path.is_empty() {
                state = State::Removed;
            }
        }
        let rows = if state == State::Removed || state == State::Unavailable {
            vec![]
        } else {
            self.rows
                .iter()
                .filter(|row| {
                    if let Some(r) = rule {
                        row["ruleId"] == r["ruleId"]
                            && same(strval(row, "folder"), strval(r, "folder"))
                    } else {
                        id.is_empty() && path.is_empty()
                    }
                })
                .take(LIMIT)
                .map(|source| {
                    let mut row = source.clone();
                    row["id"] = format!("activity-{win}-{}", strval(source, "id")).into();
                    row["event"] = label(strval(source, "code")).into();
                    row["when"] = when(source["time"].as_i64().unwrap_or(0), day).into();
                    row
                })
                .collect()
        };
        Page {
            state,
            rule: rule.cloned(),
            rows,
        }
    }
}

#[derive(Default)]
pub(super) struct Feed {
    client: Option<folder::Client>,
    snapshot: Snapshot,
    windows: HashMap<String, Page>,
    selection: HashMap<String, (String, String)>,
    display: Option<(&'static str, Date)>,
    pub(super) note: Option<String>,
    pub(super) bindings: Vec<(String, String, String)>,
}

impl Feed {
    pub(super) fn rows(&self, win: &str) -> &[Value] {
        self.windows.get(win).map_or(&[], |p| p.rows.as_slice())
    }
    pub(super) fn rules(&self) -> &[Value] {
        &self.snapshot.rules
    }
    pub(super) fn rule(&self, win: &str) -> Option<&Value> {
        self.windows.get(win)?.rule.as_ref()
    }
    pub(super) fn single_rule(&self, win: &str) -> Option<&Value> {
        if let Some(rule) = self.rule(win) {
            return Some(rule);
        }
        match self.rules() {
            [rule]
                if self
                    .selection
                    .get(win)
                    .is_some_and(|(id, path)| id.is_empty() && path.is_empty()) =>
            {
                Some(rule)
            }
            _ => None,
        }
    }
    pub(super) fn status(&self, win: &str) -> &'static str {
        let Some(p) = self.windows.get(win) else {
            return t("正在读取…", "Loading…");
        };
        match p.state {
            State::Loading => t("正在读取…", "Loading…"),
            State::Ready if p.rows.is_empty() => t("暂无变化记录", "No activity yet."),
            State::Ready => "",
            State::NoRules => t("暂未添加监控规则", "No monitoring rules yet."),
            State::Paused => t("已暂停", "Paused"),
            State::Removed => t("规则已移除", "Rule removed"),
            State::Unavailable => t("连接失败，稍后重试", "Connection failed. Retrying soon"),
        }
    }
    pub(super) fn badge(&self, win: &str) -> String {
        let Some(p) = self.windows.get(win) else {
            return String::new();
        };
        if matches!(p.state, State::Paused | State::Removed | State::Unavailable) {
            return self.status(win).into();
        }
        if let Some(r) = self.single_rule(win) {
            let state = strval(r, "state");
            if !state.is_empty() {
                return state.to_owned();
            }
        }
        if self.snapshot.rules.is_empty() {
            String::new()
        } else {
            format!("{} / {}", self.snapshot.active, self.snapshot.rules.len())
        }
    }
    pub(super) fn diagnostics(&self) -> Value {
        let rules:Vec<_>=self.rules().iter().map(|r|json!({
            "ruleId":r["ruleId"],"folder":r["folder"],"enabled":r["enabled"],"events":r["events"],
            "quiet":r["quiet"],"notify":r["notify"],"recursive":r["recursive"]
        })).collect();
        json!({"rules":rules,"active":self.snapshot.active,"eventCount":self.snapshot.rows.len()})
    }
    fn request(&mut self, cmd: folder::Command) {
        if !self
            .client
            .as_ref()
            .is_some_and(|c| c.tx.try_send(cmd).is_ok())
        {
            self.note = Some(t("连接失败，稍后重试", "Connection failed. Retrying soon").into());
        }
    }
    pub(super) fn bind(&mut self, win: &str, path: &str) {
        self.request(folder::Command::Bind(win.to_owned(), path.to_owned()))
    }
    pub(super) fn toggle(&mut self, rule: Value, enabled: bool) {
        self.request(folder::Command::SetEnabled(rule, enabled))
    }
    pub(super) fn open(&mut self) {
        self.request(folder::Command::Open)
    }
    pub(super) fn refresh(&mut self) {
        self.request(folder::Command::Refresh)
    }
    pub(super) fn poll(&mut self, storage: &Path, roots: &[String], specs: &[Value]) -> bool {
        let mut targets: HashMap<_, _> = specs
            .iter()
            .filter(|s| s["kind"] == "activity")
            .map(|s| {
                (
                    strval(s, "id").to_owned(),
                    (strval(s, "ruleId").to_owned(), strval(s, "path").to_owned()),
                )
            })
            .collect();
        if targets.is_empty() {
            let changed = self.client.is_some();
            if changed {
                *self = Self::default();
            }
            return changed;
        }
        let client = self
            .client
            .get_or_insert_with(|| folder::Client::new(storage, roots));
        let day = today();
        let display = (i18n::tag(), day);
        let mut refresh = self.display.replace(display) != Some(display);
        loop {
            let reply = match client.rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.snapshot = Snapshot::unavailable();
                    self.client = None;
                    refresh = true;
                    break;
                }
            };
            if let Some(note) = reply.note {
                self.note = Some(note);
            }
            if let Some(new) = reply.data
                && new != self.snapshot
            {
                self.snapshot = new;
                refresh = true;
            }
            if let Some((win, id)) = reply.selected
                && !id.is_empty()
                && let Some(selected) = targets.get_mut(&win)
            {
                selected.0 = id;
                refresh = true;
            }
        }
        if !refresh && self.selection == targets {
            return false;
        }
        self.selection = targets;
        let count = self.windows.len();
        self.windows.retain(|k, _| self.selection.contains_key(k));
        let mut changed = refresh || count != self.windows.len();
        for (win, (id, path)) in &self.selection {
            let page = self.snapshot.page(win, id, path, day);
            if let Some(rule) = page.rule.as_ref() {
                let key = strval(rule, "ruleId");
                let current = strval(rule, "folder");
                let spec = specs.iter().find(|s| s["id"] == *win);
                if !key.is_empty()
                    && spec.is_some_and(|s| s["ruleId"] != key || s["path"] != current)
                {
                    self.bindings
                        .push((win.clone(), key.into(), current.into()));
                }
            }
            if self.windows.get(win) != Some(&page) {
                self.windows.insert(win.clone(), page);
                changed = true;
            }
        }
        changed
    }
}
fn in_scope(path: &Path, roots: &[String]) -> bool {
    path.is_absolute()
        && !path.components().any(|part| part == Component::ParentDir)
        && files::ensure_literal_path(path).is_ok()
        && (roots.is_empty()
            || roots
                .iter()
                .any(|root| crate::index::within(path, Path::new(root))))
}

// Preserve monitor event IDs and order. One bounded history, no second
// deduplicator, per-folder scan or independent watch on the desktop.
fn log_rows(answer: &Value, roots: &[String]) -> Vec<Value> {
    let mut gone = HashSet::new();
    let mut counts = HashMap::new();
    let mut out = vec![];
    for entry in array(&answer["events"]) {
        let code = strval(entry, "kind");
        if !matches!(code, "Created" | "Changed" | "Renamed" | "Deleted") {
            continue;
        }
        let path = Path::new(strval(entry, "path"));
        if !in_scope(path, roots) {
            continue;
        }
        let old = entry["oldPath"]
            .as_str()
            .map(Path::new)
            .filter(|p| in_scope(p, roots));
        let key = files::path_key(path);
        let deleted = code == "Deleted" || gone.contains(&key);
        if matches!(code, "Deleted" | "Created" | "Renamed") {
            gone.insert(key);
        }
        if let Some(old) = old {
            gone.insert(files::path_key(old));
        }
        let n = counts.entry(strval(entry, "ruleId")).or_insert(0usize);
        if *n >= LIMIT {
            continue;
        }
        *n += 1;
        let allowed = roots.is_empty()
            || deleted
            || path.parent().and_then(|p| folder::root(p, roots)).is_some();
        let local = allowed && !deleted && files::identity::local(path);
        let meta = local.then(|| fs::symlink_metadata(path).ok()).flatten();
        let Some(mut row) = item(
            path,
            rename_code(code, old),
            old,
            entry["time"].as_i64().unwrap_or_default(),
            meta.as_ref(),
        ) else {
            continue;
        };
        row["deleted"] = deleted.into();
        row["missing"] = (!allowed
            || (local && meta.is_none())
            || (!roots.is_empty() && meta.is_some_and(|m| m.file_attributes() & 0x400 != 0)))
        .into();
        row["id"] = format!("log-{}-{}", entry["id"], strval(&row, "id")).into();
        for (name, origin) in [
            ("eventId", "id"),
            ("ruleId", "ruleId"),
            ("folder", "folder"),
            ("monitorKind", "kind"),
        ] {
            row[name] = entry[origin].clone();
        }
        out.push(row);
    }
    out
}
fn download(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            [
                "crdownload",
                "opdownload",
                "part",
                "partial",
                "download",
                "downloading",
                "td",
                "filepart",
                "aria2",
                "!ut",
                "!qb",
            ]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
        })
}

fn temporary(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return true;
    };
    download(path)
        || name.starts_with("~$")
        || name.starts_with(".qingyu-rename-")
        || name.eq_ignore_ascii_case("desktop.ini")
        || name.to_ascii_lowercase().ends_with(".td.cfg")
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("tmp"))
}

fn rename_code<'a>(code: &'a str, old: Option<&Path>) -> &'a str {
    if code != "Renamed" {
        return code;
    }
    match old {
        Some(source)
            if download(source)
                && !source
                    .file_name()
                    .is_some_and(|s| s.as_encoded_bytes().starts_with(b".fileskiff-")) =>
        {
            "Downloaded"
        }
        Some(source) if temporary(source) => "Created",
        _ => code,
    }
}

fn item(
    path: &Path,
    code: &str,
    old: Option<&Path>,
    time: i64,
    meta: Option<&fs::Metadata>,
) -> Option<Value> {
    let name = path.file_name()?.to_str()?;
    let folder = meta.is_some_and(fs::Metadata::is_dir);
    let old = old.filter(|p| !temporary(p)).and_then(Path::to_str);
    let path = path.to_str()?;
    Some(json!({
        "id":desktop_data::path_id(path), "name":name, "title":name, "path":path, "oldPath":old,
        "kind":if folder { "folder" } else { "file" }, "isDir":folder, "code":code, "time":time,
        "deleted":code == "Deleted", "size":meta.filter(|_| !folder).map(fs::Metadata::len),
        "modified":meta.and_then(|m| m.modified().ok()).and_then(files::timestamp_millis),
        "attributes":meta.map(MetadataExt::file_attributes),
        "extension":Path::new(path).extension().and_then(|s| s.to_str()).unwrap_or("")
    }))
}

fn label(code: &str) -> &'static str {
    match code {
        "Created" => t("新建", "Created"),
        "Renamed" => t("重命名", "Renamed"),
        "Changed" => t("修改", "Changed"),
        "Deleted" => t("删除", "Deleted"),
        "Downloaded" => t("下载完成", "Downloaded"),
        _ => t("最近", "Recent"),
    }
}

type Date = (u16, u16, u16);
fn today() -> Date {
    let mut d = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut d) };
    (d.wYear, d.wMonth, d.wDay)
}
fn when(ms: i64, today: Date) -> String {
    let Some(raw) = ms
        .checked_add(11_644_473_600_000)
        .and_then(|n| n.checked_mul(10_000))
    else {
        return String::new();
    };
    let time = FILETIME {
        dwLowDateTime: raw as u32,
        dwHighDateTime: (raw >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&time, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        {
            return String::new();
        }
    }
    if (local.wYear, local.wMonth, local.wDay) == today {
        format!("{:02}:{:02}", local.wHour, local.wMinute)
    } else {
        format!("{:02}-{:02}", local.wMonth, local.wDay)
    }
}
