//! Replace only the running portable executable. Windows keeps the old image
//! mapped until exit, so the next launch removes its verified predecessor.
use crate::{files::move_handle_no_replace, i18n::t};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, GetFileInformationByHandle,
        SetFileInformationByHandle,
    },
};

pub(super) struct Target {
    path: PathBuf,
    original: String,
}

fn invalid() -> io::Error {
    io::Error::other(t(
        "程序文件已变更或当前路径不支持原位更新。",
        "The application was replaced or this path does not support in-place updates.",
    ))
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn identity(file: &File) -> io::Result<String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle(file), &mut info) }?;
    let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if id == 0
        || info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).0 != 0
    {
        return Err(invalid());
    }
    Ok(format!("{:08x}-{id:016x}", info.dwVolumeSerialNumber))
}

fn open_image(path: &Path, edit: bool) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | if edit { DELETE.0 } else { 0 })
        .share_mode(if edit {
            FILE_SHARE_READ.0
        } else {
            (FILE_SHARE_READ | FILE_SHARE_DELETE).0
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

// Pin each directory used for the swap, refusing links and directory junctions.
fn directory(path: &Path, remove: bool) -> io::Result<File> {
    let dir = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | if remove { DELETE.0 } else { 0 })
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(invalid());
    }
    Ok(dir)
}

fn remove_by_handle(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            handle(file),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(io::Error::from)
}

impl Target {
    pub fn current() -> Result<Self, String> {
        let path = std::env::current_exe().map_err(|e| e.to_string())?;
        let target = Self::capture(path).map_err(|e| e.to_string())?;
        // Cleanup is best effort: a second instance may still be using the old image.
        let _ = target.cleanup();
        Ok(target)
    }

    fn capture(path: PathBuf) -> io::Result<Self> {
        let original = identity(&open_image(&path, false)?)?;
        Ok(Self { path, original })
    }

    pub fn directory(&self) -> &Path {
        self.path.parent().expect("absolute executable path")
    }

    fn pending(&self) -> PathBuf {
        self.path.with_added_extension("fileskiff-update")
    }

