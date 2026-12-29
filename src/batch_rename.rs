mod replay;
#[cfg(test)]
mod undo_tests;
use crate::files::move_handle_no_replace as move_handle;
use crate::i18n::t;
pub(crate) use replay::Receipt;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering as AtomicOrdering},
};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    },
};

const MAX_ITEMS: usize = 1024;
const READ_ATTRIBUTES: u32 = 0x80;
const DELETE_ACCESS: u32 = 0x10000;
const SHARE_READ_WRITE: u32 = 3;
const SHARE_ALL: u32 = 7;
static RUNNING: Mutex<()> = Mutex::new(());
static TEMP_SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    paths: Vec<String>,
    #[serde(default)]
    rules: Rules,
    #[serde(default)]
    overrides: BTreeMap<usize, String>,
    token: Option<String>,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Rules {
    find: String,
    replace: String,
    prefix: String,
    suffix: String,
    preserve_extension: bool,
    match_case: bool,
    numbering: Numbering,
    first: u32,
    digits: u8,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Numbering {
    #[default]
    None,
    Append,
    Replace,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            preserve_extension: true,
            match_case: false,
            numbering: Numbering::None,
            first: 1,
            digits: 3,
        }
    }
}

impl Rules {
    fn name(&self, original: &str, directory: bool, index: usize) -> String {
        let (stem, extension) = if self.preserve_extension && !directory {
            let end = original
                .rfind('.')
                .filter(|&at| at > 0)
                .unwrap_or(original.len());
            original.split_at(end)
        } else {
            (original, "")
        };
        let mut stem = if self.find.is_empty() {
            stem.to_owned()
        } else if self.match_case {
            stem.replace(&self.find, &self.replace)
        } else {
            replace_ignore_case(stem, &self.find, &self.replace)
        };
        if !matches!(self.numbering, Numbering::None) {
            let number = self.first as u64 + index as u64;
            let digits = self.digits as usize;
            if matches!(self.numbering, Numbering::Append) {
                stem.push_str(&format!("_{number:0digits$}"));
            } else {
                stem = format!("{number:0digits$}");
            }
        }
        format!("{}{stem}{}{extension}", self.prefix, self.suffix)
    }
}

fn replace_ignore_case(text: &str, find: &str, replacement: &str) -> String {
    let input = text.encode_utf16().collect::<Vec<_>>();
    let search = find.encode_utf16().collect::<Vec<_>>();
    let replacement = replacement.encode_utf16().collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut index = 0;
    while index < input.len() {
        if input
            .get(index..index + search.len())
            .is_some_and(|part| ordinal(part, &search) == Ordering::Equal)
        {
            output.extend_from_slice(&replacement);
            index += search.len();
        } else {
            output.push(input[index]);
            index += 1;
        }
    }
    String::from_utf16_lossy(&output)
}

fn parse(args: &Value) -> Result<Request, String> {
    let request: Request = serde_json::from_value(args.clone()).map_err(|error| {
        crate::i18n::fmt!(
            "批量重命名参数无效：{error}",
            "Invalid batch rename settings: {error}"; error
        )
    })?;
    if request.paths.is_empty() || request.paths.len() > MAX_ITEMS {
        return Err(crate::i18n::fmt!(
            "请一次选择 1 至 {MAX_ITEMS} 个文件或文件夹。",
            "Select between 1 and {MAX_ITEMS} files or folders at a time."; MAX_ITEMS
        ));
    }
    if !(1..=9).contains(&request.rules.digits)
        || request
            .overrides
            .keys()
            .any(|&index| index >= request.paths.len())
        || [
            &request.rules.find,
            &request.rules.replace,
            &request.rules.prefix,
            &request.rules.suffix,
        ]
        .into_iter()
        .chain(request.overrides.values())
        .any(|value| value.encode_utf16().count() > 255)
    {
        return Err(t(
            "请检查输入长度、编号位数或逐项名称。",
            "Check the input length, number of digits and individual names.",
        )
        .to_owned());
    }
    Ok(request)
}

#[derive(Eq, PartialEq)]
struct Identity {
    volume: u64,
    id: [u8; 16],
    created: u64,
    directory: bool,
}

struct Source {
    path: PathBuf,
    identity: Identity,
}

