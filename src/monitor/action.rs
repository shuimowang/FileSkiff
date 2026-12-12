use super::Change;
use crate::i18n::t;
use std::fmt::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(super) const MAX_PENDING: usize = 250;
const MAX_BATCH: usize = 20;
const MAX_ARGUMENT: usize = 22_000;

pub(super) fn run(
    id: &str,
    folder: &Path,
    events: &[Change],
    omitted: usize,
    live: &AtomicBool,
) -> Result<(), String> {
    let starter = crate::quicker::starter()?;
    let mut start = 0;
    while start < events.len() && live.load(Relaxed) {
        let (arg, count) = batch(
            id,
            folder,
            &events[start..],
            if start == 0 { omitted } else { 0 },
        )?;
        crate::quicker::call(&starter, &arg, 20, live)?;
        start += count;
    }
    Ok(())
}

fn batch(
    id: &str,
    folder: &Path,
    pending: &[Change],
    omitted: usize,
) -> Result<(String, usize), String> {
    let mut count = pending.len().min(MAX_BATCH);
    loop {
        let folder = wire_path(folder);
        let mut arg = format!(
            "runaction:{id}?{{\"source\":\"QingyuExplorer\",\"folder\":{folder},\"omitted\":{omitted},\"events\":["
        );
        for (index, change) in pending[..count].iter().enumerate() {
            if index != 0 {
                arg.push(',');
            }
            let kind = change.kind.name();
            let path = wire_path(&change.path);
            let prior = change
                .old
                .as_deref()
                .map_or_else(|| "null".into(), wire_path);
            let time = &change.iso;
            let _ = write!(
                arg,
                "{{\"type\":\"{kind}\",\"path\":{path},\"oldPath\":{prior},\"time\":\"{time}\"}}"
            );
        }
        arg.push_str("]}");
        if command_line_len(&arg) <= MAX_ARGUMENT {
            return Ok((arg, count));
        }
        if count == 1 {
            return Err(t(
                "文件路径太长，无法传给 Quicker 动作。",
                "The file path is too long for a Quicker action.",
            )
            .into());
        }
        count /= 2;
    }
}

fn wire_path(path: &Path) -> String {
    if let Some(path) = path.to_str() {
        return serde_json::to_string(path).expect("a UTF-8 string can be encoded as JSON");
    }
    // NTFS paths can contain lone UTF-16 surrogates. Quicker receives the same
    // surrogate escapes as it did from the .NET monitor's JSON event payload.
    let mut raw = String::from("\"");
    for unit in char::decode_utf16(path.as_os_str().encode_wide()) {
        match unit {
            Ok('"') => raw.push_str("\\\""),
            Ok('\\') => raw.push_str("\\\\"),
            Ok(character) if character <= '\u{1f}' => {
                let _ = write!(raw, "\\u{:04X}", character as u32);
            }
            Ok(character) => raw.push(character),
            Err(error) => {
                let _ = write!(raw, "\\u{:04X}", error.unpaired_surrogate());
            }
        }
    }
    raw.push('"');
    raw
}

// Count the UTF-16 size after quoting for Windows, including escaped backslashes.
fn command_line_len(arg: &str) -> usize {
    let mut length = 2;
    let mut slashes = 0;
    for unit in arg.encode_utf16() {
        length += 1;
        match unit {
            92 => slashes += 1,
            34 => {
                length += slashes + 1;
                slashes = 0;
            }
            _ => slashes = 0,
        }
    }
    length + slashes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::ChangeType;
    use serde_json::json;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    #[test]
    fn payload_keeps_original_schema_and_bounds_each_batch() {
        let base = PathBuf::from(r"D:\归档");
        let mut rename = Change::new(
            ChangeType::Renamed,
            base.join("新文件.txt"),
            Some(base.join("旧文件.txt")),
        );
        rename.iso = "2026-12-11T00:00:00.0000000Z".into();
        let changes = vec![rename; 22];
        let (arg, consumed) =
            batch("784c1896-def1-4c9e-8ad8-ec5e18d06784", &base, &changes, 3).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(arg.split_once('?').unwrap().1).unwrap();
        assert_eq!(consumed, 20);
        assert_eq!(parsed["folder"], r"D:\归档");
        assert_eq!(parsed["source"], "QingyuExplorer");
        assert_eq!(parsed["omitted"], 3);
        assert_eq!(
            parsed["events"][0],
            json!({
                "type": "Renamed", "path": r"D:\归档\新文件.txt", "oldPath": r"D:\归档\旧文件.txt",
                "time": "2026-12-11T00:00:00.0000000Z"
            })
        );
        let long = Change::new(ChangeType::Created, base.join("长文件".repeat(2_000)), None);
        let (arg, consumed) = batch("test", &base, &vec![long; 20], 0).unwrap();
        assert!(consumed < 20);
        assert!(command_line_len(&arg) <= MAX_ARGUMENT);

        let odd_name = std::ffi::OsString::from_wide(&[b'a'.into(), 0xD800, b'z'.into()]);
        let change = Change::new(ChangeType::Created, base.join(odd_name), None);
        let (arg, _) = batch("test", &base, &[change], 0).unwrap();
        assert!(arg.contains(r"a\uD800z"));
    }
}
