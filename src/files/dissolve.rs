use super::{ATTR_DIRECTORY, absolute, move_handle_no_replace, win32_io_error};
use crate::i18n::t;
use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, Prefix},
};
use windows::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_DIR_NOT_EMPTY, ERROR_FILE_EXISTS, HANDLE,
    },
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_TRAVERSE, FileDispositionInfo, SetFileInformationByHandle,
    },
};

const NAME_UNITS: usize = 255;
const SHARE_WITHOUT_DELETE: u32 = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DissolveOutcome {
    pub(crate) moved: usize,
    renamed: usize,
    pub(crate) source_removed: bool,
    pub(crate) error: Option<String>,
    #[serde(skip)]
    pub(crate) published: Vec<OsString>,
}

pub fn dissolve(path: &str) -> Result<DissolveOutcome, String> {
    let requested = absolute(path)?;
    let supported_prefix = matches!(
        requested.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)
                | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _))
    );
    if !supported_prefix
        || requested
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return Err(t("请选择普通文件夹。", "Select a regular folder.").into());
    }
    let leaf = requested.file_name().ok_or(t(
        "驱动器或网络共享的根目录不能解散。",
        "You cannot dissolve a drive root or a network share root.",
    ))?;

    let parent = fs::canonicalize(requested.parent().ok_or(t(
        "驱动器或网络共享的根目录不能解散。",
        "You cannot dissolve a drive root or a network share root.",
    ))?)
    .map_err(|error| {
        crate::i18n::fmt!(
            "无法访问上一级目录：{error}",
            "Could not access the parent folder: {error}"; error
        )
    })?;
    let parent_handle =
        open_entry(&parent, FILE_TRAVERSE.0, SHARE_WITHOUT_DELETE).map_err(|error| {
            crate::i18n::fmt!(
                "无法打开上一级目录：{error}",
                "Could not open the parent folder: {error}"; error
            )
        })?;
    check_directory(&parent_handle)?;

    // Open the selected directory itself, even if it is a dangling link. Keeping
    // both directories open without delete sharing prevents replacements by name.
    // The source is also protected from concurrent writes to its reparse data.
    let source_path = parent.join(leaf);
    let source_handle = open_entry(&source_path, DELETE.0, FILE_SHARE_READ.0).map_err(|error| {
        crate::i18n::fmt!(
            "无法打开所选文件夹：{error}",
            "Could not open the selected folder: {error}"; error
        )
    })?;
    check_directory(&source_handle)?;

    let mut names = fs::read_dir(&source_path)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|item| item.file_name()))
                .collect::<io::Result<Vec<_>>>()
        })
        .map_err(|error| {
            crate::i18n::fmt!(
                "无法列出全部子项：{error}",
                "Could not list all items in the folder: {error}"; error
            )
        })?;
    names.sort_unstable();

    let mut outcome = DissolveOutcome::default();
    for name in names {
        match move_entry(&source_path, &parent, &name) {
            Ok(actual) => {
                outcome.moved += 1;
                outcome.renamed += usize::from(actual != name);
                outcome.published.push(actual);
            }
            Err(error) => {
                outcome.error = Some(crate::i18n::fmt!(
                    "移动「{}」失败：{error}",
                    "Could not move “{}”: {error}",
                    name.to_string_lossy(); error
                ));
                return Ok(outcome);
            }
        }
    }

    // Use the original directory handle to remove it. The filesystem checks
    // emptiness atomically, so a late incoming file cannot be discarded.
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    let removal = unsafe {
        SetFileInformationByHandle(
            handle(&source_handle),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(win32_io_error);
    match removal {
        Ok(()) => {
            drop(source_handle);
            outcome.source_removed = true;
        }
        Err(error) if error.raw_os_error() == Some(ERROR_DIR_NOT_EMPTY.0 as i32) => {
            outcome.error = Some(
                t(
                    "原文件夹有新加入的项目，已保留原文件夹。",
                    "New items appeared in the source folder, so it was kept.",
                )
                .into(),
            );
        }
        Err(error) => {
            outcome.error = Some(crate::i18n::fmt!(
                "无法移除原文件夹：{error}",
                "Could not remove the source folder: {error}"; error
            ));
        }
    }
    Ok(outcome)
}

fn open_entry(path: &Path, access: u32, share: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access | FILE_READ_ATTRIBUTES.0)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

fn check_directory(file: &File) -> Result<(), String> {
    let attributes = file
        .metadata()
        .map_err(|error| error.to_string())?
        .file_attributes();
    if attributes & ATTR_DIRECTORY == 0 || attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(t(
            "请选择普通文件夹。解散操作不会进入目录链接或挂载点。",
            "Select a regular folder. Directory links and mount points cannot be dissolved.",
        )
        .into());
    }
    Ok(())
}