struct Row {
    original_path: String,
    old_name: String,
    new_name: String,
    source: Option<Source>,
    destination: Option<PathBuf>,
    changed: bool,
    error: Option<String>,
}

impl Row {
    fn reject(&mut self, text: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(text.into());
        }
    }

    fn view(&self, index: usize) -> Value {
        json!({
            "index": index, "path": self.original_path, "oldName": self.old_name,
            "newName": self.new_name, "changed": self.changed,
            "directory": self.source.as_ref().is_some_and(|s| s.identity.directory),
            "newPath": self.destination.as_deref().map(crate::clean_path),
            "error": self.error,
        })
    }
}

struct Plan {
    rows: Vec<Row>,
}

impl Plan {
    fn ready(&self) -> bool {
        self.rows.iter().any(|row| row.changed) && self.rows.iter().all(|row| row.error.is_none())
    }

    fn token(&self) -> String {
        let mut hash = Sha256::new();
        for row in &self.rows {
            let source = row.source.as_ref().expect("ready sources have identities");
            for path in [
                &source.path,
                row.destination.as_ref().expect("ready destination"),
            ] {
                for unit in path.as_os_str().encode_wide() {
                    hash.update(unit.to_le_bytes());
                }
                hash.update([0, 0]);
            }
            hash.update(source.identity.volume.to_le_bytes());
            hash.update(source.identity.id);
            hash.update(source.identity.created.to_le_bytes());
            hash.update([source.identity.directory as u8]);
        }
        format!("{:x}", hash.finalize())
    }
}

struct PathKey(Vec<u16>);
impl PathKey {
    fn of(path: &Path) -> Self {
        Self(path.as_os_str().encode_wide().collect())
    }
}
impl PartialEq for PathKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for PathKey {}
impl PartialOrd for PathKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for PathKey {
    fn cmp(&self, other: &Self) -> Ordering {
        ordinal(&self.0, &other.0)
    }
}

fn ordinal(left: &[u16], right: &[u16]) -> Ordering {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CompareStringOrdinal(
            left: *const u16,
            left_len: i32,
            right: *const u16,
            right_len: i32,
            ignore_case: i32,
        ) -> i32;
    }
    if left.is_empty() || right.is_empty() {
        return left.len().cmp(&right.len());
    }
    match unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        )
    } {
        1 => Ordering::Less,
        2 => Ordering::Equal,
        3 => Ordering::Greater,
        _ => left.cmp(right),
    }
}

fn capture(text: &str) -> Result<Source, String> {
    let input = Path::new(text);
    crate::files::ensure_literal_path(input)?;
    if !input.is_absolute()
        || text.contains('\0')
        || !matches!(input.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(),
                Prefix::Disk(_) | Prefix::UNC(..) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)))
    {
        return Err(t(
            "项目没有有效的绝对路径。",
            "The item does not have a valid absolute path.",
        )
        .to_owned());
    }
    let parent = input
        .parent()
        .ok_or(t("不能重命名驱动器根目录。", "Cannot rename a drive root."))?;
    let leaf = input
        .file_name()
        .ok_or(t("项目缺少文件名。", "The item has no file name."))?;
    let path = fs::canonicalize(parent)
        .map_err(|error| {
            crate::i18n::fmt!(
                "无法访问项目所在位置：{error}",
                "Could not access the item's folder: {error}"; error
            )
        })?
        .join(leaf);
    let file = open(&path, false).map_err(|error| {
        crate::i18n::fmt!(
            "无法打开源项目：{error}",
            "Could not open the source item: {error}"; error
        )
    })?;
    let identity = identity(&file).map_err(|error| {
        crate::i18n::fmt!(
            "无法读取源项目标识：{error}",
            "Could not read the source item ID: {error}"; error
        )
    })?;
    Ok(Source { path, identity })
}

