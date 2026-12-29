//! Session-only undo for one committed batch. No open handles are retained.
//! Names are relative to interned directories so a deep path is stored once.
use super::*;
use crate::files::identity as verified;
use std::collections::HashMap;

struct Folder {
    path: PathBuf,
    identity: verified::Identity,
}

struct Item {
    parent: usize,
    before: Box<str>,
    after: Box<str>,
    identity: verified::Identity,
}

pub(crate) struct Receipt {
    folders: Vec<Folder>,
    items: Vec<Item>,
    storage_bytes: usize,
}

impl Receipt {
    // All changed files and parent directories have already been locked.
    // If even one cannot be proved stable, keep the original rename feature
    // but never register a partially reversible batch.
    pub(super) fn capture(
        changes: &[Change<'_>],
        guards: &BTreeMap<PathKey, File>,
    ) -> Option<Self> {
        let mut folders = Vec::with_capacity(guards.len());
        let mut lookup = HashMap::with_capacity(guards.len());
        let mut items = Vec::with_capacity(changes.len());
        for c in changes {
            let dir = c.source.path.parent()?;
            let parent = match lookup.get(dir) {
                Some(&slot) => slot,
                None => {
                    let handle = guards.get(&PathKey::of(dir))?;
                    if !verified::local(Path::new(&crate::clean_path(dir))) {
                        return None;
                    }
                    let identity = verified::stable(handle)?;
                    let slot = folders.len();
                    folders.push(Folder {
                        path: dir.to_owned(),
                        identity,
                    });
                    lookup.insert(dir, slot);
                    slot
                }
            };
            let identity = verified::identify(&c.file)?;
            if identity.volume != folders[parent].identity.volume
                || !exact_name(&c.file, &c.source.path)
            {
                return None;
            }
            items.push(Item {
                parent,
                before: c.source.path.file_name()?.to_str()?.into(),
                after: c.destination.file_name()?.to_str()?.into(),
                identity,
            });
        }
        let storage_bytes = items.capacity() * std::mem::size_of::<Item>()
            + folders.capacity() * std::mem::size_of::<Folder>()
            + folders.iter().map(|f| f.path.capacity()).sum::<usize>()
            + items
                .iter()
                .map(|i| i.before.len() + i.after.len())
                .sum::<usize>();
        Some(Self {
            folders,
            items,
            storage_bytes,
        })
    }

    pub(crate) fn storage_bytes(&self) -> usize {
        self.storage_bytes
    }

    // Called before the first move, with all replay handles still held.
    pub(super) fn verify(&self, observed: Option<&Self>, redo: bool) -> Result<(), String> {
        let stale = || {
            t(
                "文件或所在目录已变化，未执行整批改名。",
                "An item or its folder changed. No names were changed.",
            )
            .to_owned()
        };
        let observed = observed.ok_or_else(stale)?;
        if self.items.len() != observed.items.len() {
            return Err(stale());
        }
        for (expected, actual) in self.items.iter().zip(&observed.items) {
            let original = &self.folders[expected.parent];
            let now = &observed.folders[actual.parent];
            let (from, to) = expected.names(redo);
            if original.identity != now.identity
                || original.path != now.path
                || expected.identity != actual.identity
                || actual.before.as_ref() != from
                || actual.after.as_ref() != to
            {
                return Err(format!("{} · {from}", stale()));
            }
        }
        Ok(())
    }

    pub(crate) fn replay(&self, redo: bool) -> Result<Vec<(String, String)>, String> {
        let _running = lock_batch()?;
        let mut paths = Vec::with_capacity(self.items.len());
        let mut overrides = BTreeMap::new();
        for (idx, item) in self.items.iter().enumerate() {
            let (source, target) = item.names(redo);
            paths.push(crate::clean_path(
                &self.folders[item.parent].path.join(source),
            ));
            overrides.insert(idx, target.to_owned());
        }
        // Reuse ordinary batch conflict and path checks, including cycles.
        // Never rebuild names by applying a reverse text substitution.
        let request = Request {
            paths,
            rules: Rules::default(),
            overrides,
            token: None,
        };
        let plan = plan(&request);
        if let Some((row, reason)) = plan
            .rows
            .iter()
            .find_map(|row| row.error.as_ref().map(|why| (row, why)))
        {
            return Err(format!(
                "{} · {} → {} · {reason}",
                t("未执行整批改名", "Batch rename stopped"),
                row.old_name,
                row.new_name
            ));
        }
        if !plan.ready() || plan.rows.iter().any(|row| !row.changed) {
            return Err(t(
                "操作记录已变化，请刷新后重试。",
                "History changed. Refresh and try again.",
            )
            .into());
        }
        let (out, _) = commit(&plan, Some((self, redo)))?;
        if out["applied"] != true {
            return Err(failure_message(&out));
        }
        let destinations = crate::strings(&out, "paths")?;
        Ok(request.paths.into_iter().zip(destinations).collect())
    }
}

impl Item {
    fn names(&self, redo: bool) -> (&str, &str) {
        if redo {
            (&self.before, &self.after)
        } else {
            (&self.after, &self.before)
        }
    }
}

// A case-insensitive open can otherwise match a name edited by someone else
// (including an 8.3 alias). Check the actual spelling on the locked handle.
fn exact_name(file: &File, path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let handle = file.as_raw_handle();
    let mut buf = [0u16; 512];
    let n = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, 0) }
        as usize;
    if n == 0 {
        return false;
    }
    if n < buf.len() {
        return path.as_os_str().encode_wide().eq(buf[..n].iter().copied());
    }
    if n > 32768 {
        return false;
    }
    let mut full = vec![0u16; n + 1];
    let n = unsafe { GetFinalPathNameByHandleW(handle, full.as_mut_ptr(), full.len() as u32, 0) }
        as usize;
    n > 0 && n < full.len() && path.as_os_str().encode_wide().eq(full[..n].iter().copied())
}
