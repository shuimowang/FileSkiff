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

// Only invoked after dwell, on a worker. Never follow the link, request
// its arguments, touch an online-only file, or test the target's existence.
pub(crate) fn shortcut_target(path: &str) -> Option<String> {
    let file = Path::new(path);
    if !crate::files::shortcut::is_link(file) || !local_directory(file.parent()?) {
        return None;
    }
    let meta = fs::symlink_metadata(file).ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 || meta.file_attributes() & 0x441400 != 0 {
        return None;
    }
    crate::previews::shortcut_target(file)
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

// Measure actual glyph advances, never split a surrogate pair, emoji or
// combining sequence. Preserve both ends of unexpectedly long paths.
pub(crate) fn wrap(value: &str, max: usize, fits: impl Fn(&str) -> bool) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut safe: String = value
        .chars()
        .take(2048)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if value.len() > 2048 && value.chars().nth(2048).is_some() {
        let last = value.char_indices().rev().nth(511).map_or(0, |(i, _)| i);
        safe.push('…');
        safe.extend(value[last..].chars().filter(|c| !c.is_control()));
    }
    let mut offsets: Vec<_> = safe.grapheme_indices(true).map(|v| v.0).collect();
    offsets.push(safe.len());
    let mut lines = Vec::new();
    let end = offsets.len() - 1;
    let mut from = 0;
    while from < end && lines.len() < max {
        let count = (end - from).min(192);
        let mut low = 0usize;
        let mut high = count + 1;
        while low + 1 < high {
            let n = (low + high) / 2;
            if fits(&safe[offsets[from]..offsets[from + n]]) {
                low = n
            } else {
                high = n
            }
        }
        let mut len = low.max(1);
        if lines.len() + 1 == max && from + len < end {
            let mut keep = len;
            loop {
                let left = from + keep / 2;
                let right = end - (keep - keep / 2);
                let part = format!(
                    "{}…{}",
                    &safe[offsets[from]..offsets[left]],
                    &safe[offsets[right]..]
                );
                if fits(&part) || keep == 0 {
                    lines.push(part);
                    break;
                }
                keep -= 1;
            }
            break;
        }
        if from + len < end {
            // Prefer a directory separator or word boundary, but don't
            // waste most of a line for one exceptionally long segment.
            let min = (len * 3 / 5).max(1);
            for separators in [&['\\', '/'][..], &[' ', '\u{3000}'][..]] {
                if let Some(n) = (min..=len)
                    .rev()
                    .find(|&n| safe[..offsets[from + n]].ends_with(separators))
                {
                    len = n;
                    break;
                }
            }
        }
        lines.push(safe[offsets[from]..offsets[from + len]].to_owned());
        from += len;
    }
    lines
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
