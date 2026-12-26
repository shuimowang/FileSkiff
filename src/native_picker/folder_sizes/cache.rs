//! Disposable, profile-local folder size hints. Only the size worker calls
//! this module. No directory names or paths are written to disk.
use crate::{
    files::{identity, path_key},
    preferences::WriteLock,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::{FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ};

pub(crate) const FILE_NAME: &str = "folder-sizes.bin";
const MARKER: &[u8] = b"FileSkiff.FolderSizes/1\0";
const LIMIT: usize = 4096;
const TTL: u64 = 600;
const RECORD: usize = 32 + 3 * 8;
const MAX: usize = MARKER.len() + 32 + RECORD * LIMIT;
type Key = [u8; 32];
type Entries = HashMap<Key, Entry>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Entry {
    stamp: u64,
    bytes: u64,
    at: u64,
}

impl Entry {
    fn current(self, now: u64) -> bool {
        now.checked_sub(self.at).is_some_and(|age| age < TTL)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn key(path: &Path) -> Key {
    Sha256::digest(path_key(path).as_bytes()).into()
}

fn encode(entries: &Entries) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(MARKER.len() + 32 + entries.len() * RECORD);
    bytes.extend_from_slice(MARKER);
    for (key, entry) in entries {
        bytes.extend_from_slice(key);
        for field in [entry.stamp, entry.bytes, entry.at] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&Sha256::digest(&bytes));
    bytes
}

fn parse(file: &File) -> Option<Entries> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take(MAX as u64 + 1).read_to_end(&mut buf).ok()?;
    let (body, digest) = buf.split_at_checked(buf.len().checked_sub(32)?)?;
    let rows = body.strip_prefix(MARKER)?;
    if buf.len() > MAX || !rows.len().is_multiple_of(RECORD) || &Sha256::digest(body)[..] != digest
    {
        return None;
    }
    let mut entries = HashMap::with_capacity(rows.len() / RECORD);
    for row in rows.as_chunks::<RECORD>().0 {
        let id: Key = row[..32].try_into().ok()?;
        let entry = Entry {
            stamp: u64::from_le_bytes(row[32..40].try_into().ok()?),
            bytes: u64::from_le_bytes(row[40..48].try_into().ok()?),
            at: u64::from_le_bytes(row[48..56].try_into().ok()?),
        };
        if entries.insert(id, entry).is_some() {
            return None;
        }
    }
    Some(entries)
}

pub(crate) fn owns(file: &File) -> bool {
    parse(file).is_some()
}

#[derive(PartialEq, Eq)]
struct Version(identity::Identity, i64);

fn version(file: &File) -> Option<Version> {
    Some(Version(
        identity::identify(file)?,
        identity::change_time(file)?,
    ))
}

// Never follow a reparse point or replace unrelated data that happens to
// share the filename. A missing file may be created without clobbering.
fn load(path: &Path) -> Option<(Entries, Option<Version>)> {
    let file = match identity::open(path, FILE_READ_DATA, FILE_SHARE_READ | FILE_SHARE_DELETE) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some((Entries::new(), None)),
        Err(_) => return None,
    };
    let id = version(&file)?;
    if !crate::profile_cleanup::plain_stream(&file, false) {
        return None;
    }
    Some((parse(&file)?, Some(id)))
}

pub(super) struct Cache {
    file: PathBuf,
    entries: Entries,
    pending: HashMap<Key, Option<Entry>>,
    checked: Option<Instant>,
}

impl Cache {
    pub(super) fn new(storage: &Path) -> Self {
        Self {
            file: storage.join(FILE_NAME),
            entries: Entries::new(),
            pending: HashMap::new(),
            checked: None,
        }
    }

    pub(super) fn get(&mut self, path: &Path, stamp: u64) -> Option<(u64, u64)> {
        let id = key(path);
        // A burst of requests only reads the snapshot once. A later visit
        // observes changes committed in another FileSkiff process.
        let entry = if let Some(change) = self.pending.get(&id) {
            (*change)?
        } else {
            if self
                .checked
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
            {
                self.checked = Some(Instant::now());
                self.entries = load(&self.file).map(|v| v.0).unwrap_or_default();
            }
            *self.entries.get(&id)?
        };
        (entry.stamp == stamp && entry.current(now())).then_some((entry.bytes, entry.at))
    }

    pub(super) fn put(&mut self, path: &Path, stamp: u64, bytes: u64, at: u64) {
        let entry = Entry { stamp, bytes, at };
        if entry.current(now()) {
            self.queue(key(path), Some(entry));
        }
    }

    pub(super) fn invalidate(&mut self, path: &Path) {
        self.queue(key(path), None);
    }

    fn queue(&mut self, key: Key, value: Option<Entry>) {
        self.pending.insert(key, value);
        if self.pending.len() >= LIMIT {
            self.flush();
        }
    }

