//! Explicit exports to a chosen folder. Publish the complete copy without
//! replacing any existing entry, even if two windows finish together.
use super::worker;
use crate::{files::child_path, i18n::t};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn png(source: &str, folder: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(worker::failed());
    }
    save(source, folder, "png", bytes)
}

pub(crate) fn draft(source: &str, folder: &str, text: &str) -> Result<PathBuf, String> {
    if text.len() > 4 * 1024 * 1024 || text.contains('\0') {
        return Err(t(
            "无法将此草稿另存为 TXT 文件。",
            "This draft cannot be saved as a TXT file.",
        )
        .into());
    }
    // The copy is independent of the original file. It can still be saved
    // after another program has removed, replaced, or locked that file.
    save(source, folder, "txt", text.as_bytes())
}

fn save(source: &str, folder: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = Path::new(folder);
    let stem = Path::new(source)
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(worker::failed)?;
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(worker::failed());
    }
    let name: String = stem.chars().take(90).collect();
    let mut staged = tempfile::Builder::new()
        .prefix(if extension == "png" {
            ".fileskiff-image-"
        } else {
            ".fileskiff-text-"
        })
        .suffix(".tmp")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    staged
        .write_all(bytes)
        .and_then(|_| staged.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    for n in 1..=9999 {
        let leaf = if n == 1 {
            format!("{name} - FileSkiff.{extension}")
        } else {
            format!("{name} - FileSkiff ({n}).{extension}")
        };
        let target = child_path(dir, &leaf)?;
        match staged.persist_noclobber(&target) {
            Ok(_) => return Ok(target),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => staged = e.file,
            Err(e) => return Err(e.error.to_string()),
        }
    }
    Err(worker::failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parallel_copies_never_overwrite_the_original_or_one_another() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().to_str().unwrap();
        let src = dir.path().join("说明.md");
        let path = src.to_str().unwrap();
        let existing = dir.path().join("说明 - FileSkiff.txt");
        fs::write(&src, b"amended").unwrap();
        fs::write(&existing, b"keep").unwrap();
        let copies = std::thread::scope(|scope| {
            let a = scope.spawn(move || draft(path, dest, "版本 A 🚢"));
            let b = scope.spawn(move || draft(path, dest, "修改 B"));
            (a.join().unwrap().unwrap(), b.join().unwrap().unwrap())
        });
        assert_ne!(copies.0, copies.1);
        assert_eq!(fs::read_to_string(&copies.0).unwrap(), "版本 A 🚢");
        assert_eq!(fs::read_to_string(&copies.1).unwrap(), "修改 B");
        assert_eq!(fs::read(&existing).unwrap(), b"keep");
        assert_eq!(fs::read(&src).unwrap(), b"amended");
        assert_eq!(fs::read_dir(dest).unwrap().count(), 4);
    }

    #[test]
    fn deleted_source_is_not_recreated_and_invalid_export_leaves_no_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().to_str().unwrap();
        let source = dir.path().join("gone.txt");
        let src = source.to_str().unwrap();
        assert!(draft(src, dest, "x\0y").is_err());
        assert!(draft(src, "relative", "no").is_err());
        assert!(png(src, dest, b"not a png").is_err());
        assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
        let copy = draft(src, dest, "").unwrap();
        assert_ne!(source, copy);
        assert!(copy.is_file());
        assert!(!source.exists());
    }
}
