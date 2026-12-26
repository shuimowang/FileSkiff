//! Per-root coverage of the directories that actually failed enumeration.
//! No extra directory reads on a search. Publish immutable snapshots to readers.
use super::{Store, path_key, within};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Denied,
    Busy,
    Other,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Issue {
    path: PathBuf,
    kind: Kind,
    code: Option<i32>,
}

pub(super) fn busy(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33 | 170 | 1237))
}

fn classify(e: &io::Error) -> Kind {
    if busy(e) {
        Kind::Busy
    } else if e.kind() == io::ErrorKind::PermissionDenied {
        Kind::Denied
    } else {
        Kind::Other
    }
}

fn wer(path: &Path) -> bool {
    static WER: OnceLock<Option<PathBuf>> = OnceLock::new();
    WER.get_or_init(|| {
        std::env::var_os("ProgramData").map(|dir| PathBuf::from(dir).join(r"Microsoft\Windows\WER"))
    })
    .as_ref()
    .is_some_and(|base| within(path, base))
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
struct Counts {
    denied: usize,
    busy: usize,
    other: usize,
    wer: usize,
}

impl Counts {
    fn add(&mut self, issue: &Issue) {
        match issue.kind {
            Kind::Denied => {
                self.denied += 1;
                self.wer += usize::from(wer(&issue.path));
            }
            Kind::Busy => self.busy += 1,
            Kind::Other => self.other += 1,
        }
    }
}

const LIMIT: usize = 8192;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Default)]
struct Details {
    paths: BTreeMap<String, Issue>,
    bytes: usize,
    overflow: Counts,
    total: Counts,
}

impl Details {
    fn insert(&mut self, issue: Issue) {
        let key = path_key(&issue.path);
        if let Some(previous) = self.paths.remove(&key) {
            self.subtract(&previous);
        }
        self.total.add(&issue);
        if self.paths.len() >= LIMIT || self.bytes + issue.path.as_os_str().len() > MAX_BYTES {
            self.overflow.add(&issue);
        } else {
            self.bytes += issue.path.as_os_str().len();
            self.paths.insert(key, issue);
        }
    }

