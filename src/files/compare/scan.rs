//! Pair directories before descending. A missing item can be reported only
//! after a complete enumeration on both sides and a negative lookup at the
//! destination. The scanner never calls a write API or follows a reparse point.
use super::{Item, Progress, Row, Snapshot, Status, Tree, identity, path_key, t};
use std::{
    collections::{BTreeMap, HashMap, HashSet, btree_map},
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::ERROR_FILE_NOT_FOUND,
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
        FILE_ATTRIBUTE_UNPINNED, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
    },
};

pub(super) const UNSAFE: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_DEVICE
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_UNPINNED;
const ENTRIES: usize = 100_000;
const DEPTH: usize = 128;
const MEMORY: usize = 96 * 1024 * 1024;
const CHUNK: usize = 256 * 1024;
const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

fn roots_error() -> String {
    t(
        "请选择两个互不包含的本地 NTFS 或 ReFS 文件夹。",
        "Select two local NTFS or ReFS folders that do not contain each other.",
    )
    .into()
}
pub(super) fn blocked() -> String {
    t(
        "无法安全读取此位置，请检查权限、链接或文件变更。",
        "Cannot read this location safely. Check permissions, links and recent changes.",
    )
    .into()
}
fn conflict() -> String {
    t(
        "同名项目的类型或大小写不一致。",
        "The items differ in type or name casing.",
    )
    .into()
}
fn limit() -> String {
    t(
        "目录超出比较范围，请选择较小的文件夹。",
        "The folders exceed the comparison limits. Choose smaller folders.",
    )
    .into()
}

pub(super) fn open(path: &Path, access: u32, sharing: u32) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | access)
        .share_mode(sharing)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(path)
}

fn absent(path: &Path) -> bool {
    // A long name in the other list may also own this DOS short name.
    // A missing parent, permission error or sharing violation is not absence.
    open(path, 0, SHARE)
        .is_err_and(|error| error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32))
}

#[derive(Clone, Copy)]
struct Metadata {
    attributes: u32,
    created: u64,
    size: u64,
    modified: u64,
}
impl Metadata {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            attributes: meta.file_attributes(),
            created: meta.creation_time(),
            size: meta.file_size(),
            modified: meta.last_write_time(),
        }
    }
    fn directory(self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }
    fn safe(self) -> bool {
        self.attributes & UNSAFE == 0
            && (self.directory() || crate::files::copying::regular(self.attributes))
    }
    fn hidden(self, hidden: bool, system: bool) -> bool {
        self.attributes & FILE_ATTRIBUTE_HIDDEN != 0
            && (!hidden || (!system && self.attributes & FILE_ATTRIBUTE_SYSTEM != 0))
    }
    fn same(self, other: Self) -> bool {
        self.attributes == other.attributes
            && self.created == other.created
            && (self.directory() || (self.size == other.size && self.modified == other.modified))
    }
}

struct Held {
    file: File,
    item: Item,
    meta: Metadata,
}
impl Held {
    fn child(path: &Path, relative: PathBuf, seen: Metadata, volume: u64) -> Option<Self> {
        if !seen.safe() {
            return None;
        }
        let access = if seen.directory() {
            FILE_LIST_DIRECTORY | FILE_TRAVERSE
        } else {
            FILE_READ_DATA
        };
        let file = open(path, access, FILE_SHARE_READ).ok()?;
        let meta = Metadata::from(&file.metadata().ok()?);
        if !seen.same(meta) {
            return None;
        }
        let id = identity::identify(&file)?;
        if id.volume != volume {
            return None;
        }
        let change = identity::change_time(&file)?;
        let item = Item {
            relative,
            directory: meta.directory(),
            size: if meta.directory() { 0 } else { meta.size },
            modified: meta.modified,
            change,
            id,
        };
        Some(Self { file, item, meta })
    }

    fn unchanged(&self) -> bool {
        identity::identify(&self.file) == Some(self.item.id)
            && identity::change_time(&self.file) == Some(self.item.change)
            && self
                .file
                .metadata()
                .is_ok_and(|m| self.meta.same(Metadata::from(&m)))
    }
}

