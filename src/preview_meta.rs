//! Metadata for the preview pane. Run on a request worker, independent of
//! the content decoder. Never hand the selected path to a Shell handler.
use crate::{files::timestamp_millis, i18n::t};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, Prefix},
    ptr::null,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
    },
    UI::Shell::{
        ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_FRIENDLYDOCNAME, ASSOCSTR_PROGID, AssocQueryStringW,
    },
};

fn association(path: &Path, directory: bool) -> Option<String> {
    if directory {
        return Some("Directory".into());
    }
    let suffix = path.extension()?.to_str()?;
    if suffix.is_empty() || suffix.len() > 255 || suffix.contains([':', '\0']) {
        return None;
    }
    Some(format!(".{}", suffix.to_ascii_lowercase()))
}

fn windows_name(key: &str) -> Option<String> {
    let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let mut output = [0u16; 512];
    // Querying the friendly name alone may synthesize "XYZ file" even
    // when the type has no registration. Let the UI localize that case.
    for field in [ASSOCSTR_PROGID, ASSOCSTR_FRIENDLYDOCNAME] {
        let mut count = output.len() as u32;
        // SAFETY: key is terminated, count is the writable capacity in
        // UTF-16 code units, and the call does not retain these pointers.
        let status = unsafe {
            AssocQueryStringW(
                ASSOCF_INIT_IGNOREUNKNOWN,
                field,
                key.as_ptr(),
                null(),
                output.as_mut_ptr(),
                &mut count,
            )
        };
        if status != 0 || count < 2 || count as usize > output.len() {
            return None;
        }
    }
    let end = output.iter().position(|&c| c == 0)?;
    let name = String::from_utf16(&output[..end]).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn type_name(path: &Path, directory: bool) -> Option<String> {
    type Cache = HashMap<String, (Instant, Option<String>)>;
    static NAMES: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = association(path, directory)?;
    let names = NAMES.get_or_init(Mutex::default);
    if let Ok(cache) = names.lock()
        && let Some((when, name)) = cache.get(&key)
        && when.elapsed() < Duration::from_secs(60)
    {
        return name.clone();
    }
    // Do not hold the shared lock during a Windows lookup. Cache only
    // associations, never file metadata, paths or folder contents.
    let name = windows_name(&key);
    if let Ok(mut cache) = names.lock() {
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, (Instant::now(), name.clone()));
    }
    name
}

pub(crate) fn details(args: &Value) -> Result<Value, String> {
    let path = Path::new(crate::text(args, "path")?);
    if !path.is_absolute()
        || !matches!(
            path.components().next(),
            Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)
                    | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _))
        )
    {
        return Err(t(
            "请选择有效的绝对文件路径。",
            "Choose a valid absolute file path.",
        )
        .into());
    }
    // Match list_directory: inspect the directory entry itself (including
    // junctions), even if the browser's isDir hint has become stale.
    let meta = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    let attrs = meta.file_attributes();
    let directory = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
    Ok(json!({
        "created":meta.created().ok().and_then(timestamp_millis),
        "modified":meta.modified().ok().and_then(timestamp_millis),
        "size":(!directory).then_some(meta.len()),
        "typeName":type_name(path, directory),
        "isDir":directory,
        "attributes":attrs,
        "readOnly":attrs & FILE_ATTRIBUTE_READONLY != 0,
        "hidden":attrs & FILE_ATTRIBUTE_HIDDEN != 0,
        "system":attrs & FILE_ATTRIBUTE_SYSTEM != 0,
        "reparsePoint":attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_send_the_extension_or_directory_class_to_windows() {
        let path = Path::new(r"C:\资料\2026 年总结.DOC");
        assert_eq!(association(path, false).as_deref(), Some(".doc"));
        assert_eq!(association(path, true).as_deref(), Some("Directory"));
        assert_eq!(association(Path::new(".env"), false), None);
        assert_eq!(association(Path::new("a."), false), None);
    }

    #[test]
    fn reports_zero_length_and_fresh_metadata_without_parsing_office_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("样本 🌱.docx");
        let query = json!({"path":path, "isDir":true});
        fs::write(&path, []).unwrap();
        let empty = details(&query).unwrap();
        assert_eq!(empty["size"], 0);
        assert_eq!(empty["isDir"], false);
        assert!(empty["created"].is_i64());
        assert!(empty["modified"].is_i64());
        fs::write(&path, b"not a valid document").unwrap();
        let fresh = details(&query).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        assert_eq!(fresh["size"], meta.len());
        assert_eq!(fresh["attributes"], meta.file_attributes());
        assert_eq!(
            fresh["created"],
            timestamp_millis(meta.created().unwrap()).unwrap()
        );
        assert_eq!(
            fresh["modified"],
            timestamp_millis(meta.modified().unwrap()).unwrap()
        );
        fs::remove_file(&path).unwrap();
        assert!(details(&query).is_err());
    }

    #[test]
    fn folder_size_is_unknown_even_with_children() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("项目.xlsx");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("item.txt"), b"child").unwrap();
        let info = details(&json!({"path":folder, "isDir":false})).unwrap();
        assert_eq!(info["isDir"], true);
        assert!(info["size"].is_null());
        assert_eq!(
            info["attributes"].as_u64().unwrap() as u32 & FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_DIRECTORY
        );
    }

    #[test]
    fn rejects_missing_relative_or_device_paths() {
        for path in [
            "",
            "relative.txt",
            r"C:example",
            r"\\.\pipe\FileSkiff",
            "C:\\bad\0name",
        ] {
            assert!(details(&json!({"path":path})).is_err());
        }
        assert!(details(&json!({})).is_err());
    }
}
