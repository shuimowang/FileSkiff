//! Recycle Bin items are Shell namespace objects. Never accept a filesystem
//! path as a restore or delete target, even if it looks like a recycled file.
use super::Apartment;
use crate::i18n::t;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, PROPERTYKEY},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::{
            Shell::{
                BHID_EnumItems, BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, FMTID_Displaced,
                FOF_NO_CONNECTED_ELEMENTS, FOF_NO_UI, FOLDERID_RecycleBinFolder, FileOperation,
                IContextMenu, IEnumShellItems, IFileOperation, IShellItem, IShellItem2,
                KF_FLAG_DEFAULT, PID_DISPLACED_DATE, PID_DISPLACED_FROM, SHGetKnownFolderItem,
                SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEEDITING,
            },
            WindowsAndMessaging::{CreatePopupMenu, DestroyMenu},
        },
    },
    core::{GUID, Interface, PWSTR, s},
};
use windows_sys::Win32::UI::Shell::{ILGetSize, SHGetIDListFromObject};

const LIMIT: usize = 5000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Phase {
    Checking,
    Processing,
    Verifying,
}

// A Recycle Bin directory may not expose a size. Never traverse original
// paths to fill in this value: they may now refer to different files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) count: usize,
    pub(crate) bytes: u64,
    pub(crate) unknown: usize,
}
impl Tally {
    pub(crate) fn add(&mut self, size: Option<u64>) {
        self.count += 1;
        if let Some(sum) = size.and_then(|n| self.bytes.checked_add(n)) {
            self.bytes = sum;
        } else {
            self.unknown += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub(crate) job: u64,
    pub(crate) phase: Phase,
    pub(crate) position: usize,
    pub(crate) total: usize,
    // Accepted work is provisional. The final result is checked separately.
    pub(crate) processed: Tally,
}
impl Serialize for Progress {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Keep the desktop event a four-number/phase tuple. No file names,
        // locations, internal identifiers or sizes leave the task here.
        (self.job, self.phase, self.position, self.total).serialize(serializer)
    }
}

struct Reporter {
    job: Option<u64>,
    total: usize,
    last: Option<(Phase, usize, Instant)>,
}
impl Reporter {
    fn new(args: &Value, total: usize) -> Result<Self, String> {
        let job = args
            .get("job")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|&n| n < (1u64 << 53))
                    .ok_or_else(invalid)
            })
            .transpose()?;
        Ok(Self {
            job,
            total,
            last: None,
        })
    }

    fn sample(&mut self, phase: Phase, done: usize, now: Instant) -> Option<Progress> {
        let job = self.job?;
        if let Some((previous, sent, when)) = self.last
            && previous == phase
            && (done <= sent || (done < self.total && now.duration_since(when) < PROGRESS_INTERVAL))
        {
            return None;
        }
        self.last = Some((phase, done, now));
        Some(Progress {
            job,
            phase,
            position: done,
            total: self.total,
            processed: Tally::default(),
        })
    }
}

const FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_Displaced,
    pid: PID_DISPLACED_FROM,
};
const WHEN: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_Displaced,
    pid: PID_DISPLACED_DATE,
};
const STORAGE: GUID = GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac);
const SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: STORAGE,
    pid: 12,
};
const ATTRS: PROPERTYKEY = PROPERTYKEY {
    fmtid: STORAGE,
    pid: 13,
};
const NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x41cf5ae0_f75a_4806_bd87_59c7d9248eb9),
    pid: 100,
};