// Pin ancestors from the drive root outwards. No canonicalization, child
// lookup or listing is allowed before its parent is known safe and pinned.
struct Root {
    path: PathBuf,
    held: Held,
    ancestors: Vec<(File, identity::Identity)>,
}
impl Root {
    fn open(path: &Path, progress: &Progress) -> Result<Self, String> {
        if !path.is_absolute()
            || !identity::local(path)
            || path.to_str().is_none()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(roots_error());
        }
        let chain = path.ancestors().take(DEPTH + 2).collect::<Vec<_>>();
        if chain.len() > DEPTH + 1 {
            return Err(limit());
        }
        let mut ancestors = Vec::new();
        for part in chain.into_iter().rev() {
            progress.check()?;
            if let Some(parent) = part.parent() {
                let name = part
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(roots_error)?;
                crate::files::child_path(parent, name).map_err(|_| roots_error())?;
            }
            let list = if part == path { FILE_LIST_DIRECTORY } else { 0 };
            let file =
                open(part, FILE_TRAVERSE | list, FILE_SHARE_READ).map_err(|_| roots_error())?;
            let meta = Metadata::from(&file.metadata().map_err(|_| roots_error())?);
            if !meta.directory() || !meta.safe() {
                return Err(roots_error());
            }
            if part == path {
                let id = identity::stable(&file).ok_or_else(roots_error)?;
                let path = identity::canonical(path).ok_or_else(roots_error)?;
                let change = identity::change_time(&file).ok_or_else(roots_error)?;
                let item = Item {
                    relative: PathBuf::new(),
                    directory: true,
                    size: 0,
                    modified: meta.modified,
                    change,
                    id,
                };
                return Ok(Self {
                    path,
                    held: Held { file, item, meta },
                    ancestors,
                });
            }
            let id = identity::identify(&file).ok_or_else(roots_error)?;
            ancestors.push((file, id));
        }
        Err(roots_error())
    }
    fn tree(&self) -> Tree {
        Tree {
            root: self.path.clone(),
            id: self.held.item.id,
            dirs: HashMap::new(),
        }
    }
}

// Both scan and apply must reject replaced roots and hold every ancestor
// until the final operation has finished.
pub(super) fn pin(tree: &Tree, progress: &Progress) -> Result<Vec<File>, String> {
    let root = Root::open(&tree.root, progress)?;
    if root.held.item.id != tree.id || root.path != tree.root {
        return Err(blocked());
    }
    let mut handles: Vec<_> = root.ancestors.into_iter().map(|(file, _)| file).collect();
    handles.push(root.held.file);
    Ok(handles)
}

struct Name {
    leaf: String,
    meta: Option<Metadata>,
}
#[derive(Default)]
struct Pair {
    names: [Option<Name>; 2],
    suppressed: bool,
    ambiguous: bool,
}
struct Frame {
    relative: PathBuf,
    // Keep these guards until the last child of this frame has been checked.
    held: [Option<Held>; 2],
    children: btree_map::IntoValues<String, Pair>,
}

struct Scan<'a> {
    trees: [Tree; 2],
    rows: Vec<Row>,
    visited: HashSet<[u8; 32]>,
    remaining: usize,
    entries: usize,
    progress: &'a Progress,
    content: bool,
    hidden: bool,
    system: bool,
    buffers: Option<[Vec<u8>; 2]>,
}