    pub(super) fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        // Contention, unsupported filesystems and corrupt cache files must
        // not break browsing. Fall back to a fresh scan on the next request.
        if let Some(latest) = self.commit() {
            self.entries = latest;
            self.checked = Some(Instant::now());
        } else {
            self.checked = None;
        }
        self.pending.clear();
    }

    fn commit(&self) -> Option<Entries> {
        let _lock = WriteLock::acquire(&self.file).ok()?;
        let dir = self.file.parent()?;
        identity::canonical(dir)?;
        let (mut latest, original) = load(&self.file)?;
        let now = now();
        let old_len = latest.len();
        latest.retain(|_, v| v.current(now));
        let mut dirty = latest.len() != old_len;
        for (&k, &update) in &self.pending {
            match update {
                None => dirty |= latest.remove(&k).is_some(),
                Some(entry)
                    if entry.current(now)
                        && latest.get(&k).is_none_or(|before| before.at <= entry.at) =>
                {
                    dirty |= latest.insert(k, entry) != Some(entry);
                }
                _ => {}
            }
        }
        if !dirty {
            return Some(latest);
        }
        if latest.len() > LIMIT {
            let mut items: Vec<_> = latest.into_iter().collect();
            items.sort_unstable_by_key(|(id, v)| {
                std::cmp::Reverse((v.at, self.pending.contains_key(id)))
            });
            latest = items.into_iter().take(LIMIT).collect();
        }
        let mut tmp = tempfile::Builder::new()
            .prefix(".folder-sizes-")
            .tempfile_in(dir)
            .ok()?;
        tmp.write_all(&encode(&latest)).ok()?;
        if let Some(previous) = original {
            // Revalidate in-place edits as well as replacements made while
            // serializing the new snapshot. Other FileSkiff writers hold the
            // same mutex, but external tools are not bound by that protocol.
            let current = identity::open(
                &self.file,
                FILE_READ_DATA,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
            )
            .ok()?;
            if version(&current) != Some(previous) {
                return None;
            }
            drop(current);
            tmp.persist(&self.file).ok()?;
        } else {
            tmp.persist_noclobber(&self.file).ok()?;
        }
        Some(latest)
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = PathBuf::from(crate::clean_path(&dir.path().canonicalize().unwrap()))
            .join("QingyuExplorer");
        fs::create_dir_all(root.join("Rust")).unwrap();
        (dir, root.join("Rust"))
    }

    #[test]
    fn expiry_and_directory_stamp_are_required_even_for_empty_folders() {
        let (_dir, root) = setup();
        let mut cache = Cache::new(&root);
        let folder = root.join("empty-目录");
        let at = now();
        let sample = Entry {
            stamp: 27,
            bytes: 0,
            at,
        };
        assert!(sample.current(at + TTL - 1));
        assert!(!sample.current(at + TTL));
        assert!(!sample.current(at - 1));
        cache.put(&folder, 27, 0, at);
        assert_eq!(cache.get(&folder, 27), Some((0, at)));
        assert!(!root.join(FILE_NAME).exists());
        cache.flush();
        let saved = fs::read(root.join(FILE_NAME)).unwrap();
        assert!(!saved.windows(6).any(|w| w == b"empty-"));
        let mut reopened = Cache::new(&root);
        assert_eq!(reopened.get(&folder, 27), Some((0, at)));
        assert!(reopened.get(&folder, 28).is_none());
        reopened.invalidate(&folder);
        assert!(reopened.get(&folder, 27).is_none());
        reopened.flush();
        assert!(Cache::new(&root).get(&folder, 27).is_none());
    }

    #[test]
    fn writers_merge_changes_and_never_revive_older_results() {
        let (_dir, root) = setup();
        let a = root.join("alpha");
        let b = root.join("beta");
        let at = now();
        let mut one = Cache::new(&root);
        let mut two = Cache::new(&root);
        one.put(&a, 1, 42, at);
        two.put(&a, 1, 27, at - 5);
        two.put(&b, 2, 63, at);
        one.flush();
        two.flush();
        let mut reader = Cache::new(&root);
        assert_eq!(reader.get(&a, 1), Some((42, at)));
        assert_eq!(reader.get(&b, 2), Some((63, at)));
        one.invalidate(&a);
        one.flush();
        assert_eq!(one.get(&b, 2), Some((63, at)));
        assert!(Cache::new(&root).get(&a, 1).is_none());
    }

    #[test]
    fn unknown_and_damaged_files_are_left_in_place() {
        let (_dir, root) = setup();
        let dst = root.join(FILE_NAME);
        let mut damaged = encode(&Entries::new());
        *damaged.last_mut().unwrap() ^= 1;
        for data in [b"personal file".to_vec(), damaged, vec![0; MAX + 1]] {
            fs::write(&dst, &data).unwrap();
            let mut cache = Cache::new(&root);
            assert!(cache.get(&root, 9).is_none());
            cache.put(&root, 9, 30, now());
            cache.flush();
            assert_eq!(fs::read(&dst).unwrap(), data);
            assert!(!owns(&File::open(&dst).unwrap()));
        }
    }

    #[test]
    fn snapshot_stays_bounded_and_cleanup_only_removes_owned_files() {
        let (_dir, root) = setup();
        let scoped = root.join("Scopes").join("0123456789ABCDEF01234567");
        fs::create_dir_all(&scoped).unwrap();
        let last = root.join(FILE_NAME);
        let mut cache = Cache::new(&root);
        let at = now();
        for i in 0..LIMIT {
            cache.put(&root.join(format!("folder{i}")), 1, 8, at - 3);
        }
        cache.put(&root.join("newest"), 2, u64::MAX, at);
        cache.flush();
        assert_eq!(fs::metadata(&last).unwrap().len(), MAX as u64);
        assert_eq!(
            Cache::new(&root).get(&root.join("newest"), 2),
            Some((u64::MAX, at))
        );
        fs::write(scoped.join(FILE_NAME), b"private notes").unwrap();
        let plan = crate::profile_cleanup::inspect_at(root.parent().unwrap()).unwrap();
        assert_eq!(plan.view()["cacheBytes"], MAX as u64);
        plan.apply(false, true, true).unwrap();
        assert!(last.exists());
        plan.apply(true, false, false).unwrap();
        assert!(!last.exists());
        assert_eq!(fs::read(scoped.join(FILE_NAME)).unwrap(), b"private notes");
    }
}
