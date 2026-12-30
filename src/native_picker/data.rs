//! Filesystem adapter shared by the native browser and picker. All observations
//! here are read-only. Picker::submit revalidates the selection at commit time.
use crate::{automation, files, i18n::t, picker::Picker, preferences::Preferences, recent, shelf};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub bytes: u64,
    pub size_known: bool,
    pub modified: ModifiedTime,
    /// The exact item and snapshot shown to the user (id, revision).
    pub shelf: Option<(u64, u64)>,
}

impl Row {
    pub(super) fn preview_item(&self) -> Value {
        json!({"path":self.path,"isDir":self.dir,"name":self.name,
            "size":self.size_known.then_some(self.bytes), "modified":self.modified.ms()})
    }
    pub(super) fn folder(path: String) -> Self {
        Self {
            name: label(&path).to_owned(),
            path,
            dir: true,
            bytes: 0,
            size_known: false,
            modified: ModifiedTime::default(),
            shelf: None,
        }
    }

    pub(super) fn from_index(item: &Value) -> Option<Self> {
        let path = item["path"].as_str()?;
        if files::staging::writing(path) {
            return None;
        }
        Some(Self {
            name: item["name"]
                .as_str()
                .unwrap_or_else(|| label(path))
                .to_owned(),
            path: path.to_owned(),
            dir: item["isDir"].as_bool()?,
            bytes: item["size"].as_u64().unwrap_or_default(),
            size_known: item["size"].is_u64(),
            modified: ModifiedTime::from_ms(item["modifiedUnixMs"].as_i64().filter(|&ms| ms != 0)),
            shelf: None,
        })
    }
}

pub(super) fn label(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
}

// A timestamp is part of a row's version, including for thumbnail and
// preview reuse. Keep 100 ns FILETIME ticks, and only format visible rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ModifiedTime(u64);

impl ModifiedTime {
    pub(super) fn from_ms(ms: Option<i64>) -> Self {
        Self(
            ms.and_then(|v| v.checked_add(11_644_473_600_000))
                .and_then(|v| u64::try_from(v).ok())
                .and_then(|v| v.checked_mul(10_000))
                .unwrap_or(0),
        )
    }
    pub(super) fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub(super) fn ms(self) -> Option<i64> {
        (!self.is_empty()).then(|| (self.0 / 10_000) as i64 - 11_644_473_600_000)
    }
    pub(super) fn minute(self) -> u64 {
        self.0 / 600_000_000
    }
    pub(super) fn text(self) -> String {
        format_time(self.0, false)
    }
}
pub(super) fn modified(ms: Option<i64>) -> String {
    local_timestamp(ms, false)
}

pub(super) fn local_timestamp(ms: Option<i64>, seconds: bool) -> String {
    format_time(ModifiedTime::from_ms(ms).0, seconds)
}
pub(super) fn format_time(raw: u64, seconds: bool) -> String {
    if raw == 0 {
        return String::new();
    }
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
    let mut text = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
    );
    if seconds {
        text.push_str(&format!(":{:02}", local.wSecond));
    }
    text
}

fn accepts(picker: Option<&Picker>, dir: bool, name: &str) -> bool {
    dir || picker.is_none_or(|p| p.matches(name))
}

#[cfg(test)]
pub(super) fn list(
    path: &str,
    picker: Option<&Picker>,
    show_hidden: bool,
) -> Result<Vec<Row>, String> {
    list_files(path, picker, show_hidden, false, &[], || false).map(|v| v.rows)
}

#[derive(Default, Debug)]
pub(super) struct Listing {
    pub rows: Vec<Row>,
    pub omitted: usize,
    pub aliases: HashMap<String, String>,
}
impl From<Vec<Row>> for Listing {
    fn from(rows: Vec<Row>) -> Self {
        Self {
            rows,
            ..Default::default()
        }
    }
}