fn move_entry(source: &Path, parent: &Path, name: &OsStr) -> io::Result<OsString> {
    let child = open_entry(&source.join(name), DELETE.0, SHARE_WITHOUT_DELETE)?;
    let directory = child.metadata()?.file_attributes() & ATTR_DIRECTORY != 0;
    // On conflict, ask the filesystem for the next available name. No check
    // followed by a replacing move: every attempt refuses to overwrite.
    for index in 1..=100_000 {
        let candidate = if index == 1 {
            name.to_owned()
        } else {
            numbered_name(name, directory, index)
        };
        match move_handle_no_replace(&child, &parent.join(&candidate)) {
            Ok(()) => return Ok(candidate),
            Err(error) if is_collision(&error, parent, &candidate) => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(t(
        "无法分配可用的同名编号。",
        "Could not find an unused number for the duplicate name.",
    )))
}

pub(super) fn numbered_name(name: &OsStr, directory: bool, index: u32) -> OsString {
    let path = Path::new(name);
    let (stem, extension) = if directory {
        (name, None)
    } else {
        (path.file_stem().unwrap_or(name), path.extension())
    };
    let suffix = format!(" ({index})");
    let mut ext: Vec<u16> = extension
        .into_iter()
        .flat_map(|ext| std::iter::once(b'.' as u16).chain(ext.encode_wide()))
        .collect();
    // Leave room for at least one stem code point and the numeric suffix.
    trim_utf16(&mut ext, NAME_UNITS - suffix.len() - 2);
    let mut name: Vec<u16> = stem.encode_wide().collect();
    trim_utf16(&mut name, NAME_UNITS - suffix.len() - ext.len());
    name.extend(suffix.encode_utf16());
    name.extend(ext);
    OsString::from_wide(&name)
}

fn trim_utf16(units: &mut Vec<u16>, limit: usize) {
    if units.len() > limit {
        let split_pair = limit > 0
            && (0xd800..=0xdbff).contains(&units[limit - 1])
            && (0xdc00..=0xdfff).contains(&units[limit]);
        units.truncate(limit - usize::from(split_pair));
    }
}

pub(super) fn is_collision(error: &io::Error, parent: &Path, name: &OsStr) -> bool {
    error.raw_os_error().is_some_and(|code| {
        code == ERROR_FILE_EXISTS.0 as i32
            || code == ERROR_ALREADY_EXISTS.0 as i32
            || (code == ERROR_ACCESS_DENIED.0 as i32
                && fs::symlink_metadata(parent.join(name)).is_ok())
    })
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use windows::Win32::{
        Foundation::ERROR_SHARING_VIOLATION,
        Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW},
    };

    #[test]
    fn dissolve_names_conflicts_and_preserves_hidden_and_nested_items() {
        let work = tempfile::tempdir().unwrap();
        let parent = work.path();
        let source = parent.join("待解散");
        fs::create_dir_all(source.join("照片")).unwrap();
        fs::create_dir_all(source.join("现有目录")).unwrap();
        fs::create_dir_all(source.join("待解散")).unwrap();
        fs::write(source.join("照片").join("里面.txt"), b"nested").unwrap();
        fs::write(source.join("待解散").join("保留.txt"), b"same as source").unwrap();
        fs::write(source.join("报告.txt"), b"from folder").unwrap();
        fs::write(source.join("隐藏.txt"), b"hidden").unwrap();
        let hidden_path = super::super::wide(source.join("隐藏.txt"));
        unsafe {
            SetFileAttributesW(
                windows::core::PCWSTR(hidden_path.as_ptr()),
                FILE_ATTRIBUTE_HIDDEN,
            )
        }
        .unwrap();
        fs::write(parent.join("报告.txt"), b"existing").unwrap();
        fs::write(parent.join("报告 (2).txt"), b"existing numbered").unwrap();
        fs::write(parent.join("照片"), b"file with same name as directory").unwrap();
        fs::create_dir_all(parent.join("现有目录")).unwrap();
        fs::write(parent.join("现有目录").join("保留.txt"), b"existing folder").unwrap();

        let result = dissolve(source.to_str().unwrap()).unwrap();
        assert!(result.source_removed, "{result:?}");
        assert_eq!((result.moved, result.renamed), (5, 4));
        assert!(result.published.iter().any(|n| n == "报告 (3).txt"));
        assert_eq!(result.published.len(), result.moved);
        assert!(!source.exists());
        assert!(parent.join("现有目录 (2)").is_dir());
        assert_eq!(
            fs::read(parent.join("现有目录").join("保留.txt")).unwrap(),
            b"existing folder"
        );
        assert_eq!(
            fs::read(parent.join("待解散 (2)").join("保留.txt")).unwrap(),
            b"same as source"
        );
        assert_eq!(fs::read(parent.join("报告.txt")).unwrap(), b"existing");
        assert_eq!(
            fs::read(parent.join("报告 (2).txt")).unwrap(),
            b"existing numbered"
        );
        assert_eq!(
            fs::read(parent.join("报告 (3).txt")).unwrap(),
            b"from folder"
        );
        assert_eq!(
            fs::read(parent.join("照片 (2)").join("里面.txt")).unwrap(),
            b"nested"
        );
        let hidden = parent.join("隐藏.txt");
        assert_eq!(fs::read(&hidden).unwrap(), b"hidden");
        assert_ne!(
            fs::metadata(hidden).unwrap().file_attributes() & FILE_ATTRIBUTE_HIDDEN.0,
            0
        );
    }

    #[test]
    fn dissolve_empty_directory_and_reject_volume_root() {
        let work = tempfile::tempdir().unwrap();
        let empty = work.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let result = dissolve(empty.to_str().unwrap()).unwrap();
        assert!(result.source_removed);
        assert_eq!(result.moved, 0);
        assert!(!empty.exists());
        let root = work.path().ancestors().last().unwrap();
        assert!(dissolve(root.to_str().unwrap()).is_err());
    }

    #[test]
    fn dissolve_partial_result_keeps_locked_child_and_can_resume() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("partial");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), b"moved first").unwrap();
        let locked = source.join("z.txt");
        fs::write(&locked, b"locked").unwrap();
        let read_lock = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&locked)
            .unwrap();
        assert_eq!(
            open_entry(&locked, DELETE.0, SHARE_WITHOUT_DELETE)
                .unwrap_err()
                .raw_os_error(),
            Some(ERROR_SHARING_VIOLATION.0 as i32),
        );

        let result = dissolve(source.to_str().unwrap()).unwrap();
        assert_eq!(result.moved, 1);
        assert!(
            !result.source_removed && result.error.is_some(),
            "{result:?}"
        );
        assert_eq!(fs::read(work.path().join("a.txt")).unwrap(), b"moved first");
        assert_eq!(fs::read(&locked).unwrap(), b"locked");
        drop(read_lock);
        let result = dissolve(source.to_str().unwrap()).unwrap();
        assert!(
            result.source_removed && result.error.is_none(),
            "{result:?}"
        );
        assert_eq!(fs::read(work.path().join("z.txt")).unwrap(), b"locked");
    }

    #[test]
    fn dissolve_junction_is_refused_and_child_junction_moves_as_a_link() {
        let work = tempfile::tempdir().unwrap();
        let parent = work.path();
        let target = parent.join("真实目录");
        let source = parent.join("待解散");
        let link = source.join("目录链接");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(target.join("保留.txt"), b"target").unwrap();
        let create = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "New-Item -ItemType Junction -Path $env:QINGYU_TEST_JUNCTION -Target $env:QINGYU_TEST_TARGET -ErrorAction Stop | Out-Null"])
            .env("QINGYU_TEST_JUNCTION", &link)
            .env("QINGYU_TEST_TARGET", &target)
            .status()
            .unwrap();
        assert!(create.success());

        assert!(dissolve(link.to_str().unwrap()).is_err());
        assert_eq!(fs::read(target.join("保留.txt")).unwrap(), b"target");
        let result = dissolve(source.to_str().unwrap()).unwrap();
        assert!(
            result.source_removed && result.error.is_none(),
            "{result:?}"
        );
        assert_eq!(result.moved, 1);
        let moved = parent.join("目录链接");
        assert_ne!(
            fs::symlink_metadata(&moved).unwrap().file_attributes()
                & FILE_ATTRIBUTE_REPARSE_POINT.0,
            0
        );
        assert_eq!(fs::read(target.join("保留.txt")).unwrap(), b"target");
        fs::remove_dir(moved).unwrap();
    }
}
