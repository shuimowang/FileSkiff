use super::Change;
use crate::i18n::t;
use crate::quicker::command_line_len;
use std::collections::HashSet;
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
    if super::is_clipboard_action(id) {
        for arg in clipboard_args(id, events)? {
            if !live.load(Relaxed) {
                break;
            }
            crate::quicker::call(&starter, &arg, 20, live)?;
        }
        return Ok(());
    }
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

// The clipboard action interprets anything except the literal "Notify:" prefix
// as a request to open its main window. Its card consumes raw paths, one per line.
fn clipboard_args(id: &str, events: &[Change]) -> Result<Vec<String>, String> {
    let prefix = format!("runaction:{id}?Notify:");
    let mut seen = HashSet::new();
    let mut latest = Vec::new();
    // Work backwards so a rename replaces writes to its old path in this
    // batch. A later file that reuses the old name still gets its own entry.
    for change in events.iter().rev() {
        if seen.insert(&change.path) {
            latest.push(change);
        }
        if let Some(old) = &change.old {
            seen.insert(old);
        }
    }
    let mut args = Vec::new();
    let mut arg = prefix.clone();
    let mut count = 0;
    for change in latest.into_iter().rev() {
        // Use the destination of a rename. Deleted files belong in the card too.
        let path = change
            .path
            .to_str()
            .filter(|s| change.path.is_absolute() && !s.contains(['\r', '\n', '\0']))
            .ok_or(t(
                "无法将此路径作为文件通知发送。",
                "This path cannot be sent as a file notification.",
            ))?;
        let end = arg.len();
        if count > 0 {
            arg.push_str("\r\n");
        }
        arg.push_str(path);
        if count == MAX_BATCH || command_line_len(&arg) > MAX_ARGUMENT {
            if count > 0 {
                arg.truncate(end);
                args.push(arg);
                arg = format!("{prefix}{path}");
                count = 0;
            }
            if command_line_len(&arg) > MAX_ARGUMENT {
                return Err(t(
                    "文件路径太长，无法传给 Quicker 动作。",
                    "The file path is too long for a Quicker action.",
                )
                .into());
            }
        }
        count += 1;
    }
    if count > 0 {
        args.push(arg);
    }
    Ok(args)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::ChangeType;
    use serde_json::json;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    #[test]
    fn clipboard_sends_distinct_raw_paths_for_either_guid_case() {
        let base = PathBuf::from(r"D:\工作 目录");
        let file = base.join("更新 + 100% & #.txt");
        let changes = [
            Change::new(ChangeType::Changed, base.join("旧.txt"), None),
            Change::new(ChangeType::Renamed, file.clone(), Some(base.join("旧.txt"))),
            Change::new(ChangeType::Changed, file, None),
            Change::new(ChangeType::Deleted, base.join("删掉了.txt"), None),
        ];
        for id in [
            crate::monitor::CLIPBOARD_ACTION,
            "06563728-27BE-49AE-27C7-08DE9AFCB260",
        ] {
            assert!(crate::monitor::is_clipboard_action(id));
            assert_eq!(
                clipboard_args(id, &changes).unwrap(),
                vec![format!(
                    "runaction:{id}?Notify:D:\\工作 目录\\更新 + 100% & #.txt\r\nD:\\工作 目录\\删掉了.txt"
                )]
            );
            assert!(clipboard_args(id, &[]).unwrap().is_empty());
        }
        assert!(!crate::monitor::is_clipboard_action(
            "784c1896-def1-4c9e-8ad8-ec5e18d06784"
        ));
    }

    #[test]
    fn clipboard_batches_are_bounded_and_never_send_ambiguous_paths() {
        let id = crate::monitor::CLIPBOARD_ACTION;
        let change =
            |name: &str| Change::new(ChangeType::Created, Path::new(r"D:\").join(name), None);
        let files: Vec<_> = (0..21).map(|i| change(&i.to_string())).collect();
        let batches = clipboard_args(id, &files).unwrap();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].lines().count(), 20);
        assert_eq!(batches[1], format!("runaction:{id}?Notify:D:\\20"));
        let files = [change(&"a".repeat(12000)), change(&"b".repeat(12000))];
        let batches = clipboard_args(id, &files).unwrap();
        assert_eq!(batches.len(), 2);
        assert!(batches.iter().all(|s| command_line_len(s) <= MAX_ARGUMENT));
        assert!(clipboard_args(id, &[change(&"a".repeat(MAX_ARGUMENT))]).is_err());
        assert!(clipboard_args(id, &[change("a\nb")]).is_err());
        let odd = std::ffi::OsString::from_wide(&[0xd800]);
        assert!(
            clipboard_args(
                id,
                &[Change::new(
                    ChangeType::Deleted,
                    Path::new(r"D:\").join(odd),
                    None
                )]
            )
            .is_err()
        );
    }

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