fn string(value: windows::core::Result<PWSTR>) -> Option<String> {
    let raw = value.ok()?;
    if raw.is_null() {
        return None;
    }
    unsafe {
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text.filter(|s| !s.is_empty())
    }
}
fn prop(item: &IShellItem2, key: &PROPERTYKEY) -> Option<String> {
    string(unsafe { item.GetString(key) })
}
fn display(item: &IShellItem, mode: SIGDN) -> Option<String> {
    string(unsafe { item.GetDisplayName(mode) })
}
fn visit(mut f: impl FnMut(IShellItem) -> bool) -> Result<(), String> {
    unsafe {
        let root: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| e.to_string())?;
        let all: IEnumShellItems = root
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| e.to_string())?;
        loop {
            let mut one = [None];
            let mut count = 0;
            all.Next(&mut one, Some(&mut count))
                .map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            if let Some(item) = one[0].take()
                && !f(item)
            {
                break;
            }
        }
    }
    Ok(())
}

type Key = [u8; 32];
fn identity(item: &IShellItem) -> Option<Key> {
    // A PIDL includes the identity of this particular deletion. Two deleted
    // versions of a file can have exactly the same original path and size.
    unsafe {
        let mut pidl = std::ptr::null_mut();
        if SHGetIDListFromObject(item.as_raw(), &mut pidl) < 0 || pidl.is_null() {
            return None;
        }
        let len = ILGetSize(pidl) as usize;
        let key = (2..=1024 * 1024)
            .contains(&len)
            .then(|| Sha256::digest(std::slice::from_raw_parts(pidl.cast::<u8>(), len)).into());
        CoTaskMemFree(Some(pidl.cast()));
        key
    }
}

fn changed() -> String {
    t(
        "回收站项目已变化，请刷新后重试。",
        "Recycle Bin items changed. Refresh and try again.",
    )
    .into()
}
fn uncertain() -> String {
    t(
        "未能确认操作结果，请刷新回收站。",
        "Could not verify the result. Refresh the Recycle Bin.",
    )
    .into()
}
fn invalid() -> String {
    t("请求格式无效。", "Invalid request.").into()
}
fn to_millis(time: windows::Win32::Foundation::FILETIME) -> Option<u64> {
    let stamp = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    (stamp / 10_000).checked_sub(11_644_473_600_000)
}

#[derive(Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    name: String,
    original: String,
    is_dir: bool,
    deleted: Option<u64>,
    size: Option<u64>,
}

fn leaf(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none()
        && !name.contains(['\\', '/', ':', '\0'])
}
fn describe(item: &IShellItem) -> Option<Row> {
    let props = item.cast::<IShellItem2>().ok()?;
    let parent = prop(&props, &FROM)?;
    if !Path::new(&parent).is_absolute() {
        return None;
    }
    let name = prop(&props, &NAME)
        .or_else(|| display(item, SIGDN_PARENTRELATIVEEDITING))
        .or_else(|| display(item, SIGDN_NORMALDISPLAY))
        .filter(|name| leaf(name))?;
    let original = Path::new(&parent).join(&name).to_str()?.to_owned();
    let deleted = unsafe { props.GetFileTime(&WHEN) }.ok().and_then(to_millis);
    let is_dir = unsafe { props.GetUInt32(&ATTRS) }
        .ok()
        .is_some_and(|bits| bits & 16 != 0);
    let size = (!is_dir)
        .then(|| unsafe { props.GetUInt64(&SIZE) }.ok())
        .flatten();
    Some(Row {
        id: String::new(),
        name,
        original,
        is_dir,
        size,
        deleted,
    })
}