// Never run file probes on the UI thread. Exact names take precedence. A
// folded string is only a candidate filter, never evidence of identity.
fn verified_aliases(
    rows: &[Row],
    requested: &[String],
    cancelled: impl Fn() -> bool,
) -> Result<HashMap<String, String>, String> {
    let mut missing: HashSet<_> = requested.iter().map(String::as_str).collect();
    let mut aliases = HashMap::new();
    if missing.is_empty() {
        return Ok(aliases);
    }
    for row in rows {
        missing.remove(row.path.as_str());
        if missing.is_empty() {
            return Ok(aliases);
        }
    }
    let mut candidates = HashMap::<String, Vec<&str>>::new();
    for name in missing {
        if files::ensure_literal_path(Path::new(name)).is_err() {
            continue;
        }
        // An item moved out of this directory (e.g. Dissolve) usually has
        // no other spelling. Avoid folding every full path in a large list.
        if requested.len() == 1
            && std::fs::symlink_metadata(name)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(aliases);
        }
        candidates
            .entry(label(name).to_lowercase())
            .or_default()
            .push(name);
    }
    if candidates.is_empty() {
        return Ok(aliases);
    }
    for row in rows {
        if cancelled() {
            return Err(String::new());
        }
        let path = Path::new(&row.path);
        let Some(options) = candidates.get(&row.name.to_lowercase()) else {
            continue;
        };
        if files::ensure_literal_path(path).is_err() {
            continue;
        }
        let Some(id) = files::identity::inspect(path) else {
            continue;
        };
        for &old in options {
            let original = Path::new(old);
            if files::identity::inspect(original) == Some(id) {
                aliases.insert(old.to_owned(), row.path.clone());
            }
        }
    }
    Ok(aliases)
}

fn disk_row(e: files::DiskEntry) -> Row {
    Row {
        name: e.name,
        path: e.path,
        dir: e.is_dir,
        bytes: e.size.unwrap_or_default(),
        size_known: e.size.is_some(),
        modified: ModifiedTime(e.write_ticks),
        shelf: None,
    }
}

pub(super) fn list_files(
    path: &str,
    picker: Option<&Picker>,
    show_hidden: bool,
    show_protected: bool,
    revealed: &[String],
    cancelled: impl Fn() -> bool,
) -> Result<Listing, String> {
    // Same directory-first natural ordering, attributes and filename checks as
    // the existing browser. Reuse DirEntry metadata instead of statting again.
    let listing = files::list_until(
        path,
        show_hidden,
        show_hidden && show_protected,
        &revealed.iter().map(String::as_str).collect::<HashSet<_>>(),
        |dir, name, path| accepts(picker, dir, name) && !files::staging::writing(path),
        &cancelled,
    )?;
    let rows: Vec<_> = listing.entries.into_iter().map(disk_row).collect();
    let aliases = verified_aliases(&rows, revealed, cancelled)?;
    Ok(Listing {
        rows,
        omitted: listing.omitted,
        aliases,
    })
}

// Scoped launches must not supplement an empty test profile with actual known
// folders, drive letters or paths from other windows. Compare path components,
// so e.g. D:\case-other never matches D:\case.
pub(super) fn in_scope(path: &str, roots: &[String]) -> bool {
    let p = Path::new(path);
    if !p.is_absolute() || path.contains('\0') || p.components().any(|c| c == Component::ParentDir)
    {
        return false;
    }
    if roots.is_empty() {
        return true;
    }
    let key = files::path_key(p);
    roots.iter().any(|root| {
        let root = files::path_key(Path::new(root));
        !root.is_empty() && Path::new(&key).starts_with(root)
    })
}

