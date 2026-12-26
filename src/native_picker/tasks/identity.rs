//! A queued operation must still refer to the objects the user chose.
//! Keep metadata only. No open handles, directory walks or content reads
//! while the task waits for a different operation to finish.
use crate::{files::identity as file_id, i18n::t};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};

pub(super) struct Snapshot {
    paths: std::sync::Arc<[String]>,
    sources: Vec<Stamp>,
    destination: (PathBuf, Stamp),
}

struct Stamp {
    id: Option<file_id::Identity>,
    created: u64,
    kind: u32,
    content: Option<FileStamp>,
    // A destination junction can be retargeted without changing its own name.
    resolved: Option<(PathBuf, Option<file_id::Identity>)>,
}

struct FileStamp {
    bytes: u64,
    written: u64,
    changed: Option<i64>,
}

fn mismatch(path: &Path) -> String {
    format!(
        "{}  {}",
        t(
            "项目或所在目录已变化，已停止操作。",
            "The item or its folder changed. No action taken."
        ),
        path.display()
    )
}

fn same_if_known<T: PartialEq>(expected: &Option<T>, actual: &Option<T>) -> bool {
    expected.is_none() || expected == actual
}

impl Stamp {
    fn read(path: &Path, destination: bool) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err(mismatch(path));
        }
        let handle = file_id::open(
            path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok();
        // Share-locked and some remote objects expose attributes but no
        // reliable ID. Never downgrade a previously observed ID on verify.
        let meta = match &handle {
            Some(h) => h.metadata(),
            None => fs::symlink_metadata(path),
        }
        .map_err(|_| mismatch(path))?;
        let kind =
            meta.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT);
        let folder = kind & FILE_ATTRIBUTE_DIRECTORY != 0;
        if destination && !folder {
            return Err(mismatch(path));
        }
        let resolved = if destination && kind & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            let target = fs::canonicalize(path).map_err(|_| mismatch(path))?;
            let id = file_id::inspect(&target);
            Some((target, id))
        } else {
            None
        };
        // Directory size and timestamps change legitimately as earlier
        // queue entries add/remove children. Only ordinary files bind bytes.
        let content = (kind == 0).then(|| FileStamp {
            bytes: meta.len(),
            written: meta.last_write_time(),
            changed: handle.as_ref().and_then(file_id::change_time),
        });
        Ok(Self {
            id: handle.as_ref().and_then(file_id::identify),
            created: meta.creation_time(),
            kind,
            content,
            resolved,
        })
    }
    fn verify(&self, path: &Path, destination: bool) -> Result<(), String> {
        let live = Self::read(path, destination)?;
        if self.kind != live.kind
            || self.created != live.created
            || !same_if_known(&self.id, &live.id)
            || self.resolved != live.resolved
        {
            return Err(mismatch(path));
        }
        match (&self.content, &live.content) {
            (None, None) => Ok(()),
            (Some(a), Some(b))
                if a.bytes == b.bytes
                    && a.written == b.written
                    && same_if_known(&a.changed, &b.changed) =>
            {
                Ok(())
            }
            _ => Err(mismatch(path)),
        }
    }
}

impl Snapshot {
    pub(super) fn capture(
        paths: std::sync::Arc<[String]>,
        destination: &str,
        stop: impl Fn() -> bool,
    ) -> Result<Self, String> {
        if stop() {
            return Err(t("已取消", "Cancelled").into());
        }
        let dir = PathBuf::from(destination);
        let dest = Stamp::read(&dir, true)?;
        let mut sources = Vec::with_capacity(paths.len());
        for source in paths.iter() {
            if stop() {
                return Err(t("已取消", "Cancelled").into());
            }
            sources.push(Stamp::read(Path::new(source), false)?);
        }
        Ok(Self {
            paths,
            sources,
            destination: (dir, dest),
        })
    }
    pub(super) fn verify(&self, stop: impl Fn() -> bool) -> Result<(), String> {
        for (path, source) in self.paths.iter().zip(&self.sources) {
            if stop() {
                return Err(t("已取消", "Cancelled").into());
            }
            source.verify(Path::new(path), false)?;
        }
        if stop() {
            return Err(t("已取消", "Cancelled").into());
        }
        self.destination.1.verify(&self.destination.0, true)
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, Snapshot, fs};
    fn capture(source: &Path, dest: &Path) -> Snapshot {
        Snapshot::capture(
            vec![source.to_str().unwrap().to_owned()].into(),
            dest.to_str().unwrap(),
            || false,
        )
        .unwrap()
    }

    #[test]
    fn queued_source_replacement_or_edit_invalidates_the_request() {
        let sandbox = tempfile::tempdir().unwrap();
        let dest = sandbox.path().join("out");
        fs::create_dir(&dest).unwrap();
        let input = sandbox.path().join("样本.bin");
        fs::write(&input, b"old").unwrap();
        let snapshot = capture(&input, &dest);
        snapshot.verify(|| false).unwrap();
        fs::rename(&input, sandbox.path().join("previous")).unwrap();
        fs::write(&input, b"new").unwrap();
        assert!(snapshot.verify(|| false).is_err());
        let edited = capture(&input, &dest);
        fs::write(&input, b"longer").unwrap();
        assert!(edited.verify(|| false).is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn changing_children_is_allowed_but_swapping_either_directory_is_not() {
        let sandbox = tempfile::tempdir().unwrap();
        let src = sandbox.path().join("folder");
        let dst = sandbox.path().join("out");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let snapshot = capture(&src, &dst);
        fs::write(src.join("new"), b"child").unwrap();
        fs::write(dst.join("previous-output"), b"output").unwrap();
        snapshot.verify(|| false).unwrap();
        fs::rename(&dst, sandbox.path().join("old-dest")).unwrap();
        fs::create_dir(&dst).unwrap();
        assert!(snapshot.verify(|| false).is_err());
        let snapshot = capture(&src, &dst);
        fs::rename(&src, sandbox.path().join("old-source")).unwrap();
        fs::create_dir(&src).unwrap();
        assert!(snapshot.verify(|| false).is_err());
    }
}