fn plan(request: &Request) -> Plan {
    let mut rows = request
        .paths
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let original = Path::new(text)
                .file_name()
                .unwrap_or(OsStr::new(text))
                .to_string_lossy()
                .into_owned();
            let captured = capture(text);
            let dir = captured
                .as_ref()
                .is_ok_and(|source| source.identity.directory);
            let new_name = request
                .overrides
                .get(&index)
                .cloned()
                .unwrap_or_else(|| request.rules.name(&original, dir, index));
            let mut row = Row {
                original_path: text.clone(),
                changed: new_name != original,
                old_name: original,
                new_name,
                source: None,
                destination: None,
                error: None,
            };
            match captured {
                Ok(source) => {
                    let parent = source.path.parent().expect("validated parent");
                    match crate::files::child_path(parent, &row.new_name) {
                        Ok(path) => row.destination = Some(path),
                        Err(error) => row.reject(error),
                    }
                    row.source = Some(source);
                }
                Err(error) => row.reject(error),
            }
            row
        })
        .collect::<Vec<_>>();

    let mut sources = BTreeMap::new();
    let mut destinations = BTreeMap::new();
    for index in 0..rows.len() {
        if let Some(source) = &rows[index].source
            && let Some(previous) = sources.insert(PathKey::of(&source.path), index)
        {
            rows[previous].reject(t("源项目重复。", "Duplicate source item."));
            rows[index].reject(t("源项目重复。", "Duplicate source item."));
        }
        if let Some(destination) = &rows[index].destination
            && let Some(previous) = destinations.insert(PathKey::of(destination), index)
        {
            rows[previous].reject(t(
                "多个项目将使用相同名称。",
                "Multiple items would have the same name.",
            ));
            rows[index].reject(t(
                "多个项目将使用相同名称。",
                "Multiple items would have the same name.",
            ));
        }
    }
    for index in 0..rows.len() {
        if let Some(parent) = rows[index]
            .source
            .as_ref()
            .and_then(|source| source.path.parent())
            && let Some(ancestor) = parent
                .ancestors()
                .filter_map(|p| sources.get(&PathKey::of(p)).copied())
                .find(|&other| rows[other].changed)
        {
            rows[index].reject(t(
                "所在文件夹也在本次更名中，请分开处理。",
                "The parent folder is also selected. Rename it separately.",
            ));
            rows[ancestor].reject(t(
                "所选项目包含此文件夹内的项目，请分开处理。",
                "Items inside this folder are also selected. Rename them separately.",
            ));
        }
    }
    for index in 0..rows.len() {
        let row = &rows[index];
        if row.error.is_some() || !row.changed {
            continue;
        }
        let destination = row.destination.as_ref().expect("validated destination");
        let selected_target = sources.get(&PathKey::of(destination)).copied();
        match open(destination, false).and_then(|file| identity(&file)) {
            Ok(existing) => {
                let can_replace = selected_target.is_some_and(|other| {
                    rows[other].changed
                        && rows[other]
                            .source
                            .as_ref()
                            .is_some_and(|source| source.identity == existing)
                });
                if !can_replace {
                    rows[index].reject(t(
                        "目标位置已有同名项目。",
                        "An item with this name already exists at the destination.",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => rows[index].reject(crate::i18n::fmt!(
                "无法核对是否重名：{error}",
                "Could not check for duplicate names: {error}"; error
            )),
        }
    }
    Plan { rows }
}

pub fn preview(args: &Value) -> Result<Value, String> {
    let request = parse(args)?;
    let plan = plan(&request);
    Ok(json!({
        "rows": plan.rows.iter().enumerate().map(|(index,row)| row.view(index)).collect::<Vec<_>>(),
        "token": plan.ready().then(|| plan.token()),
        "changed": plan.rows.iter().filter(|r| r.changed && r.error.is_none()).count(),
        "errors": plan.rows.iter().filter(|r| r.error.is_some()).count(),
    }))
}

enum Location {
    Original,
    Staged(PathBuf),
    Final,
}

struct Change<'a> {
    index: usize,
    source: &'a Source,
    destination: &'a Path,
    file: File,
    location: Location,
}

impl Change<'_> {
    fn actual(&self) -> &Path {
        match &self.location {
            Location::Original => &self.source.path,
            Location::Staged(path) => path,
            Location::Final => self.destination,
        }
    }
}

fn open(path: &Path, write: bool) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(READ_ATTRIBUTES | if write { DELETE_ACCESS } else { 0 })
        .share_mode(if write { SHARE_READ_WRITE } else { SHARE_ALL })
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
}