fn favorites(state: &Value, roots: &[String], places: &[files::Place]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |path: &str, name: Option<&str>| {
        if in_scope(path, roots) && seen.insert(files::path_key(Path::new(path))) {
            let mut row = Row::folder(path.to_owned());
            if let Some(alias) = name.filter(|s| !s.trim().is_empty()) {
                row.name = alias.to_owned();
            }
            rows.push(row);
        }
    };
    if let Some(saved) = state["favorites"].as_array() {
        for place in saved {
            if let Some(path) = place["path"].as_str() {
                add(path, place["name"].as_str());
            }
        }
    } else if roots.is_empty() {
        for place in crate::import_favorites(places, roots) {
            if let Some(path) = place["path"].as_str() {
                add(path, place["name"].as_str());
            }
        }
    } else {
        for path in roots {
            add(path, None);
        }
    }
    rows
}

fn locations(roots: &[String]) -> Vec<files::Place> {
    if roots.is_empty() {
        files::locations()
    } else {
        Vec::new()
    }
}

pub(super) fn sidebar(storage: &Path, roots: &[String]) -> Vec<(String, String)> {
    let places = locations(roots);
    let (state, _) = Preferences::new(storage.to_owned(), true).load();
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |name: String, path: String| {
        if seen.insert(files::path_key(Path::new(&path))) {
            rows.push((name, path));
        }
    };
    for root in roots {
        add(label(root).to_owned(), root.clone());
    }
    for place in &places {
        if matches!(place.kind, "desktop" | "downloads" | "documents") {
            add(place.name.clone(), place.path.clone());
        }
    }
    for row in favorites(&state, roots, &places) {
        add(row.name, row.path);
    }
    for place in places {
        if matches!(place.kind, "drive" | "systemDrive") {
            add(files::drive_label(&place), place.path);
        }
    }
    rows
}

pub(super) fn downloads(_storage: &Path, roots: &[String]) -> Option<String> {
    if !roots.is_empty() {
        return roots
            .iter()
            .find(|p| label(p).eq_ignore_ascii_case("Downloads"))
            .cloned()
            .or_else(|| {
                roots
                    .iter()
                    .map(|p| Path::new(p).join("Downloads"))
                    .find(|p| p.is_dir())
                    .and_then(|p| p.into_os_string().into_string().ok())
            });
    }
    files::locations()
        .into_iter()
        .find(|p| p.kind == "downloads")
        .map(|p| p.path)
}

fn incomplete_download(name: &str) -> bool {
    name.starts_with("~$")
        || name.rsplit_once('.').is_some_and(|(stem, ext)| {
            [
                "crdownload",
                "opdownload",
                "part",
                "partial",
                "tmp",
                "download",
                "downloading",
                "td",
                "filepart",
                "aria2",
                "!ut",
                "!qb",
            ]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
                || (ext.eq_ignore_ascii_case("cfg")
                    && stem
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("td")))
        })
}