impl Scan<'_> {
    fn charge(&mut self, amount: usize) -> Result<(), String> {
        self.remaining = self.remaining.checked_sub(amount).ok_or_else(limit)?;
        Ok(())
    }

    // Keep filtered names in the pairing map: their visible counterparts
    // must never become one-sided copy candidates. An enumeration error
    // invalidates the entire sibling list, even when some names were read.
    fn children(
        &mut self,
        dirs: &[Option<Held>; 2],
        relative: &Path,
    ) -> Result<Option<BTreeMap<String, Pair>>, String> {
        let mut groups = BTreeMap::<String, Pair>::new();
        for (side, dir) in dirs.iter().enumerate() {
            if dir.is_none() {
                continue;
            }
            let path = self.trees[side].root.join(relative);
            let Ok(listing) = fs::read_dir(&path) else {
                return Ok(None);
            };
            for next in listing {
                self.progress.check()?;
                let Ok(entry) = next else {
                    return Ok(None);
                };
                let Ok(leaf) = entry.file_name().into_string() else {
                    return Ok(None);
                };
                let meta = entry.metadata().ok().map(|m| Metadata::from(&m));
                let key = path_key(Path::new(&leaf));
                // Charge the map, queued names and potential result storage
                // even for filtered names. Long relative paths add up fast.
                self.charge(96 + leaf.len() + key.len())?;
                let group = groups.entry(key).or_default();
                if group.names.iter().all(Option::is_none) || group.names[side].is_some() {
                    self.entries += 1;
                    if self.entries > ENTRIES {
                        return Err(limit());
                    }
                    self.charge(384 + 4 * (relative.as_os_str().len() + 1 + leaf.len()))?;
                }
                if meta.is_some_and(|m| m.hidden(self.hidden, self.system)) {
                    group.suppressed = true;
                }
                if group.names[side].is_some() {
                    group.ambiguous = true;
                } else {
                    group.names[side] = Some(Name { leaf, meta });
                }
            }
        }
        if dirs.iter().flatten().any(|dir| !dir.unchanged()) {
            return Err(blocked());
        }
        Ok(Some(groups))
    }

    fn compare(&mut self, left: &mut Held, right: &mut Held) -> Result<Status, String> {
        if left.item.size != right.item.size {
            return Ok(Status::Different);
        }
        if !self.content {
            return Ok(if left.item.modified == right.item.modified {
                Status::Unverified
            } else {
                Status::Time
            });
        }
        let mut remaining = left.item.size;
        let [a, b] = self
            .buffers
            .get_or_insert_with(|| [vec![0; CHUNK], vec![0; CHUNK]]);
        while remaining != 0 {
            self.progress.check()?;
            let n = remaining.min(CHUNK as u64) as usize;
            if left.file.read_exact(&mut a[..n]).is_err() {
                return Ok(Status::Blocked);
            }
            self.progress.bytes(n as u64);
            self.progress.check()?;
            if right.file.read_exact(&mut b[..n]).is_err() {
                return Ok(Status::Blocked);
            }
            self.progress.bytes(n as u64);
            if a[..n] != b[..n] {
                return Ok(Status::Different);
            }
            remaining -= n as u64;
        }
        Ok(Status::Same)
    }

    fn record(&mut self, relative: PathBuf, held: [Option<Held>; 2], status: Status) {
        let [left, right] = held.map(|p| p.map(|h| h.item));
        let reason = match status {
            Status::Blocked => blocked(),
            Status::Conflict => conflict(),
            _ => String::new(),
        };
        self.rows.push(Row {
            relative,
            left,
            right,
            status,
            reason,
        });
    }

    fn pair(&mut self, frame: &Frame, pair: Pair) -> Result<Option<Frame>, String> {
        // Suppression applies to both sides. Revealing the visible name as
        // missing on the other side would expose the filtered counterpart.
        if pair.suppressed {
            return Ok(None);
        }
        let name = &pair.names.iter().flatten().next().ok_or_else(blocked)?.leaf;
        let relative = frame.relative.join(name);
        self.progress.visit(&relative);
        let mut ambiguous = pair.ambiguous;
        let mut unsafe_item = false;
        let mut held = [None, None];
        for side in 0..2 {
            let parent = self.trees[side].root.join(&frame.relative);
            if let Some(candidate) = &pair.names[side] {
                if *name != candidate.leaf {
                    ambiguous = true;
                }
                self.progress.check()?;
                held[side] = candidate.meta.and_then(|seen| {
                    let path = crate::files::child_path(&parent, &candidate.leaf).ok()?;
                    Held::child(
                        &path,
                        frame.relative.join(&candidate.leaf),
                        seen,
                        self.trees[side].id.volume,
                    )
                });
                if held[side].is_none() {
                    unsafe_item = true;
                }
            } else if frame.held[side].is_some() {
                // Only probe a physically present, pinned parent.
                if !crate::files::child_path(&parent, name).is_ok_and(|path| absent(&path)) {
                    unsafe_item = true;
                }
            }
        }
        let status = if unsafe_item {
            Status::Blocked
        } else if ambiguous
            || matches!(&held,[Some(a),Some(b)] if a.item.directory!=b.item.directory)
        {
            Status::Conflict
        } else if held.iter().flatten().any(|p| p.item.directory) {
            // An unexpected alias or a second path into the same subtree
            // cannot establish independent left and right copies.
            if held
                .iter()
                .flatten()
                .any(|p| !self.visited.insert(p.item.id.fingerprint()))
            {
                self.record(relative, held, Status::Blocked);
                return Ok(None);
            }
            let Some(groups) = self.children(&held, &relative)? else {
                self.record(relative, held, Status::Blocked);
                return Ok(None);
            };
            for (side, directory) in held.iter().enumerate() {
                if let Some(pin) = directory {
                    if self.trees[side]
                        .dirs
                        .insert(path_key(&relative), pin.item.id)
                        .is_some()
                    {
                        return Err(blocked());
                    }
                }
            }
            if !groups.is_empty() {
                return Ok(Some(Frame {
                    relative,
                    held,
                    children: groups.into_values(),
                }));
            }
            // Two empty directories need no action. A directory holding
            // only hidden entries was nonempty above, so it won't appear.
            match &held {
                [Some(_), Some(_)] => return Ok(None),
                [Some(_), None] => Status::Left,
                _ => Status::Right,
            }
        } else {
            match &mut held {
                [Some(left), Some(right)] => self.compare(left, right)?,
                [Some(_), None] => Status::Left,
                [None, Some(_)] => Status::Right,
                _ => Status::Blocked,
            }
        };
        let status = if held.iter().flatten().all(Held::unchanged) {
            status
        } else {
            Status::Blocked
        };
        self.record(relative, held, status);
        Ok(None)
    }
}