// Tokens are window-local, expire at the next listing and are consumed
// on use. The webview never receives an internal path, PIDL or COM pointer.
#[derive(Default)]
pub(crate) struct Bin {
    snapshot: Mutex<HashMap<String, (Key, Row)>>,
}
fn selected(args: &Value) -> Result<Vec<&str>, String> {
    let ids = args["ids"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= LIMIT)
        .ok_or_else(invalid)?;
    let mut unique = HashSet::new();
    ids.iter()
        .map(|v| {
            v.as_str()
                .filter(|id| {
                    id.len() == 32
                        && id.bytes().all(|b| b.is_ascii_hexdigit())
                        && unique.insert(*id)
                })
                .ok_or_else(invalid)
        })
        .collect()
}
impl Bin {
    pub(crate) fn request(
        &self,
        args: &Value,
        hwnd: isize,
        cancelled: &dyn Fn() -> bool,
        notify: impl Fn(Progress),
    ) -> Result<Value, String> {
        let action = args["action"].as_str().ok_or_else(invalid)?;
        let _apt = Apartment::enter()?;
        let mut tickets = self.snapshot.try_lock().map_err(|_| changed())?;
        if action == "list" {
            let mut items = Vec::new();
            let mut seen = HashSet::new();
            let mut skipped = 0usize;
            let mut truncated = false;
            let mut bytes = 0usize;
            let mut failed = false;
            tickets.clear();
            visit(|item| {
                if cancelled() {
                    return false;
                }
                if items.len() >= LIMIT {
                    truncated = true;
                    return false;
                }
                if let Some(key) = identity(&item)
                    && seen.insert(key)
                    && let Some(mut row) = describe(&item)
                {
                    bytes += row.name.len() + row.original.len() + 200;
                    if bytes > 8 * 1024 * 1024 {
                        truncated = true;
                        return false;
                    }
                    let mut bytes = [0u8; 16];
                    if getrandom::fill(&mut bytes).is_err() {
                        failed = true;
                        return false;
                    }
                    let token = u128::from_le_bytes(bytes);
                    row.id = format!("{token:032x}");
                    tickets.insert(row.id.clone(), (key, row.clone()));
                    items.push(row);
                } else {
                    skipped += 1;
                }
                true
            })?;
            if failed || cancelled() {
                tickets.clear();
                return Err(uncertain());
            }
            return Ok(json!({"items":items,"truncated":truncated,"skipped":skipped}));
        }
        let restore = match action {
            "restore" => true,
            "delete" if args["acknowledged"] == true => false,
            _ => return Err(invalid()),
        };
        let ids = selected(args)?;
        let targets: Vec<_> = ids
            .iter()
            .map(|id| tickets.get(*id).cloned().ok_or_else(changed))
            .collect::<Result<_, _>>()?;
        let keys: HashSet<Key> = targets.iter().map(|x| x.0).collect();
        if keys.len() != targets.len() {
            return Err(changed());
        }
        let total = targets.len();
        let mut reporter = Reporter::new(args, total)?;
        let mut report = |phase, done, processed| {
            if let Some(mut progress) = reporter.sample(phase, done, Instant::now()) {
                progress.processed = processed;
                notify(progress);
            }
        };
        let mut processed = Tally::default();
        report(Phase::Checking, 0, processed);
        let mut live = HashMap::new();
        let mut ambiguous = HashSet::new();
        visit(|item| {
            if let Some(key) = identity(&item)
                && keys.contains(&key)
            {
                if live.insert(key, item).is_some() {
                    ambiguous.insert(key);
                } else if live.len() < total {
                    report(Phase::Checking, live.len(), processed);
                }
            }
            !cancelled()
        })?;
        if cancelled() {
            return Err(changed());
        }
        // Only a complete scan can classify missing and duplicate identities.
        report(Phase::Checking, total, processed);
        for id in ids {
            tickets.remove(id);
        }
        let mut attempted = HashMap::new();
        let mut failed = vec![];
        report(Phase::Processing, 0, processed);
        for (index, (key, mut row)) in targets.into_iter().enumerate() {
            row.id.clear();
            let result = (|| {
                let item = live.remove(&key).ok_or_else(changed)?;
                if ambiguous.contains(&key)
                    || identity(&item) != Some(key)
                    || describe(&item).as_ref() != Some(&row)
                {
                    return Err(changed());
                }
                if restore {
                    restore_item(&item, &row, hwnd)
                } else {
                    delete_item(&item, hwnd)
                }
            })();
            match result {
                Ok(()) => {
                    processed.add(row.size);
                    attempted.insert(key, row);
                }
                Err(message) => failed.push(json!({"name":row.name,"message":message})),
            }
            // Attempts include failures. Only the verified reply counts successes.
            report(Phase::Processing, index + 1, processed);
        }
        // Shell success can mean only that a command was accepted. Never
        // retry a mutation here: verify removal against a fresh namespace.
        report(Phase::Verifying, 0, processed);
        let mut remaining = HashSet::new();
        if !attempted.is_empty() {
            visit(|item| {
                if let Some(key) = identity(&item)
                    && attempted.contains_key(&key)
                {
                    remaining.insert(key);
                }
                true
            })
            .map_err(|_| uncertain())?;
        }
        let mut verified = Tally::default();
        for (key, row) in attempted {
            if remaining.contains(&key)
                || restore && std::fs::symlink_metadata(&row.original).is_err()
            {
                failed.push(json!({"name":row.name,"message":uncertain()}));
            } else {
                verified.add(row.size);
            }
            report(Phase::Verifying, verified.count + failed.len(), processed);
        }
        report(Phase::Verifying, total, processed);
        Ok(json!({
            "succeeded":verified.count, "succeededBytes":verified.bytes,
            "unknownSize":verified.unknown, "failed":failed
        }))
    }
}

