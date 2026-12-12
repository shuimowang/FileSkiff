//! Apply one approved row. Names come exclusively from the comparison, never
//! from the UI. Keep both paths pinned until the final no-replace rename.
use super::*;
use crate::files::{
    child_path,
    copying::{self, copy_error},
    dissolve, move_handle_no_replace,
};
use std::{
    fs::{self, File},
    io,
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    ptr,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{GENERIC_READ, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING},
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_READONLY, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

type Created = HashMap<String, identity::Identity>;
type Output = (PathBuf, Option<PathBuf>);

fn checked_relative(path: &Path) -> Result<(), String> {
    // Check the original spelling as well as the components: Path::components
    // alone normalizes embedded dots and repeated separators.
    for name in path.to_str().ok_or_else(invalid)?.split(['/', '\\']) {
        child_path(Path::new(""), name)?;
    }
    Ok(())
}

// Create a single, validated component relative to the already pinned parent.
// FILE_CREATE rejects *all* existing objects and gives us the new directory
// handle in the same operation, with no create-then-reopen race.
fn create_directory(parent: &File, leaf: &str) -> Result<File, String> {
    child_path(Path::new(""), leaf)?;
    let mut name: Vec<u16> = leaf.encode_utf16().collect();
    let length = (name.len() * 2) as u16; // child_path limits names to 255 units
    let text = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attr = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &text,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut io_status = IO_STATUS_BLOCK::default();
    let mut handle = ptr::null_mut();
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attr,
            &mut io_status,
            ptr::null(),
            0,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(copy_error(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        )));
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

struct Parent {
    path: PathBuf,
    handles: Vec<File>,
    id: identity::Identity,
}

fn directory_id(file: &File) -> Result<identity::Identity, String> {
    let meta = file.metadata().map_err(copy_error)?;
    if !meta.is_dir() || meta.file_attributes() & scan::UNSAFE != 0 {
        return Err(scan::blocked());
    }
    identity::identify(file).ok_or_else(scan::blocked)
}

impl Parent {
    fn pin(
        tree: &Tree,
        relative: &Path,
        mut create: Option<&mut Created>,
        progress: &Progress,
    ) -> Result<Self, String> {
        let handles = scan::pin(tree, progress)?;
        let mut guard = Self {
            path: tree.root.clone(),
            handles,
            id: tree.id,
        };
        let mut dir = PathBuf::new();
        for component in relative.parent().ok_or_else(invalid)?.iter() {
            progress.check()?;
            let name = component.to_str().ok_or_else(invalid)?;
            dir.push(name);
            let key = path_key(&dir);
            let path = child_path(&guard.path, name)?;
            let expected = tree
                .dirs
                .get(&key)
                .or_else(|| create.as_ref()?.get(&key))
                .copied();
            let file = if expected.is_some() {
                scan::open(&path, FILE_LIST_DIRECTORY | FILE_TRAVERSE, FILE_SHARE_READ)
                    .map_err(copy_error)?
            } else if create.is_some() {
                create_directory(guard.handle()?, name)?
            } else {
                return Err(stale());
            };
            let id = directory_id(&file)?;
            if id.volume != tree.id.volume || expected.is_some_and(|known| known != id) {
                return Err(stale());
            }
            if expected.is_none() {
                create.as_deref_mut().ok_or_else(stale)?.insert(key, id);
            }
            guard.path = path;
            guard.id = id;
            guard.handles.push(file);
        }
        guard.check()?;
        Ok(guard)
    }

    fn handle(&self) -> Result<&File, String> {
        self.handles.last().ok_or_else(stale)
    }

    // FileRenameInfo opens the immediate destination directory for FILE_ADD_FILE.
    // Keep the strict guard until our staged file is already inside. Acquire
    // and check the replacement guard *before* dropping the first one: there
    // is never a delete-sharing gap and every ancestor remains read-shared only.
    fn allow_rename(&mut self) -> Result<(), String> {
        let replacement = scan::open(
            &self.path,
            FILE_LIST_DIRECTORY | FILE_TRAVERSE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )
        .map_err(copy_error)?;
        if directory_id(&replacement)? != self.id {
            return Err(stale());
        }
        *self.handles.last_mut().ok_or_else(stale)? = replacement;
        self.check()
    }

    fn check(&self) -> Result<(), String> {
        if directory_id(self.handle()?)? != self.id
            || identity::inspect(&self.path) != Some(self.id)
            || identity::canonical(&self.path).as_deref() != Some(&self.path)
        {
            return Err(stale());
        }
        Ok(())
    }
}

fn verify(path: &Path, file: &File, item: &Item) -> Result<(), String> {
    let meta = file.metadata().map_err(copy_error)?;
    if identity::identify(file) != Some(item.id)
        || meta.is_dir() != item.directory
        || meta.file_attributes() & scan::UNSAFE != 0
        || identity::canonical(path).as_deref() != Some(path)
    {
        return Err(stale());
    }
    if item.directory {
        if !crate::profile_cleanup::plain_stream(file, true)
            || fs::read_dir(path).map_err(copy_error)?.next().is_some()
        {
            return Err(scan::blocked());
        }
    } else if !copying::regular(meta.file_attributes())
        || meta.len() != item.size
        || meta.last_write_time() != item.modified
        || identity::change_time(file) != Some(item.change)
    {
        return Err(stale());
    }
    Ok(())
}

fn numbered(
    dir: &Path,
    relative: &Path,
    reserved: &HashSet<String>,
    progress: &Progress,
    mut publish: impl FnMut(&Path) -> io::Result<()>,
) -> Result<PathBuf, String> {
    let leaf = relative.file_name().ok_or_else(invalid)?;
    for n in 2..=100_000 {
        progress.check()?;
        let name = dissolve::numbered_name(leaf, false, n);
        if reserved.contains(&path_key(&relative.with_file_name(&name))) {
            continue;
        }
        let target = child_path(dir, name.to_str().ok_or_else(invalid)?)?;
        match publish(&target) {
            Ok(()) => return Ok(target),
            Err(e) if dissolve::is_collision(&e, dir, &name) => continue,
            Err(e) => return Err(copy_error(e)),
        }
    }
    Err(t(
        "无法分配可用的同名编号。",
        "Could not find an unused number for the duplicate name.",
    )
    .into())
}

fn rename(file: &File, path: &Path) -> io::Result<()> {
    move_handle_no_replace(file, &copying::extended(path))
}

// Once the old file is parked, even cancellation must go through rollback.
// If someone claimed the vacated name, keep both objects and report the old path.
fn finish_update(
    old: &File,
    target: PathBuf,
    saved: PathBuf,
    publish: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Output, String> {
    match publish(&target) {
        Ok(()) => Ok((target, Some(saved))),
        Err(reason) => {
            if rename(old, &target).is_err() {
                let path = saved.display();
                let notice = crate::i18n::fmt!("无法恢复原文件。旧版本保留在 {path}。",
                    "Could not restore the original file. The previous version is saved at {path}."; path);
                return Err(format!("{notice} {reason}"));
            }
            Err(reason)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_one(
    from: &Tree,
    to: &Tree,
    src: &Item,
    dest: Option<&Item>,
    policy: Policy,
    created: &mut Created,
    reserved: &HashSet<String>,
    progress: &Progress,
) -> Result<Output, String> {
    progress.check()?;
    if from.id == to.id
        || src.id.volume != from.id.volume
        || dest.is_some_and(|other| {
            policy == Policy::New
                || other.relative != src.relative
                || other.directory
                || src.directory
                || other.id == src.id
                || other.id.volume != to.id.volume
        })
    {
        return Err(invalid());
    }
    let rel = &src.relative;
    checked_relative(rel)?;
    let leaf = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid)?;
    let origin = Parent::pin(from, rel, None, progress)?;
    let input = child_path(&origin.path, leaf)?;
    let access = if src.directory {
        FILE_LIST_DIRECTORY | FILE_TRAVERSE
    } else {
        GENERIC_READ
    };
    let source = scan::open(&input, access, FILE_SHARE_READ).map_err(copy_error)?;
    verify(&input, &source, src)?;

    // No new parent may be introduced when updating a previously seen file.
    let mut folder = Parent::pin(to, rel, dest.is_none().then_some(&mut *created), progress)?;
    let target = child_path(&folder.path, leaf)?;
    // Fail before copying a large file if a previously empty slot is
    // already occupied. The final rename still refuses all collisions.
    if dest.is_none() {
        match fs::symlink_metadata(&target) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(copy_error(e)),
            Ok(_) => return Err(stale()),
        }
    }
    if src.directory {
        verify(&input, &source, src)?;
        progress.check()?;
        let dir = create_directory(folder.handle()?, leaf)?;
        let id = directory_id(&dir)?;
        if id.volume != to.id.volume || identity::inspect(&target) != Some(id) {
            return Err(stale());
        }
        created.insert(path_key(rel), id);
        return Ok((target, None));
    }
    let old = if let Some(other) = dest {
        let access = GENERIC_READ | if policy == Policy::Update { DELETE } else { 0 };
        let file = scan::open(&target, access, FILE_SHARE_READ).map_err(copy_error)?;
        verify(&target, &file, other)?;
        if policy == Policy::Update
            && file.metadata().map_err(copy_error)?.file_attributes() & FILE_ATTRIBUTE_READONLY != 0
        {
            return Err(scan::blocked());
        }
        Some((file, other))
    } else {
        None
    };
    progress.check()?;
    let mut stage = copying::stage_for_sync(&input, &source, &folder.path, &|bytes| {
        if bytes > 0 {
            progress.bytes(bytes);
        }
        progress.cancelled()
    })?;
    origin.check()?;
    verify(&input, &source, src)?;
    folder.allow_rename()?;
    progress.check()?;
    let Some((old, other)) = old else {
        stage.publish(&target).map_err(copy_error)?;
        return Ok((target, None));
    };
    verify(&target, &old, other)?;
    if policy == Policy::KeepBoth {
        let output = numbered(&folder.path, rel, reserved, progress, |path| {
            stage.publish(path)
        })?;
        return Ok((output, None));
    }
    let saved = numbered(&folder.path, rel, reserved, progress, |path| {
        rename(&old, path)
    })?;
    finish_update(&old, target, saved, |path| {
        progress.check()?;
        stage.publish(path).map_err(copy_error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("source");
        let b = temp.path().join("target");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        (temp, a, b)
    }

    fn snapshot(a: &Path, b: &Path) -> Snapshot {
        scan::scan(a, b, true, true, true, &Progress::new()).unwrap()
    }

    fn apply_row(
        data: &Snapshot,
        path: &str,
        policy: Policy,
        created: &mut Created,
        reserved: &HashSet<String>,
    ) -> Result<Output, String> {
        let row = data
            .rows
            .iter()
            .find(|r| r.relative == Path::new(path))
            .unwrap();
        copy_one(
            &data.left,
            &data.right,
            row.left.as_ref().unwrap(),
            row.right.as_ref(),
            policy,
            created,
            reserved,
            &Progress::new(),
        )
    }

    #[test]
    fn missing_hierarchy_is_reused_but_not_adopted_after_replacement() {
        let (_temp, a, b) = sample();
        fs::create_dir_all(a.join("图文/版本二/空")).unwrap();
        for name in ["one", "two", "three"] {
            fs::write(a.join("图文/版本二").join(name), name).unwrap();
        }
        let data = snapshot(&a, &b);
        let mut created = Created::new();
        let mut run = |name: &str| {
            apply_row(
                &data,
                &format!("图文/版本二/{name}"),
                Policy::New,
                &mut created,
                &HashSet::new(),
            )
        };
        for name in ["one", "two", "空"] {
            let (path, old) = run(name).unwrap();
            assert!(old.is_none());
            if name == "空" {
                assert!(path.is_dir());
            } else {
                assert_eq!(fs::read(path).unwrap(), name.as_bytes());
            }
        }
        let sub = b.join("图文/版本二");
        fs::rename(&sub, b.join("original")).unwrap();
        fs::create_dir(&sub).unwrap();
        assert!(run("three").is_err());
        assert_eq!(fs::read_dir(sub).unwrap().count(), 0);
    }

    #[test]
    fn both_policies_preserve_reserved_names_data_and_streams() {
        for policy in [Policy::KeepBoth, Policy::Update] {
            let (_temp, a, b) = sample();
            let source = a.join("数据.txt");
            let old = b.join("数据.txt");
            let extra = |path: &Path| format!("{}:extra", path.display());
            fs::write(&source, "newer").unwrap();
            fs::write(extra(&source), "new-stream").unwrap();
            fs::write(&old, "old").unwrap();
            fs::write(extra(&old), "old-stream").unwrap();
            let original_id = identity::inspect(&old).unwrap();
            fs::write(b.join("数据 (2).txt"), "keep").unwrap();
            let reserved = HashSet::from(["数据 (3).txt".to_owned()]);
            let data = snapshot(&a, &b);
            let run = |p| apply_row(&data, "数据.txt", p, &mut Created::new(), &reserved);
            assert!(run(Policy::New).is_err());
            let (out, saved) = run(policy).unwrap();
            let num = b.join("数据 (4).txt");
            if policy == Policy::KeepBoth {
                assert_eq!(out, num);
                assert!(saved.is_none());
            } else {
                assert_eq!(out, old);
                assert_eq!(saved.as_ref(), Some(&num));
            }
            let kept = saved.unwrap_or(old);
            assert!(identity::inspect(&kept) == Some(original_id));
            assert_eq!(fs::read(&out).unwrap(), b"newer");
            assert_eq!(fs::read(extra(&out)).unwrap(), b"new-stream");
            assert_eq!(fs::read(&kept).unwrap(), b"old");
            assert_eq!(fs::read(extra(&kept)).unwrap(), b"old-stream");
            assert_eq!(fs::read(b.join("数据 (2).txt")).unwrap(), b"keep");
            assert!(!b.join("数据 (3).txt").exists());
            assert_eq!(fs::read_dir(&b).unwrap().count(), 3);
        }
    }

    #[test]
    fn stale_snapshots_refuse_replacements_links_and_late_conflicts() {
        let (_temp, a, b) = sample();
        for name in ["replace", "busy", "missing", "linked", "changed"] {
            fs::write(a.join(name), b"incoming").unwrap();
        }
        for name in ["replace", "busy", "changed"] {
            fs::write(b.join(name), b"old").unwrap();
        }
        fs::create_dir(a.join("was-empty")).unwrap();
        fs::create_dir_all(a.join("new-dir")).unwrap();
        fs::write(a.join("new-dir/file"), b"example").unwrap();
        let data = snapshot(&a, &b);
        fs::rename(b.join("replace"), b.join("prior")).unwrap();
        fs::write(b.join("replace"), b"new").unwrap();
        let _writer = File::options().write(true).open(b.join("busy")).unwrap();
        fs::write(b.join("missing"), b"surprise").unwrap();
        fs::hard_link(a.join("linked"), a.join("alias")).unwrap();
        fs::write(a.join("changed"), b"edited").unwrap();
        fs::write(a.join("was-empty/file"), b"example").unwrap();
        fs::create_dir(b.join("new-dir")).unwrap();
        for name in [
            "replace",
            "busy",
            "missing",
            "linked",
            "changed",
            "was-empty",
            "new-dir/file",
        ] {
            assert!(
                apply_row(
                    &data,
                    name,
                    Policy::Update,
                    &mut Created::new(),
                    &HashSet::new()
                )
                .is_err(),
                "{name}"
            );
        }
        assert_eq!(fs::read(b.join("replace")).unwrap(), b"new");
        assert_eq!(fs::read(b.join("missing")).unwrap(), b"surprise");
        assert_eq!(fs::read(b.join("changed")).unwrap(), b"old");
        assert!(!b.join("linked").exists());
        assert!(!b.join("was-empty").exists());
        assert!(!b.join("new-dir/file").exists());
        assert_eq!(fs::read_dir(&b).unwrap().count(), 6);
    }

    #[test]
    fn cancellation_restores_an_original_without_overwriting_a_late_arrival() {
        let (_temp, _a, b) = sample();
        let target = b.join("file");
        let saved = b.join("file (2)");
        fs::write(&target, b"old").unwrap();
        let file = scan::open(&target, GENERIC_READ | DELETE, FILE_SHARE_READ).unwrap();
        let job = Progress::new();
        rename(&file, &saved).unwrap();
        job.cancel();
        assert!(finish_update(&file, target.clone(), saved.clone(), |_| job.check()).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(!saved.exists());
        rename(&file, &saved).unwrap();
        let message = finish_update(&file, target.clone(), saved.clone(), |p| {
            fs::write(p, b"surprise").unwrap();
            job.check()
        })
        .unwrap_err();
        assert!(message.contains(saved.to_str().unwrap()));
        assert_eq!(fs::read(&target).unwrap(), b"surprise");
        assert_eq!(fs::read(&saved).unwrap(), b"old");
    }

    #[test]
    fn relative_names_cannot_escape_or_name_streams() {
        for name in [
            "",
            ".",
            "..",
            r".\file",
            r"a\..\b",
            "a:b",
            "a.",
            "aux.doc",
            r"C:\x",
            r"\\server\share",
        ] {
            assert!(checked_relative(Path::new(name)).is_err(), "{name}");
        }
    }
}