pub(super) fn scan(
    left: &Path,
    right: &Path,
    content: bool,
    hidden: bool,
    system: bool,
    progress: &Progress,
) -> Result<Snapshot, String> {
    progress.check()?;
    let left = Root::open(left, progress)?;
    let right = Root::open(right, progress)?;
    let a = left.held.item.id;
    let b = right.held.item.id;
    if a == b
        || left.ancestors.iter().any(|(_, id)| *id == b)
        || right.ancestors.iter().any(|(_, id)| *id == a)
        || path_key(&left.path) == path_key(&right.path)
    {
        return Err(roots_error());
    }
    let mut scan = Scan {
        trees: [left.tree(), right.tree()],
        rows: Vec::new(),
        visited: HashSet::from([a.fingerprint(), b.fingerprint()]),
        remaining: MEMORY,
        entries: 0,
        progress,
        content,
        hidden,
        system,
        buffers: None,
    };
    let held = [Some(left.held), Some(right.held)];
    let relative = PathBuf::new();
    let groups = scan.children(&held, &relative)?.ok_or_else(blocked)?;
    let mut stack = vec![Frame {
        relative,
        held,
        children: groups.into_values(),
    }];
    // An explicit stack bounds both recursion and open directory handles.
    while !stack.is_empty() {
        progress.check()?;
        let depth = stack.len();
        let frame = stack.last_mut().ok_or_else(blocked)?;
        if let Some(pair) = frame.children.next() {
            if depth > DEPTH {
                return Err(limit());
            }
            if let Some(child) = scan.pair(frame, pair)? {
                stack.push(child);
            }
        } else {
            if frame.held.iter().flatten().any(|p| !p.unchanged()) {
                return Err(blocked());
            }
            stack.pop();
        }
    }
    progress.check()?;
    if left
        .ancestors
        .iter()
        .chain(&right.ancestors)
        .any(|(pin, id)| identity::identify(pin) != Some(*id))
    {
        return Err(blocked());
    }
    let [left, right] = scan.trees;
    Ok(Snapshot {
        left,
        right,
        rows: scan.rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::{ffi::OsStrExt, fs::symlink_dir},
        time::{Duration, UNIX_EPOCH},
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, SetFileAttributesW};

    fn sample() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("Left");
        let b = root.path().join("Right");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        (root, a, b)
    }
    fn row<'a>(s: &'a Snapshot, path: &str) -> &'a Row {
        s.rows
            .iter()
            .find(|r| r.relative == Path::new(path))
            .unwrap_or_else(|| panic!("missing {path}"))
    }
    fn compare(a: &Path, b: &Path, content: bool) -> Snapshot {
        scan(a, b, content, false, false, &Progress::new()).unwrap()
    }
    fn attrs(f: &Path, flags: u32) {
        let name: Vec<_> = f.as_os_str().encode_wide().chain([0]).collect();
        assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), flags) }, 0);
    }
    fn date(path: &Path, offset: u64) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset))
            .unwrap();
    }

    #[test]
    fn paired_files_and_empty_directories() {
        let (_root, a, b) = sample();
        fs::create_dir_all(a.join("旅行/相册")).unwrap();
        fs::write(a.join("旅行/自述.txt"), b"left").unwrap();
        fs::create_dir(b.join("Empty")).unwrap();
        for root in [&a, &b] {
            fs::create_dir(root.join("Both")).unwrap();
            fs::write(root.join("Both/zero.txt"), b"").unwrap();
            fs::write(root.join("Both/same.bin"), vec![42u8; CHUNK + 13]).unwrap();
        }
        fs::write(a.join("Different"), b"12").unwrap();
        fs::write(b.join("Different"), b"123").unwrap();
        fs::create_dir(a.join("Conflict")).unwrap();
        fs::write(a.join("Conflict/not-listed"), b"no").unwrap();
        fs::write(b.join("Conflict"), b"other").unwrap();
        fs::write(a.join("A.txt"), b"1").unwrap();
        fs::write(b.join("a.txt"), b"1").unwrap();
        let r = compare(&a, &b, true);
        assert_eq!(r.rows.len(), 8);
        assert_eq!(row(&r, "旅行/自述.txt").status, Status::Left);
        assert!(row(&r, "旅行/相册").left.as_ref().unwrap().directory);
        assert_eq!(row(&r, "Empty").status, Status::Right);
        assert_eq!(row(&r, "Both/zero.txt").status, Status::Same);
        assert_eq!(row(&r, "Both/same.bin").status, Status::Same);
        assert_eq!(row(&r, "Different").status, Status::Different);
        assert_eq!(row(&r, "Conflict").status, Status::Conflict);
        let collision = row(&r, "A.txt");
        assert_eq!(collision.status, Status::Conflict);
        assert_eq!(
            collision.right.as_ref().unwrap().relative,
            Path::new("a.txt")
        );
        assert!(r.left.dirs.contains_key("旅行"));
        assert!(!r.left.dirs.contains_key("conflict"));
    }

    #[test]
    fn fast_mode_does_not_claim_equality() {
        let (_root, a, b) = sample();
        let mut bytes = vec![7u8; CHUNK * 2 + 1];
        for d in [&a, &b] {
            fs::write(d.join("same-body"), b"equal").unwrap();
        }
        fs::write(a.join("tail"), &bytes).unwrap();
        bytes[CHUNK * 2] = 4;
        fs::write(b.join("tail"), &bytes).unwrap();
        date(&a.join("tail"), 0);
        date(&b.join("tail"), 0);
        date(&a.join("same-body"), 10);
        date(&b.join("same-body"), 20);
        let fast = compare(&a, &b, false);
        assert_eq!(row(&fast, "tail").status, Status::Unverified);
        assert_eq!(row(&fast, "same-body").status, Status::Time);
        let full = compare(&a, &b, true);
        assert_eq!(row(&full, "tail").status, Status::Different);
        assert_eq!(row(&full, "same-body").status, Status::Same);
    }

    #[test]
    fn masked_and_busy_items_never_become_one_sided() {
        let (_root, a, b) = sample();
        let secret = a.join("hidden-only");
        fs::create_dir(&secret).unwrap();
        fs::write(secret.join("inside"), b"hidden").unwrap();
        attrs(&secret.join("inside"), FILE_ATTRIBUTE_HIDDEN);
        for d in [&a, &b] {
            fs::write(d.join("protected"), b"system").unwrap();
            fs::write(d.join("busy"), b"open").unwrap();
        }
        attrs(
            &a.join("protected"),
            FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM,
        );
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(a.join("busy"))
            .unwrap();
        let filtered = compare(&a, &b, false);
        assert_eq!(filtered.rows.len(), 1);
        let busy = row(&filtered, "busy");
        assert_eq!(busy.status, Status::Blocked);
        assert!(!busy.reason.is_empty());
        assert_eq!(
            scan(&a, &b, false, true, false, &Progress::new())
                .unwrap()
                .rows
                .len(),
            2
        );
        drop(guard);
        let all = scan(&a, &b, true, true, true, &Progress::new()).unwrap();
        assert_eq!(row(&all, "protected").status, Status::Same);
        assert_eq!(row(&all, "hidden-only/inside").status, Status::Left);
        attrs(&a.join("protected"), FILE_ATTRIBUTE_NORMAL);
        attrs(&secret.join("inside"), FILE_ATTRIBUTE_NORMAL);
    }

    #[test]
    fn rejects_overlapping_roots_and_aliases() {
        let (root, a, b) = sample();
        let child = a.join("sub");
        fs::create_dir(&child).unwrap();
        for (l, r) in [(&a, &a), (&a, &child), (&child, &a)] {
            assert!(scan(l, r, false, false, false, &Progress::new()).is_err());
        }
        fs::write(a.join("item"), b"held").unwrap();
        fs::hard_link(a.join("item"), b.join("alias")).unwrap();
        let blocked = compare(&a, &b, false);
        assert_eq!(row(&blocked, "item").status, Status::Blocked);
        assert_eq!(row(&blocked, "alias").status, Status::Blocked);
        let outside = root.path().join("Elsewhere");
        fs::create_dir_all(outside.join("inner")).unwrap();
        fs::write(outside.join("inner/marker"), b"never follow").unwrap();
        let link = a.join("redirect");
        if symlink_dir(&outside, &link).is_ok() {
            assert!(
                scan(
                    &link.join("inner"),
                    &b,
                    false,
                    false,
                    false,
                    &Progress::new()
                )
                .is_err()
            );
            let guarded = compare(&a, &b, false);
            assert_eq!(row(&guarded, "redirect").status, Status::Blocked);
            assert!(!guarded.rows.iter().any(|r| r.relative.ends_with("marker")));
        }
    }

    #[test]
    fn pin_rejects_root_replacement_and_protects_active_paths() {
        let (root, a, b) = sample();
        let snapshot = compare(&a, &b, false);
        let moved = root.path().join("previous");
        let guard = pin(&snapshot.left, &Progress::new()).unwrap();
        assert!(!guard.is_empty());
        assert!(fs::rename(&a, &moved).is_err());
        drop(guard);
        fs::rename(&a, &moved).unwrap();
        fs::create_dir(&a).unwrap();
        assert!(pin(&snapshot.left, &Progress::new()).is_err());
        assert!(pin(&snapshot.right, &Progress::new()).is_ok());
    }

    #[test]
    fn bounded_traversal_and_cancellation() {
        let (_root, a, b) = sample();
        let progress = Progress::new();
        progress.cancel();
        assert!(scan(&a, &b, true, true, true, &progress).is_err());
        let mut path = a.clone();
        for _ in 0..=DEPTH {
            path.push("D");
            fs::create_dir(&path).unwrap();
        }
        assert!(scan(&a, &b, false, false, false, &Progress::new()).is_err());
    }
}