fn restore_item(item: &IShellItem, row: &Row, hwnd: isize) -> Result<(), String> {
    let original = Path::new(&row.original);
    if !original.parent().is_some_and(Path::is_dir) {
        return Err(t(
            "原文件夹不可用，请先恢复或创建该文件夹。",
            "Restore or create the original folder first.",
        )
        .into());
    }
    match std::fs::symlink_metadata(original) {
        Ok(_) => {
            return Err(t(
                "原位置已有同名项目，未覆盖。",
                "An item with this name already exists. Nothing was overwritten.",
            )
            .into());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    unsafe {
        let handler: IContextMenu = item
            .BindToHandler(None, &BHID_SFUIObject)
            .map_err(|e| e.to_string())?;
        let menu = CreatePopupMenu().map_err(|e| e.to_string())?;
        let command = CMINVOKECOMMANDINFO {
            cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
            hwnd: HWND(hwnd as _),
            lpVerb: s!("undelete"),
            nShow: 1,
            fMask: 0x100, // CMIC_MASK_NOASYNC
            ..Default::default()
        };
        let result = handler
            .QueryContextMenu(menu, 0, 1, 0x7fff, CMF_NORMAL)
            .ok()
            .and_then(|_| handler.InvokeCommand(&command));
        let _ = DestroyMenu(menu);
        result.map_err(|e| e.to_string())
    }
}
fn delete_item(item: &IShellItem, hwnd: isize) -> Result<(), String> {
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        if hwnd != 0 {
            op.SetOwnerWindow(HWND(hwnd as _))
                .map_err(|e| e.to_string())?;
        }
        op.SetOperationFlags(FOF_NO_UI | FOF_NO_CONNECTED_ELEMENTS)
            .map_err(|e| e.to_string())?;
        op.DeleteItem(item, None).map_err(|e| e.to_string())?;
        op.PerformOperations().map_err(|e| e.to_string())?;
        if op
            .GetAnyOperationsAborted()
            .map_err(|e| e.to_string())?
            .as_bool()
        {
            return Err(uncertain());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_zero_is_known_and_missing_or_overflowing_sizes_are_partial() {
        let mut tally = Tally::default();
        tally.add(Some(0));
        assert_eq!((tally.count, tally.unknown, tally.bytes), (1, 0, 0));
        tally.add(None);
        tally.add(Some(u64::MAX));
        tally.add(Some(1));
        assert_eq!((tally.count, tally.unknown, tally.bytes), (4, 2, u64::MAX));
    }

    #[test]
    fn desktop_events_keep_their_format_and_never_publish_sizes() {
        let mut event = Reporter::new(&json!({"job":17}), 3)
            .unwrap()
            .sample(Phase::Processing, 2, Instant::now())
            .unwrap();
        event.processed.add(Some(12345));
        assert_eq!(json!(event), json!([17, "processing", 2, 3]));
    }

    #[test]
    fn bin_names_are_single_components() {
        assert!(leaf("测试 - file.1.txt"));
        for name in [
            "",
            ".",
            "..",
            r"..\file",
            "folder/file",
            r"C:\file",
            "file:stream",
            "x\0",
        ] {
            assert!(!leaf(name));
        }
    }
    #[test]
    fn ids_cannot_be_paths_or_mixed_with_unknown_input() {
        let id = "9b8eb2f6ecbb757340d5cc7b947324ac";
        assert_eq!(selected(&json!({"ids":[id]})).unwrap(), vec![id]);
        for ids in [
            json!([]),
            json!(["C:\\folder\\file"]),
            json!([id, id]),
            json!([id, null]),
            json!([id, ""]),
        ] {
            assert!(selected(&json!({"ids":ids})).is_err());
        }
    }
    #[test]
    fn permanent_operations_require_acknowledgement_and_live_tickets() {
        let bin = Bin::default();
        let id = "1234567890abcdef1234567890abcdef";
        for args in [
            json!({"action":"delete","ids":[id]}),
            json!({"action":"delete","ids":[id],"acknowledged":true}),
            json!({"action":"empty","acknowledged":true}),
            json!({"action":"restore","ids":[id]}),
        ] {
            assert!(
                bin.request(&args, 0, &|| false, |_| panic!("unexpected progress"))
                    .is_err()
            );
        }
    }
    #[test]
    fn progress_preserves_phase_boundaries_and_throttles_only_intermediate_updates() {
        let mut reporter = Reporter::new(&json!({"job":17}), 5).unwrap();
        let now = Instant::now();
        let mut events = Vec::new();
        for phase in [Phase::Checking, Phase::Processing, Phase::Verifying] {
            let start = now + PROGRESS_INTERVAL * events.len() as u32;
            events.push(reporter.sample(phase, 0, start).unwrap());
            assert_eq!(
                reporter.sample(phase, 1, start + Duration::from_millis(90)),
                None
            );
            events.push(
                reporter
                    .sample(phase, 2, start + PROGRESS_INTERVAL)
                    .unwrap(),
            );
            events.push(
                reporter
                    .sample(phase, 5, start + PROGRESS_INTERVAL)
                    .unwrap(),
            );
            assert_eq!(reporter.sample(phase, 5, start + PROGRESS_INTERVAL), None);
        }
        assert_eq!(
            json!(events),
            json!([
                [17, "checking", 0, 5],
                [17, "checking", 2, 5],
                [17, "checking", 5, 5],
                [17, "processing", 0, 5],
                [17, "processing", 2, 5],
                [17, "processing", 5, 5],
                [17, "verifying", 0, 5],
                [17, "verifying", 2, 5],
                [17, "verifying", 5, 5]
            ])
        );
    }
    #[test]
    fn progress_is_opt_in_and_only_accepts_exact_js_job_ids() {
        let mut legacy = Reporter::new(&json!({}), 1).unwrap();
        assert_eq!(legacy.sample(Phase::Processing, 1, Instant::now()), None);
        assert!(Reporter::new(&json!({"job":9_007_199_254_740_991u64}), 1).is_ok());
        for job in [
            json!(9_007_199_254_740_992u64),
            json!(-1),
            json!(1.5),
            json!("123"),
            Value::Null,
        ] {
            assert!(Reporter::new(&json!({"job":job}), 1).is_err());
        }
    }
    #[test]
    fn windows_dates_convert_to_unix_milliseconds() {
        let stamp = 116_444_736_000_000_000u64 + 987_000_000;
        assert_eq!(
            to_millis(windows::Win32::Foundation::FILETIME {
                dwLowDateTime: stamp as u32,
                dwHighDateTime: (stamp >> 32) as u32
            }),
            Some(98_700)
        );
        assert_eq!(to_millis(Default::default()), None);
    }
}