fn identity(file: &File) -> io::Result<Identity> {
    let handle = HANDLE(file.as_raw_handle());
    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    let mut extended = FILE_ID_INFO::default();
    unsafe { GetFileInformationByHandle(handle, &mut basic) }.map_err(io::Error::from)?;
    let extended_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut extended as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .is_ok()
        && extended.FileId.Identifier.iter().any(|&byte| byte != 0);
    let (volume, id) = if extended_ok {
        (extended.VolumeSerialNumber, extended.FileId.Identifier)
    } else {
        let index = ((basic.nFileIndexHigh as u64) << 32) | basic.nFileIndexLow as u64;
        if index == 0 {
            return Err(io::Error::other(t(
                "该文件系统没有提供可验证的项目标识。",
                "This file system does not provide a verifiable item ID.",
            )));
        }
        (
            basic.dwVolumeSerialNumber as u64,
            (index as u128).to_le_bytes(),
        )
    };
    let metadata = file.metadata()?;
    Ok(Identity {
        volume,
        id,
        created: metadata.creation_time(),
        directory: basic.dwFileAttributes & 0x10 != 0,
    })
}

fn stage(change: &mut Change<'_>) -> io::Result<()> {
    let parent = change
        .source
        .path
        .parent()
        .expect("validated source parent");
    let original = change
        .source
        .path
        .file_name()
        .expect("validated name")
        .to_string_lossy();
    let hint = original.chars().take(75).collect::<String>();
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for _ in 0..32 {
        let serial = TEMP_SERIAL.fetch_add(1, AtomicOrdering::Relaxed);
        let name = format!(
            ".qingyu-rename-{}-{clock:x}-{serial:x}-{hint}.tmp",
            std::process::id()
        );
        let path = parent.join(name);
        match move_handle(&change.file, &path) {
            Ok(()) => {
                change.location = Location::Staged(path);
                return Ok(());
            }
            Err(error) if matches!(error.raw_os_error(), Some(80 | 183)) => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(t(
        "无法取得不重名的暂存名称。",
        "Could not find an unused temporary name.",
    )))
}

fn rollback(changes: &mut [Change<'_>]) -> Vec<Value> {
    // First park completed destinations again to release names needed by swaps.
    // Then restore every parked entry without taking over any external file.
    for change in changes.iter_mut().rev() {
        if matches!(change.location, Location::Final) {
            let _ = stage(change);
        }
    }
    let mut failures = Vec::new();
    for change in changes.iter_mut().rev() {
        if matches!(change.location, Location::Original) {
            continue;
        }
        match move_handle(&change.file, &change.source.path) {
            Ok(()) => change.location = Location::Original,
            Err(error) => failures.push(json!({
                "index": change.index, "originalPath": crate::clean_path(&change.source.path),
                "actualPath": crate::clean_path(change.actual()), "error": error.to_string(),
            })),
        }
    }
    failures
}

fn lock_batch() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    RUNNING.try_lock().map_err(|_| {
        t(
            "已有批量更名正在执行。",
            "A batch rename is already in progress.",
        )
        .to_owned()
    })
}

pub(crate) fn failure_message(out: &Value) -> String {
    let mut message = out["message"].as_str().unwrap_or_default().to_owned();
    for path in out["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["actualPath"].as_str())
    {
        message.push('\n');
        message.push_str(path);
    }
    message
}

pub fn apply(args: &Value) -> Result<Value, String> {
    let request = parse(args)?;
    let _guard = lock_batch()?;
    let plan = plan(&request);
    if !plan.ready() || request.token.as_deref() != Some(plan.token().as_str()) {
        return Err(t(
            "目录或文件已变化，请重新检查预览后再执行。",
            "A folder or file has changed. Check the preview again before renaming.",
        )
        .to_owned());
    }
    let mut changed = plan.rows.iter().filter(|row| row.changed);
    let first = changed.next().expect("ready plan has a changed row");
    let target = crate::clean_path(first.destination.as_ref().expect("ready target"));
    crate::files::track_batch_rename(&first.original_path, &target, 1 + changed.count(), || {
        commit(&plan, None)
    })
}

// Forward, undo and redo share exactly the same locks, two-phase rename,
// no-replace move and rollback. A replay never registers another history row.
fn commit(
    plan: &Plan,
    replay: Option<(&Receipt, bool)>,
) -> Result<(Value, Option<Receipt>), String> {
    let mut parents = BTreeMap::new();
    let mut changes = Vec::new();
    for (index, row) in plan.rows.iter().enumerate().filter(|(_, row)| row.changed) {
        let source = row.source.as_ref().expect("ready source");
        let parent = source.path.parent().expect("ready source parent");
        // Keep the original directory from being moved while the batch is in flight.
        if let std::collections::btree_map::Entry::Vacant(entry) =
            parents.entry(PathKey::of(parent))
        {
            let handle = OpenOptions::new()
                .access_mode(READ_ATTRIBUTES)
                .share_mode(SHARE_READ_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
                .open(parent)
                .map_err(|error| {
                    crate::i18n::fmt!(
                        "无法锁定所在文件夹：{error}",
                        "Could not lock the parent folder: {error}"; error
                    )
                })?;
            entry.insert(handle);
        }
        let file = open(&source.path, true).map_err(|error| {
            if matches!(error.raw_os_error(), Some(32 | 33)) {
                return crate::i18n::fmt!(
                    "“{}”正在使用，整批未改名。关闭占用它的程序后重试。",
                    "“{}” is in use. No names were changed. Close the app using it and try again.",
                    row.old_name
                );
            }
            crate::i18n::fmt!(
                "无法打开“{}”以重命名：{error}",
                "Could not open “{}” for renaming: {error}",
                row.old_name; error
            )
        })?;
        if identity(&file).map_err(|error| error.to_string())? != source.identity {
            return Err(crate::i18n::fmt!(
                "“{}”已被替换，请重新检查预览。",
                "“{}” has been replaced. Check the preview again.",
                row.old_name
            ));
        }
        changes.push(Change {
            index,
            source,
            destination: row.destination.as_deref().expect("ready destination"),
            file,
            location: Location::Original,
        });
    }
    let receipt = Receipt::capture(&changes, &parents);
    if let Some((expected, redo)) = replay {
        expected.verify(receipt.as_ref(), redo)?;
    }
    let result = (|| {
        for change in &mut changes {
            stage(change).map_err(|error| (change.index, error))?;
        }
        for change in &mut changes {
            move_handle(&change.file, change.destination).map_err(|error| (change.index, error))?;
            change.location = Location::Final;
        }
        Ok::<(), (usize, io::Error)>(())
    })();
    if let Err((index, error)) = result {
        let recovery = rollback(&mut changes);
        let suffix = if recovery.is_empty() {
            t("已还原本次更名。", "The original names were restored.").to_owned()
        } else {
            crate::i18n::fmt!(
                "{} 个项目未能恢复到原名称，详见实际位置。",
                "Items whose original names could not be restored: {}. Check their current paths.",
                recovery.len()
            )
        };
        return Ok((
            json!({
                "applied": false, "changed": 0, "failures": recovery,
                "message": crate::i18n::fmt!("“{}”更名失败：{error}。{suffix}", "Could not rename “{}”: {error}. {suffix}",plan.rows[index].old_name; error, suffix),
            }),
            None,
        ));
    }
    Ok((
        json!({
            "applied": true, "undoable":receipt.is_some(), "changed": changes.len(),
            // Only changed rows are committed. Keep their request indices next
            // to their verified destinations, including swaps and case changes.
            "sourceIndices": changes.iter().map(|change| change.index).collect::<Vec<_>>(),
            "paths": changes.iter().map(|change| crate::clean_path(change.destination)).collect::<Vec<_>>(),
        }),
        receipt,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Batch commits now share the window's history with single-file actions.
    use crate::files::HISTORY_TEST_LOCK as APPLY_TEST;

    #[test]
    fn rules_preserve_extension_and_do_unicode_case_insensitive_replacement() {
        let rules = Rules {
            find: "ÉTÉ".into(),
            replace: "夏季".into(),
            prefix: "照片-".into(),
            suffix: "-校验".into(),
            numbering: Numbering::Append,
            first: 7,
            digits: 3,
            ..Rules::default()
        };
        assert_eq!(rules.name("été.JPG", false, 0), "照片-夏季_007-校验.JPG");
        assert_eq!(rules.name("été.JPG", true, 1), "照片-夏季.JPG_008-校验");
        assert_eq!(rules.name(".été", false, 2), "照片-.夏季_009-校验");
    }

    #[test]
    fn partial_rename_records_indices_of_committed_destinations_only() {
        let _serial = APPLY_TEST.lock().unwrap_or_else(|p| p.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let paths = ["keep.txt", "was-a.txt", "also-keep.txt", "was-b.txt"].map(|name| {
            let child = temp.path().join(name);
            fs::write(&child, name).unwrap();
            child
        });
        let mut args = json!({"paths":paths,"rules":{"find":"was-","replace":"now-"}});
        args["token"] = preview(&args).unwrap()["token"].clone();
        let applied = apply(&args).unwrap();
        assert_eq!(applied["sourceIndices"], json!([1, 3]));
        assert_eq!(
            applied["paths"],
            json!([temp.path().join("now-a.txt"), temp.path().join("now-b.txt")])
        );
        assert_eq!(
            fs::read(temp.path().join("now-b.txt")).unwrap(),
            b"was-b.txt"
        );
        assert_eq!(fs::read(&paths[2]).unwrap(), b"also-keep.txt");
    }

    #[test]
    fn applies_swap_and_case_only_rename_without_overwrite() {
        let _serial = APPLY_TEST.lock().unwrap_or_else(|p| p.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let one = temp.path().join("甲.TXT");
        let two = temp.path().join("乙.TXT");
        let three = temp.path().join("case.txt");
        fs::write(&one, "one").unwrap();
        fs::write(&two, "two").unwrap();
        fs::write(&three, "case data").unwrap();
        let mut args = json!({"paths": [one, two, three],
            "overrides":{"0":"乙.TXT","1":"甲.TXT","2":"CASE.txt"}});
        let check = preview(&args).unwrap();
        assert_eq!(check["changed"], 3, "{check}");
        args["token"] = check["token"].clone();
        let result = apply(&args).unwrap();
        assert_eq!(result["applied"], true, "{result}");
        assert_eq!(fs::read_to_string(&one).unwrap(), "two");
        assert_eq!(fs::read_to_string(&two).unwrap(), "one");
        assert_eq!(
            fs::read_to_string(temp.path().join("CASE.txt")).unwrap(),
            "case data"
        );
        let names: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(names.iter().any(|name| name == "CASE.txt"));
        assert!(
            names
                .iter()
                .all(|name| !name.to_string_lossy().starts_with(".qingyu-rename"))
        );
    }

    #[test]
    fn blocks_collisions_and_a_stale_source_without_moving_either_file() {
        let _serial = APPLY_TEST.lock().unwrap_or_else(|p| p.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("源.txt");
        let conflict = temp.path().join("占用.txt");
        let target = temp.path().join("目的.txt");
        fs::write(&src, "original").unwrap();
        fs::write(&conflict, "existing").unwrap();
        let failed = preview(&json!({"paths":[src], "overrides":{"0":"占用.txt"}})).unwrap();
        assert_eq!(failed["errors"], 1);
        assert!(failed["token"].is_null());
        let mut args = json!({"paths":[src],"overrides":{"0":"目的.txt"}});
        args["token"] = preview(&args).unwrap()["token"].clone();
        fs::rename(&src, temp.path().join("换走.txt")).unwrap();
        fs::write(&src, "replacement").unwrap();
        assert!(apply(&args).is_err());
        assert_eq!(fs::read_to_string(&src).unwrap(), "replacement");
        assert_eq!(fs::read_to_string(&conflict).unwrap(), "existing");
        assert!(!target.exists());
    }

    #[test]
    fn rollback_preserves_a_foreign_occupant_and_reports_the_actual_path() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original.txt");
        let target = temp.path().join("changed.txt");
        fs::write(&original, "source bytes").unwrap();
        let source = capture(original.to_str().unwrap()).unwrap();
        let file = open(&source.path, true).unwrap();
        let destination = source.path.with_file_name(target.file_name().unwrap());
        let mut changes = [Change {
            index: 0,
            source: &source,
            destination: &destination,
            file,
            location: Location::Original,
        }];
        stage(&mut changes[0]).unwrap();
        fs::write(&original, "external process").unwrap();
        let errors = rollback(&mut changes);
        assert_eq!(errors.len(), 1);
        let actual = Path::new(errors[0]["actualPath"].as_str().unwrap());
        assert_eq!(fs::read_to_string(&original).unwrap(), "external process");
        assert_eq!(fs::read_to_string(actual).unwrap(), "source bytes");
    }
}