// Only on explicit navigation. The picker uses the user's Windows Downloads
// known folder (or the isolated fixture), never a browser history database.
// Keep natural order here so the user can later switch back to Name. The
// picker enters this source with Date modified descending.
fn downloaded_files(
    dir: &str,
    roots: &[String],
    picker: Option<&Picker>,
    hidden: bool,
    protected: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Row>, String> {
    if !in_scope(dir, roots) {
        return Ok(Vec::new());
    }
    if !roots.is_empty() {
        let actual = std::fs::canonicalize(dir).map_err(|e| e.to_string())?;
        if !in_scope(&crate::clean_path(&actual), roots) {
            return Ok(Vec::new());
        }
    }
    // aria2 allocates the final name while the .aria2 control file still
    // exists. Keep this check independent of the caller's extension mask.
    let pending = std::cell::RefCell::new(HashSet::<String>::new());
    let list = files::list_until(
        dir,
        hidden,
        protected,
        &HashSet::new(),
        |is_dir, name, path| {
            if is_dir {
                return false;
            }
            if let Some((base, ext)) = name.rsplit_once('.')
                && ext.eq_ignore_ascii_case("aria2")
            {
                pending.borrow_mut().insert(base.to_lowercase());
                return false;
            }
            !incomplete_download(name)
                && accepts(picker, false, name)
                && !files::staging::writing(path)
        },
        &cancelled,
    )?;
    let pending = pending.into_inner();
    if cancelled() {
        return Err(String::new());
    }
    Ok(list
        .entries
        .into_iter()
        .filter(|item| pending.is_empty() || !pending.contains(&item.name.to_lowercase()))
        .map(disk_row)
        .collect())
}

#[cfg(test)]
fn sources(
    kind: &str,
    storage: &Path,
    roots: &[String],
    picker: Option<&Picker>,
) -> Result<Vec<Row>, String> {
    sources_until(kind, storage, roots, picker, || false)
}

pub(super) fn sources_until(
    kind: &str,
    storage: &Path,
    roots: &[String],
    picker: Option<&Picker>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Row>, String> {
    if cancelled() {
        return Err(String::new());
    }
    match kind {
        "tabs" => Ok(automation::open_folders(roots)
            .into_iter()
            .filter(|path| in_scope(path, roots))
            .map(Row::folder)
            .collect()),
        "favorites" | "downloads" => {
            let (state, error) = Preferences::new(storage.to_owned(), true).load();
            if let Some(e) = error {
                return Err(e);
            }
            if kind == "favorites" {
                return Ok(favorites(&state, roots, &locations(roots)));
            }
            let Some(dir) = downloads(storage, roots) else {
                return Ok(Vec::new());
            };
            let hidden = state["prefs"]["showHidden"] == true;
            downloaded_files(
                &dir,
                roots,
                picker,
                hidden,
                hidden && state["prefs"]["showProtected"] == true,
                cancelled,
            )
        }
        "shelf" | "recent" => {
            // Recent entries are references. Rendering them must not touch
            // remote shares or removable media just to obtain size and dates.
            let on_shelf = kind == "shelf";
            let result = if on_shelf {
                shelf::request(&json!({"action":"check"}))?
            } else {
                recent::request(storage, &json!({"action":"list"}))?
            };
            Ok(reference_rows(&result, on_shelf, roots, picker))
        }
        _ => Err(t("请求格式无效。", "Invalid request.").into()),
    }
}

pub(super) fn reference_rows(
    result: &Value,
    on_shelf: bool,
    roots: &[String],
    picker: Option<&Picker>,
) -> Vec<Row> {
    result["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if item["issue"].as_str().is_some_and(|s| !s.is_empty()) {
                return None;
            }
            let path = item["path"].as_str()?;
            let dir = item["isDir"].as_bool()?;
            let name = label(path);
            if !in_scope(path, roots) || !accepts(picker, dir, name) {
                return None;
            }
            Some(Row {
                name: name.to_owned(),
                path: path.to_owned(),
                dir,
                bytes: item["size"].as_u64().unwrap_or_default(),
                size_known: item["size"].is_u64(),
                modified: ModifiedTime::from_ms(item["modified"].as_i64()),
                shelf: if on_shelf {
                    Some((item["id"].as_u64()?, result["revision"].as_u64()?))
                } else {
                    None
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Arc};
    use tempfile::tempdir;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_SYSTEM, SetFileAttributesW,
    };

    fn picker(args: &[&str]) -> Arc<Picker> {
        let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        crate::picker::parse(&args).unwrap().unwrap()
    }

    #[test]
    fn background_selection_only_remaps_a_verified_alias() {
        let dir = tempdir().unwrap();
        let name = |leaf: &str| dir.path().join(leaf).display().to_string();
        for original in ["Résumé.txt", "İ.txt", "i\u{0307}.txt"] {
            fs::write(name(original), b"test").unwrap();
        }
        let reveal = [name("RÉSUMÉ.TXT"), name("İ.txt"), name("gone.txt")];
        let list = list_files(
            dir.path().to_str().unwrap(),
            None,
            true,
            false,
            &reveal,
            || false,
        )
        .unwrap();
        assert_eq!(list.aliases.len(), 1);
        assert_eq!(list.aliases[&reveal[0]], name("Résumé.txt"));
    }
    #[test]
    fn cancelled_listing_is_not_published_and_later_scan_is_complete() {
        let dir = tempdir().unwrap();
        for n in 0..80 {
            fs::write(dir.path().join(format!("Sample {n}.txt")), b"sample").unwrap();
        }
        let path = dir.path().to_str().unwrap();
        let calls = std::cell::Cell::new(0);
        let stale = list_files(path, None, false, false, &[], || {
            calls.set(calls.get() + 1);
            calls.get() >= 8
        });
        assert!(stale.is_err());
        assert_eq!(calls.get(), 8);
        assert_eq!(list(path, None, false).unwrap().len(), 80);
    }

    // Keep the comparison in the same process, on the same directory, and
    // use the same platform metadata API. Normal CI does not create this
    // large fixture; timings are diagnostics, not assertions.
    #[test]
    #[ignore = "creates 6000 temporary files for a picker timing comparison"]
    fn picker_filter_timing() {
        let dir = tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        for n in 0..6000 {
            let ext = if n % 60 == 0 { "zip" } else { "txt" };
            fs::write(dir.path().join(format!("资料 {n}.{ext}")), b"").unwrap();
        }
        for n in 0..20 {
            fs::create_dir(dir.path().join(format!("Folder {n}"))).unwrap();
        }
        for input in [
            vec!["--pick-folder"],
            vec!["--pick-file", "--filter", "*.zip"],
        ] {
            let picker = picker(&input);
            let list_all = || {
                files::list_directory(path, false, false, &HashSet::new())
                    .unwrap()
                    .entries
                    .into_iter()
                    .filter(|e| accepts(Some(&picker), e.is_dir, &e.name))
                    .map(|e| e.name)
                    .collect::<Vec<_>>()
            };
            let list_filtered = || {
                files::list_matching(path, false, false, &HashSet::new(), |dir, name, _| {
                    accepts(Some(&picker), dir, name)
                })
                .unwrap()
                .entries
                .into_iter()
                .map(|e| e.name)
                .collect::<Vec<_>>()
            };
            let expected = list_all();
            assert_eq!(expected, list_filtered());
            let mut all = Vec::new();
            let mut filtered = Vec::new();
            for round in 0..10 {
                for new in [round % 2 == 0, round % 2 != 0] {
                    let start = std::time::Instant::now();
                    let names = if new { list_filtered() } else { list_all() };
                    let ms = start.elapsed().as_secs_f64() * 1000.;
                    assert_eq!(names, expected);
                    if new { filtered.push(ms) } else { all.push(ms) }
                }
            }
            all.sort_by(f64::total_cmp);
            filtered.sort_by(f64::total_cmp);
            eprintln!(
                "{} rows={} sort-all median={:.2}ms filter-first median={:.2}ms",
                input[0],
                expected.len(),
                (all[4] + all[5]) / 2.,
                (filtered[4] + filtered[5]) / 2.
            );
        }
    }

    #[test]
    fn equal_display_dates_do_not_erase_raw_time_or_sort_order() {
        let t = ModifiedTime::from_ms(Some(1794255300000));
        for more in [1, 9999, 10_000, 209_999_999] {
            let later = ModifiedTime(t.0 + more);
            assert_eq!(later.text(), t.text());
            assert!(t < later);
        }
        assert_eq!(ModifiedTime::from_ms(None), ModifiedTime::default());
        assert!(ModifiedTime::from_ms(Some(i64::MAX)).is_empty());
    }

    #[test]
    fn same_size_same_minute_changes_reach_the_native_listing() {
        use std::time::{Duration, UNIX_EPOCH};
        let root = tempdir().unwrap();
        let path = root.path().join("draft.txt");
        let dir = root.path().to_str().unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(1_794_255_300);
        let version = |n| {
            fs::write(&path, [n; 16]).unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time + Duration::from_secs(u64::from(n)))
                .unwrap();
            list(dir, None, false).unwrap().pop().unwrap()
        };
        let before = version(1);
        let after = version(19);
        assert_eq!(before.bytes, after.bytes);
        assert_eq!(before.modified.text(), after.modified.text());
        assert_ne!(before, after);
        assert!(before.modified < after.modified);
        let shared = files::list_directory(dir, false, false, &HashSet::new()).unwrap();
        assert_eq!(shared.entries[0].modified, Some(1_794_255_319_000));
        assert_eq!(shared.entries[0].extension, "txt");
    }

    #[test]
    fn native_listing_shares_natural_sort_visibility_and_compound_filters() {
        let root = tempdir().unwrap();
        let path = root.path().to_str().unwrap();
        for name in ["Folder 10", "Folder 2"] {
            fs::create_dir(root.path().join(name)).unwrap();
        }
        for name in [
            "a10.tar.gz",
            "a2.TAR.GZ",
            "file.gz",
            "隐藏.zip",
            "desktop.ini",
        ] {
            fs::write(root.path().join(name), b"sample").unwrap();
        }
        for (name, flags) in [
            ("隐藏.zip", FILE_ATTRIBUTE_HIDDEN),
            ("desktop.ini", FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM),
        ] {
            let name = crate::user_registry::wide(root.path().join(name).to_str().unwrap());
            assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), flags) }, 0);
        }
        let all = list(path, None, false).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(all[2].bytes, 6);
        assert_eq!(all[2].modified.text().len(), 16);
        assert_eq!(list(path, None, true).unwrap().len(), 6);
        let files = picker(&["--pick-file", "--filter", "*.tar.gz;*.zip"]);
        let shown = list(path, Some(&files), false).unwrap();
        assert_eq!(
            shown.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["Folder 2", "Folder 10", "a2.TAR.GZ", "a10.tar.gz"]
        );
        let folders = picker(&["--pick-folder"]);
        assert_eq!(list(path, Some(&folders), true).unwrap().len(), 2);
        assert!(list("not-an-absolute-path", None, true).is_err());
        for name in ["隐藏.zip", "desktop.ini"] {
            let name = crate::user_registry::wide(root.path().join(name).to_str().unwrap());
            assert_ne!(
                unsafe { SetFileAttributesW(name.as_ptr(), FILE_ATTRIBUTE_NORMAL) },
                0
            );
        }
    }

    #[test]
    fn scoped_places_recent_and_downloads_cannot_pull_from_the_machine() {
        let tmp = tempdir().unwrap();
        let storage = tmp.path();
        let root = storage.join("case");
        let paths = vec![root.to_str().unwrap().to_owned()];
        let downloads = root.join("Downloads");
        fs::create_dir_all(&downloads).unwrap();
        fs::write(downloads.join("测试.zip"), b"zip").unwrap();
        fs::write(downloads.join("note.txt"), b"text").unwrap();
        assert_eq!(
            sidebar(storage, &paths),
            vec![("case".to_owned(), paths[0].clone())]
        );
        let outside = storage.join("case-other");
        let favorites = json!([
            {"path":outside},{"path":root.join("..").join("other")},
            {"path":downloads,"name":"Pinned"}, {"path":downloads,"name":"Duplicate"}
        ]);
        let data = json!({"prefs":{},"active":0,"tabs":[],"favorites":favorites});
        fs::write(storage.join("settings.json"), data.to_string()).unwrap();
        let saved = sources("favorites", storage, &paths, None).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "Pinned");
        assert_eq!(sidebar(storage, &paths).len(), 2);
        let zip = picker(&["--pick-file", "--filter", "*.zip"]);
        let files = sources("downloads", storage, &paths, Some(&zip)).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "测试.zip");
        for path in [
            outside.join("outside.zip"),
            downloads.join("note.txt"),
            downloads.join("测试.zip"),
        ] {
            recent::request(
                storage,
                &json!({"action":"record","path":path,"isDir":false}),
            )
            .unwrap();
        }
        let recent = sources("recent", storage, &paths, Some(&zip)).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].path, files[0].path);
        assert!(recent[0].modified.is_empty());
        assert!(sources("unknown", storage, &paths, None).is_err());
    }

    #[test]
    fn downloads_are_local_to_the_known_folder_and_exclude_transient_entries() {
        let tmp = tempdir().unwrap();
        let storage = tmp.path();
        let roots = vec![storage.to_str().unwrap().to_owned()];
        let zip = picker(&["--pick-file", "--filter", "*.zip"]);
        fs::write(storage.join("outside.zip"), b"x").unwrap();
        assert!(
            sources("downloads", storage, &roots, Some(&zip))
                .unwrap()
                .is_empty()
        );

        let dir = storage.join("Downloads");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub").join("inside.zip"), b"x").unwrap();
        for name in [
            "ready.zip",
            "complete.7z",
            "x.CrDownload",
            "x.PART",
            "x.td.cfg",
            "x.!qB",
            "x.downloading",
            "other.zip",
            "other.zip.ARIA2",
            "~$hidden.zip",
        ] {
            fs::write(dir.join(name), b"test").unwrap();
        }
        let rows = sources("downloads", storage, &roots, Some(&zip)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "ready.zip");
        assert_eq!(rows[0].bytes, 4);
        assert!(!rows[0].modified.is_empty());
        assert_eq!(
            sources("downloads", storage, &roots, None).unwrap().len(),
            2
        );
        fs::remove_file(dir.join("other.zip.ARIA2")).unwrap();
        assert_eq!(
            sources("downloads", storage, &roots, Some(&zip))
                .unwrap()
                .len(),
            2
        );

        let n = std::cell::Cell::new(0);
        assert!(
            sources_until("downloads", storage, &roots, None, || {
                n.set(n.get() + 1);
                n.get() > 3
            })
            .is_err()
        );
        assert!(
            downloaded_files(
                storage.to_str().unwrap(),
                &[dir.to_str().unwrap().to_owned()],
                None,
                false,
                false,
                || false
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn shelf_selection_carries_the_original_identity_and_drops_changed_files() {
        let _lock = shelf::fixture();
        let tmp = tempdir().unwrap();
        let storage = tmp.path();
        shelf::set_storage(storage);
        let source = storage.join("report.zip");
        let roots = vec![storage.to_str().unwrap().to_owned()];
        fs::write(&source, b"initial").unwrap();
        shelf::request(&json!({"action":"add","paths":[source]})).unwrap();
        let picker = picker(&["--pick-file"]);
        let entries = sources("shelf", storage, &roots, Some(&picker)).unwrap();
        let (id, revision) = entries[0].shelf.unwrap();
        let args = json!({"paths":[source],"shelf":{"ids":[id],"revision":revision}});
        assert_eq!(picker.submit(&args).unwrap()["paths"], json!([source]));
        fs::write(&source, b"changed content").unwrap();
        assert!(picker.submit(&args).is_err());
        assert!(
            sources("shelf", storage, &roots, Some(&picker))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn index_rows_preserve_unicode_and_unknown_dates() {
        let path = r"D:\test\照片 😀.jpg";
        let row =
            Row::from_index(&json!({"path":path,"isDir":false,"size":314,"modifiedUnixMs":0}))
                .unwrap();
        assert_eq!(row.name, "照片 😀.jpg");
        assert_eq!(row.bytes, 314);
        assert!(row.modified.is_empty());
        assert!(modified(Some(i64::MAX)).is_empty());
        assert!(Row::from_index(&Value::Null).is_none());
    }
}
