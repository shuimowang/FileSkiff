//! Keep the Shell's recycle-only contract. No forced deletes or process control.
use super::{history, identity, path_key, selection_roots, shell_operation};
use crate::i18n::t;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, path::Path};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

pub(crate) fn stamp(path: &Path) -> Option<String> {
    if !identity::local(path) {
        return None;
    }
    let id = identity::inspect(path)?;
    let mut hash = Sha256::new();
    hash.update(id.fingerprint());
    hash.update(path.to_str()?.as_bytes());
    Some(format!("{:x}", hash.finalize()))
}

pub(crate) fn locked(path: &Path) -> bool {
    // Asking for DELETE access with all sharing enabled performs no deletion.
    // Do not reject access denied here: the parent may grant delete-child.
    identity::local(path)
        && identity::open(path, DELETE, SHARE)
            .is_err_and(|err| matches!(err.raw_os_error(), Some(32 | 33)))
}

fn blocked() -> &'static str {
    t(
        "正在被占用。请关闭使用它的程序后重试。",
        "In use. Close the app using this item, then retry.",
    )
}

fn changed() -> &'static str {
    t(
        "此路径的项目已变化或无法核实，请重新选择。",
        "The item changed or could not be verified. Select it again.",
    )
}

pub(super) fn run(paths: &[String], retry: Option<&[String]>) -> Result<Value, String> {
    if paths.is_empty() || retry.is_some_and(|tokens| tokens.len() != paths.len()) {
        return Err(t("请先选择项目。", "Select an item first.").into());
    }
    // Keep per-item failures below, but reject ambiguous roots before Shell dispatch.
    let items = selection_roots(paths, |_| Ok(()))?;
    let total = items.len();
    let mut failures = Vec::new();
    let operation = history::track("recycle", &paths[0], "", total, |entry| {
        let mut eligible = Vec::with_capacity(total);
        let mut stamps = Vec::with_capacity(total);
        for (path, index) in items {
            let id = stamp(path);
            let reason = if retry.is_some_and(|tokens| id.as_deref() != Some(&tokens[index])) {
                Some((changed().to_owned(), None))
            } else if let Err(err) = fs::symlink_metadata(path) {
                Some((err.to_string(), None))
            } else if locked(path) {
                Some((blocked().to_owned(), id))
            } else {
                eligible.push(path);
                stamps.push(id);
                continue;
            };
            if let Some((reason, retry)) = reason {
                failures.push(json!({"path":path,"reason":reason,"retry":retry}));
            }
        }
        if !eligible.is_empty() {
            // Until the Shell confirms a given source, treat it as incomplete.
            let mut pending: HashSet<_> = eligible.iter().map(|path| path_key(path)).collect();
            let result = shell_operation(&eligible, None, false, entry, Some(&mut pending));
            for (path, original) in eligible.into_iter().zip(stamps) {
                // Some providers replace the source IShellItem between the
                // two callbacks. A successful batch plus a missing original
                // also confirms completion. Access errors are never success.
                if !pending.contains(&path_key(path))
                    || (result.is_ok()
                        && fs::symlink_metadata(path)
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
                {
                    continue;
                }
                let current = stamp(path);
                let unchanged = original.is_some() && original == current;
                let reason = if original.is_some() && !unchanged {
                    changed().to_owned()
                } else if locked(path) {
                    blocked().to_owned()
                } else {
                    result.as_ref().err().cloned().unwrap_or_else(|| {
                        t(
                            "未确认移入回收站，请检查原位置。",
                            "Recycling was not confirmed. Check the original location.",
                        )
                        .into()
                    })
                };
                failures.push(
                    json!({"path":path,"reason":reason,"retry":original.filter(|_|unchanged)}),
                );
            }
        }
        entry.count = total;
        entry.completed = total - failures.len();
        if failures.is_empty() {
            entry.cancelled = false;
        }
        if let Some(failed) = failures.first() {
            return Err(failed["reason"].as_str().unwrap_or_default().to_owned());
        }
        Ok(())
    });
    if failures.is_empty() {
        operation?;
    }
    Ok(json!({"total":total,"completed":total-failures.len(),"failures":failures}))
}

#[cfg(test)]
#[test]
fn ambiguous_recycle_is_rejected_before_dispatch_even_for_parent_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("İ");
    let second = root.path().join("i\u{0307}");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let child = second.join("child.txt");
    fs::write(&child, "x").unwrap();
    let selected = |p: &Path| p.display().to_string();
    let mut dispatch = 0;
    for other in [&second, &child] {
        let args = [selected(&first), selected(other)];
        if selection_roots(&args, |_| Ok(())).is_ok() {
            dispatch += 1;
        }
    }
    assert_eq!(dispatch, 0);
    let normal = [selected(&child), selected(&first), selected(&second)];
    let mut args = normal.to_vec();
    args.remove(1);
    assert_eq!(
        selection_roots(&args, |_| Ok(())).unwrap(),
        vec![(second.as_path(), 1)]
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn locked_file_is_not_removed_and_replacement_is_not_retried() {
        let _lock = super::super::HISTORY_TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("占用 test.txt");
        fs::write(&path, b"first").unwrap();
        let args = [path.to_str().unwrap().to_owned()];
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        assert!(locked(&path));
        let result = run(&args, None).unwrap();
        assert_eq!(result["completed"], 0);
        assert_eq!(result["failures"][0]["reason"], blocked());
        let old = result["failures"][0]["retry"].as_str().unwrap().to_owned();
        drop(handle);
        assert!(!locked(&path));
        fs::rename(&path, dir.path().join("first")).unwrap();
        fs::write(&path, b"second").unwrap();
        let result = run(&args, Some(&[old])).unwrap();
        assert_eq!(result["completed"], 0);
        assert!(result["failures"][0]["retry"].is_null());
        assert_eq!(fs::read(path).unwrap(), b"second");
    }
}
