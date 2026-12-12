use serde_json::{Value, json};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, Prefix},
};
use windows::{
    Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW,
    },
    core::PCWSTR,
};

const DRIVE_FIXED: u32 = 3;
const SCAN_LIMIT: usize = 64;
const SAMPLE_LIMIT: usize = 4;

fn local_directory(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    if parts.next() != Some(Component::RootDir)
        || !parts.all(|part| matches!(part, Component::Normal(_)))
    {
        return false;
    }
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return false;
    }

    // Inspect ancestors from the volume root before walking into a nested path.
    let chain: Vec<_> = path.ancestors().take(33).collect();
    if chain.len() > 32 {
        return false;
    }
    let avoid = FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0;
    chain.iter().rev().all(|parent| {
        fs::symlink_metadata(parent)
            .is_ok_and(|meta| meta.is_dir() && meta.file_attributes() & avoid == 0)
    })
}

pub fn summary(path: &str, show_hidden: bool, show_protected: bool) -> Value {
    let path = Path::new(path);
    if !local_directory(path) {
        return Value::Null;
    }
    let Ok(directory) = fs::read_dir(path) else {
        return Value::Null;
    };
    let mut files = 0;
    let mut folders = 0;
    let mut names = Vec::with_capacity(SAMPLE_LIMIT);
    let mut partial = false;
    for (index, child) in directory.take(SCAN_LIMIT + 1).enumerate() {
        if index == SCAN_LIMIT {
            partial = true;
            break;
        }
        let Ok((entry, metadata)) =
            child.and_then(|entry| entry.metadata().map(|meta| (entry, meta)))
        else {
            partial = true;
            continue;
        };
        let flags = metadata.file_attributes();
        if flags & FILE_ATTRIBUTE_HIDDEN.0 != 0
            && (!show_hidden || (!show_protected && flags & FILE_ATTRIBUTE_SYSTEM.0 != 0))
        {
            continue;
        }
        if metadata.is_dir() {
            folders += 1;
        } else {
            files += 1;
        }
        if names.len() < SAMPLE_LIMIT {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    json!({"folders": folders, "files": files, "names": names, "partial": partial})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_remote_and_non_absolute_roots() {
        for path in [
            r"\\server\share",
            r"C:relative",
            r"C:\a\..\b",
            r"\\?\UNC\server\share",
        ] {
            assert!(summary(path, true, true).is_null());
        }
    }

    #[test]
    fn samples_only_direct_children_and_marks_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        fs::create_dir_all(dir.path().join("folder").join("subfolder")).unwrap();
        fs::write(dir.path().join("demo.txt"), b"x").unwrap();
        let small = summary(path, false, false);
        assert_eq!(small["folders"], 1);
        assert_eq!(small["files"], 1);
        assert_eq!(small["partial"], false);
        for i in 0..SCAN_LIMIT {
            fs::write(dir.path().join(format!("{i}.txt")), b"").unwrap();
        }
        let big = summary(path, false, false);
        assert_eq!(big["partial"], true);
        assert_eq!(big["names"].as_array().unwrap().len(), SAMPLE_LIMIT);
    }
}