    pub fn stage(&self) -> Result<NamedTempFile, String> {
        tempfile::Builder::new()
            .prefix(".fileskiff-")
            .suffix(".tmp")
            .make_in(self.directory(), |path| {
                OpenOptions::new()
                    .create_new(true)
                    .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0)
                    .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                    .open(path)
            })
            .map_err(|e| {
                crate::i18n::fmt!(
                    "无法在程序目录中下载更新：{e}",
                    "Cannot stage the update in the application folder: {e}"; e
                )
            })
    }

    pub fn commit(&self, mut staged: NamedTempFile) -> Result<(), String> {
        let result = self.replace(&mut staged);
        result.map_err(|e| {
            crate::i18n::fmt!(
                "无法替换程序文件：{e}",
                "Could not replace the executable: {e}"; e
            )
        })
    }

    fn replace(&self, staged: &mut NamedTempFile) -> io::Result<()> {
        if staged.path().parent() != Some(self.directory()) {
            return Err(invalid());
        }
        let _parent = directory(self.directory(), false)?;
        // Holding DELETE access without sharing it serializes all updaters of
        // this image. Check the ID *after* acquiring that handle.
        let old = open_image(&self.path, true)?;
        if identity(&old)? != self.original {
            return Err(invalid());
        }
        let new_id = identity(staged.as_file())?;
        let pending = self.pending();
        fs::create_dir(&pending)?;
        let guard = directory(&pending, true)?;
        let retired = pending.join(format!("{}-to-{new_id}.exe", self.original));
        if let Err(error) = move_handle_no_replace(&old, &retired) {
            let _ = remove_by_handle(&guard);
            return Err(error);
        }
        if let Err(error) = move_handle_no_replace(staged.as_file(), &self.path) {
            // Never overwrite an unrelated file created in the intervening gap.
            if move_handle_no_replace(&old, &self.path).is_err() {
                let path = retired.display();
                return Err(io::Error::other(crate::i18n::fmt!(
                    "已保留原程序，请从此处恢复：{path}",
                    "The original application is preserved for recovery at {path}"; path
                )));
            }
            let _ = remove_by_handle(&guard);
            return Err(error);
        }
        staged.disable_cleanup(true);
        Ok(())
    }

    fn cleanup(&self) -> io::Result<()> {
        let pending = self.pending();
        let guard = directory(&pending, true)?;
        let _parent = directory(self.directory(), false)?;
        let current = open_image(&self.path, false)?;
        if identity(&current)? != self.original {
            return Err(invalid());
        }
        let mut entries = fs::read_dir(&pending)?;
        let Some(entry) = entries.next() else {
            return Ok(());
        };
        if entries.next().is_some() {
            return Ok(());
        }
        let entry = entry?;
        drop(entries);
        let old = open_image(&entry.path(), true)?;
        let old_id = identity(&old)?;
        // The filename is a receipt binding both actual file IDs. Never walk
        // a tree or remove unexpected contents on a name match alone.
        let receipt = format!("{old_id}-to-{}.exe", self.original);
        if old_id == self.original || entry.file_name() != std::ffi::OsStr::new(&receipt) {
            return Err(invalid());
        }
        remove_by_handle(&old)?;
        drop(old);
        remove_by_handle(&guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture() -> (tempfile::TempDir, Target) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("示例 FileSkiff.exe");
        fs::write(&exe, b"original").unwrap();
        (dir, Target::capture(exe).unwrap())
    }

    fn stage(target: &Target) -> NamedTempFile {
        let mut file = target.stage().unwrap();
        file.write_all(b"replacement").unwrap();
        file
    }

    #[test]
    fn install_preserves_foreign_files_and_cleans_only_matching_receipt() {
        let (_dir, target) = fixture();
        target.commit(stage(&target)).unwrap();
        assert_eq!(fs::read(&target.path).unwrap(), b"replacement");
        assert!(target.commit(stage(&target)).is_err());
        let next = Target::capture(target.path.clone()).unwrap();
        let foreign = target.pending().join("other.txt");
        fs::write(&foreign, b"keep me").unwrap();
        next.cleanup().unwrap();
        assert_eq!(fs::read(&foreign).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(next.pending()).unwrap().count(), 2);
        fs::remove_file(foreign).unwrap();
        next.cleanup().unwrap();
        assert!(!next.pending().exists());
    }

    #[test]
    fn install_rejects_changed_image_or_hard_link() {
        let (dir, target) = fixture();
        let moved = dir.path().join("other.exe");
        fs::hard_link(&target.path, &moved).unwrap();
        assert!(target.commit(stage(&target)).is_err());
        fs::remove_file(&target.path).unwrap();
        fs::write(&target.path, b"foreign").unwrap();
        assert!(target.commit(stage(&target)).is_err());
        assert_eq!(fs::read(&target.path).unwrap(), b"foreign");
        assert_eq!(fs::read(moved).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn install_rolls_back_if_new_file_cannot_be_renamed() {
        let (_dir, target) = fixture();
        // A normal tempfile handle lacks DELETE access. The first move succeeds,
        // but the commit must roll back instead of leaving the EXE path empty.
        let file = NamedTempFile::new_in(target.directory()).unwrap();
        assert!(target.commit(file).is_err());
        assert_eq!(fs::read(&target.path).unwrap(), b"original");
        assert!(!target.pending().exists());
    }

    #[test]
    fn install_while_the_original_executable_is_running() {
        use std::process::{Command, Stdio};
        const CHILD: &str = "FILESKIFF_UPDATE_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            // Keep only the isolated copy mapped while the parent replaces it.
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("portable.exe");
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        let target = Target::capture(path.clone()).unwrap();
        let mut child = Command::new(&path)
            .arg("install_while_the_original_executable_is_running")
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let result = target.commit(stage(&target));
        let still_running = child.try_wait().unwrap().is_none();
        // wait drops the parent's pipe, allowing the child to exit.
        assert!(child.wait().unwrap().success());
        assert!(still_running);
        result.unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        Target::capture(path).unwrap().cleanup().unwrap();
        assert!(!target.pending().exists());
    }
}