    fn subtract(&mut self, old: &Issue) {
        self.bytes -= old.path.as_os_str().len();
        match old.kind {
            Kind::Denied => {
                self.total.denied -= 1;
                self.total.wer -= usize::from(wer(&old.path));
            }
            Kind::Busy => self.total.busy -= 1,
            Kind::Other => self.total.other -= 1,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Coverage {
    details: Arc<Details>,
    recovered: usize,
    cached: bool,
    dirty: bool,
    next_busy: Option<(Instant, usize)>,
}

#[derive(Deserialize, Serialize)]
struct Saved {
    issues: Vec<Issue>,
    recovered: usize,
    overflow: Counts,
}

impl Coverage {
    pub(super) fn new_scan() -> Self {
        Self {
            dirty: true,
            ..Self::default()
        }
    }

    pub(super) fn record(&mut self, path: &Path, e: &io::Error) {
        if e.kind() == io::ErrorKind::NotFound {
            self.forget_tree(path);
            return;
        }
        let issue = Issue {
            path: path.to_path_buf(),
            kind: classify(e),
            code: e.raw_os_error(),
        };
        if self.details.paths.get(&path_key(path)) == Some(&issue) {
            return;
        }
        if issue.kind == Kind::Busy && self.next_busy.is_none() {
            self.next_busy = Some((Instant::now() + Duration::from_millis(450), 0));
        }
        self.dirty = true;
        Arc::make_mut(&mut self.details).insert(issue);
    }

    pub(super) fn recovered(&mut self) {
        self.recovered += 1;
        self.dirty = true;
    }

    pub(super) fn success(&mut self, dir: &Path) {
        if self.details.paths.is_empty() {
            return;
        }
        let key = path_key(dir);
        if self.details.paths.contains_key(&key) {
            let data = Arc::make_mut(&mut self.details);
            if let Some(previous) = data.paths.remove(&key) {
                data.subtract(&previous);
                self.recovered();
            }
        }
    }

    pub(super) fn forget_tree(&mut self, dir: &Path) {
        if self.details.paths.is_empty() {
            return;
        }
        let key = path_key(dir);
        let prefix = format!("{key}\\");
        let mut keys = self
            .details
            .paths
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        if self.details.paths.contains_key(&key) {
            keys.push(key);
        }
        if keys.is_empty() {
            return;
        }
        self.dirty = true;
        let data = Arc::make_mut(&mut self.details);
        for k in keys {
            if let Some(previous) = data.paths.remove(&k) {
                data.subtract(&previous);
            }
        }
    }

    pub(super) fn read(db: &Store, root: &Path) -> Option<Self> {
        let raw = db.read_coverage(root).ok()??;
        if raw.len() > 10 * 1024 * 1024 {
            return None;
        }
        let saved: Saved = serde_json::from_str(&raw).ok()?;
        if saved.issues.len() > LIMIT
            || saved.recovered > u32::MAX as usize
            || [
                saved.overflow.denied,
                saved.overflow.busy,
                saved.overflow.other,
                saved.overflow.wer,
            ]
            .iter()
            .any(|n| *n > u32::MAX as usize)
        {
            return None;
        }
        let mut d = Details {
            total: saved.overflow,
            overflow: saved.overflow,
            ..Default::default()
        };
        for issue in saved.issues {
            if !within(&issue.path, root)
                || issue
                    .path
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                return None;
            }
            d.insert(issue);
        }
        let next_busy = (d.total.busy > 0).then(|| (Instant::now(), 0));
        Some(Self {
            details: Arc::new(d),
            cached: true,
            dirty: false,
            recovered: saved.recovered,
            next_busy,
        })
    }

    pub(super) fn save(&mut self, db: &mut Store, root: &Path) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let payload = Saved {
            issues: self.details.paths.values().cloned().collect(),
            recovered: self.recovered,
            overflow: self.details.overflow,
        };
        db.write_coverage(
            root,
            &serde_json::to_string(&payload).map_err(|e| e.to_string())?,
        )?;
        self.dirty = false;
        Ok(())
    }

    pub(super) fn retries(&mut self, now: Instant, user: Option<&super::Retry>) -> Vec<PathBuf> {
        let due = self.next_busy.filter(|(at, _)| now >= *at);
        if user.is_none() && due.is_none() {
            return vec![];
        }
        if let Some((_, attempt)) = due {
            self.next_busy = [2, 8]
                .get(attempt)
                .filter(|_| self.details.total.busy > 0)
                .map(|secs| (now + Duration::from_secs(*secs), attempt + 1));
        }
        if user.is_some_and(|u| u.scope.is_none() && u.drives.is_empty()) {
            self.cached = false;
        }
        self.details
            .paths
            .values()
            .filter(|i| {
                (i.kind == Kind::Busy && due.is_some())
                    || user.is_some_and(|request| {
                        if let Some(scope) = &request.scope
                            && !within(&i.path, scope)
                            && !within(scope, &i.path)
                        {
                            return false;
                        }
                        request.drives.is_empty()
                            || request
                                .drives
                                .iter()
                                .any(|d| within(&i.path, Path::new(&format!("{d}\\"))))
                    })
            })
            .map(|i| i.path.clone())
            .collect()
    }

    pub(super) fn boundary(&self, folder: &Path) -> Option<PathBuf> {
        self.blocking_issue(folder).map(|x| x.path.clone())
    }

    pub(super) fn reconcile(&mut self, dir: &Path, items: &[crate::files::Entry]) {
        if self.details.paths.is_empty() {
            return;
        }
        let prefix = format!("{}\\", path_key(dir));
        let pending: Vec<_> = self
            .details
            .paths
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter_map(|(_, i)| {
                i.path
                    .strip_prefix(dir)
                    .ok()
                    .and_then(|p| p.iter().next())
                    .map(|first| dir.join(first))
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        let names = items
            .iter()
            .filter(|e| e.is_dir && e.attributes & super::scan::REPARSE == 0)
            .map(|e| path_key(Path::new(&e.path)))
            .collect::<std::collections::BTreeSet<_>>();
        for p in pending {
            if !names.contains(&path_key(&p)) {
                self.forget_tree(&p);
            }
        }
    }

    fn blocking_issue(&self, folder: &Path) -> Option<&Issue> {
        if self.details.paths.is_empty() {
            return None;
        }
        folder
            .ancestors()
            .find_map(|p| self.details.paths.get(&path_key(p)))
    }
}

pub(super) type Snapshot = BTreeMap<PathBuf, Coverage>;

pub(super) fn describe(snapshot: &Snapshot, scope: Option<&Path>) -> Value {
    let mut totals = Counts::default();
    let mut recovered = 0;
    let mut roots = vec![];
    let mut examples = Vec::new();
    let mut issue = None;
    for (root, c) in snapshot {
        // The all-drive hot path uses precomputed counts. A folder query only
        // walks a B-tree range of known gaps, never the index or filesystem.
        let mut n = c.details.total;
        let mut restored = c.recovered;
        let mut sample = |i: &Issue| {
            if examples.len() < 36 {
                examples.push(i.clone());
            }
        };
        if let Some(scope) = scope.filter(|s| !within(root, s)) {
            if !within(scope, root) {
                continue;
            }
            n = Counts::default();
            restored = 0;
            if let Some(parent) = c.blocking_issue(scope) {
                n.add(parent);
                issue = Some(parent.kind);
                sample(parent);
            } else {
                let prefix = format!("{}\\", path_key(scope));
                let mut last = None;
                let mut count = 0;
                for (_, i) in c
                    .details
                    .paths
                    .range(prefix.clone()..)
                    .take_while(|(k, _)| k.starts_with(&prefix))
                {
                    n.add(i);
                    if count < 3 && last != i.path.parent() {
                        sample(i);
                        last = i.path.parent();
                        count += 1;
                    }
                }
            }
        } else {
            if let Some(item) = scope.and_then(|s| c.blocking_issue(s)) {
                issue = Some(item.kind);
            }
            let mut last = None;
            let mut added = 0;
            for i in c.details.paths.values() {
                if added >= 3 {
                    break;
                }
                if last == i.path.parent() {
                    continue;
                }
                last = i.path.parent();
                sample(i);
                added += 1;
            }
        }
        if n.denied + n.busy + n.other + restored == 0 {
            continue;
        }
        totals.denied += n.denied;
        totals.busy += n.busy;
        totals.other += n.other;
        totals.wer += n.wer;
        recovered += restored;
        roots.push(json!({
            "root":root,"denied":n.denied,"busy":n.busy,"other":n.other,
            "wer":n.wer,"recovered":restored,"cached":c.cached
        }));
    }
    json!({
        "denied":totals.denied,"busy":totals.busy,"other":totals.other,"wer":totals.wer,
        "recovered":recovered,"roots":roots,"examples":examples,"scopeIssue":issue,
        "scopeSkipped":scope.map(|_|totals.denied+totals.busy+totals.other)
    })
}

#[cfg(test)]
mod tests {
    use super::super::Retry;
    use super::*;
    #[test]
    fn count_failures_once_and_retry_only_busy_until_released() {
        let mut c = Coverage::new_scan();
        let a = Path::new(r"C:\test\private");
        let b = Path::new(r"C:\test\busy");
        let x = Path::new(r"C:\test\gone");
        for _ in 0..3 {
            c.record(a, &io::Error::from_raw_os_error(5));
        }
        c.record(b, &io::Error::from_raw_os_error(32));
        c.record(x, &io::Error::from_raw_os_error(3));
        assert_eq!(
            (
                c.details.total.denied,
                c.details.total.busy,
                c.details.total.other
            ),
            (1, 1, 0)
        );
        let mut now = Instant::now();
        for _ in 0..3 {
            now += Duration::from_secs(12);
            assert_eq!(c.retries(now, None), [b.to_owned()]);
            c.record(b, &io::Error::from_raw_os_error(32));
        }
        assert!(c.retries(now + Duration::from_secs(120), None).is_empty());
        c.success(b);
        c.success(b);
        assert_eq!(c.recovered, 1);
        assert_eq!(c.details.total.busy, 0);
        let mut req = Retry {
            scope: None,
            drives: vec!["D:".into()],
        };
        assert!(c.retries(now, Some(&req)).is_empty());
        req.drives = vec!["C:".into()];
        assert_eq!(c.retries(now, Some(&req)), [a.to_owned()]);
        req.scope = Some(b.to_owned());
        assert!(c.retries(now, Some(&req)).is_empty());
    }

    #[test]
    fn scoped_status_separates_similar_prefixes_and_ancestors() {
        let mut c = Coverage::new_scan();
        let a = Path::new(r"C:\项目\A");
        let b = Path::new(r"C:\项目二\B");
        c.record(a, &io::Error::from_raw_os_error(5));
        c.record(b, &io::Error::from_raw_os_error(123));
        let snap = Snapshot::from([(PathBuf::from("C:\\"), c.clone())]);
        let v = describe(&snap, Some(Path::new(r"c:\项目")));
        assert_eq!(v["scopeSkipped"], 1);
        assert_eq!(v["scopeIssue"], Value::Null);
        assert_eq!(v["other"], 0);
        assert_eq!(v["examples"][0]["path"], a.to_str().unwrap());
        assert_eq!(
            describe(&snap, Some(&a.join("nested")))["scopeIssue"],
            "denied"
        );
        assert_eq!(
            describe(&snap, Some(Path::new(r"D:\项目")))["scopeSkipped"],
            0
        );
        c.forget_tree(Path::new(r"C:\项目"));
        assert_eq!(c.details.total.denied, 0);
        assert_eq!(c.details.total.other, 1);
    }
}
