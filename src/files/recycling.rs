//! Keep the Shell's recycle-only contract. No forced deletes or process control.
use super::{history, identity, selection_roots, shell_operation};
use crate::i18n::t;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

mod progress;
pub(crate) use progress::{Progress, Snapshot};

pub(crate) fn stamp(path: &Path) -> Option<String> {
    stamp_as(path, path)
}

// Shell may normalize case and separators. Read the identity of the actual
// callback item, but bind it to the spelling in the original retry ticket.
fn stamp_as(path: &Path, requested: &Path) -> Option<String> {
    if !identity::local(path) {
        return None;
    }
    let id = identity::inspect(path)?;
    let mut hash = Sha256::new();
    hash.update(id.fingerprint());
    hash.update(requested.to_str()?.as_bytes());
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
    run_with_progress(paths, retry, &Progress::system_dialog())
}

pub(crate) fn run_with_progress(
    paths: &[String],
    retry: Option<&[String]>,
    progress: &Progress,
) -> Result<Value, String> {
    if paths.is_empty() || retry.is_some_and(|tokens| tokens.len() != paths.len()) {
        return Err(t("请先选择项目。", "Select an item first.").into());
    }
    // Keep per-item failures below, but reject ambiguous roots before Shell dispatch.
    let items = selection_roots(paths, |_| Ok(()))?;
    let total = items.len();
    progress.begin(total)?;
    let mut failures = Vec::new();
    let mut skipped = 0;
    let operation = history::track("recycle", &paths[0], "", total, |entry| {
        let mut eligible = Vec::with_capacity(total);
        let mut stamps = Vec::with_capacity(total);
        for (path, index) in items {
            if !progress.checking(path) {
                break;
            }
            let id = stamp(path);
            if retry.is_some_and(|tokens| id.as_deref() != Some(&tokens[index])) {
                progress.checked(path, None, false);
                failures.push(json!({"path":path,"reason":changed(),"retry":null}));
                continue;
            }
            match fs::symlink_metadata(path) {
                Err(err) => {
                    progress.checked(path, None, false);
                    failures.push(json!({"path":path,"reason":err.to_string(),"retry":null}));
                }
                Ok(meta) if locked(path) => {
                    progress.checked(path, Some(&meta), false);
                    failures.push(json!({"path":path,"reason":blocked(),"retry":id}));
                }
                Ok(meta) => {
                    progress.checked(path, Some(&meta), true);
                    if let Some(tokens) = retry {
                        progress.guard_retry(path, &tokens[index]);
                    }
                    eligible.push(path);
                    stamps.push(id);
                }
            }
        }
        if !eligible.is_empty() && !progress.stopping() {
            let result = shell_operation(&eligible, None, false, entry, Some(progress));
            // GetAnyOperationsAborted can also reflect Shell failures. Only
            // a stop requested on this controller may suppress retry rows.
            let interrupted = entry.cancelled && progress.stopping();
            for (path, original) in eligible.into_iter().zip(stamps) {
                let Some(started) = progress.pending(path) else {
                    continue;
                };
                if interrupted && !started {
                    // A stopped, unattempted item must never get a retry ticket.
                    continue;
                }
                // Some providers replace the source IShellItem between the
                // two callbacks. A successful batch plus a missing original
                // also confirms completion. Access errors are never success.
                if result.is_ok() && progress.confirm_missing(path) {
                    continue;
                }
                progress.failed(path);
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
        entry.completed = progress.snapshot().completed;
        skipped = total.saturating_sub(entry.completed + failures.len());
        // A provider can report aborted when a particular item failed. Use
        // the same confirmed skipped count in the journal and the UI.
        entry.cancelled = skipped > 0;
        if let Some(failed) = failures.first() {
            return Err(failed["reason"].as_str().unwrap_or_default().to_owned());
        }
        Ok(())
    });
    let summary: Snapshot = progress.finish();
    if failures.is_empty() {
        operation?;
    }
    Ok(
        json!({"total":total,"completed":summary.completed,"failures":failures,
        "cancelled":skipped>0,"skipped":skipped}),
    )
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
    fn a_retry_queued_before_a_replacement_fails_the_pre_delete_guard() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("retry.txt");
        fs::write(&path, b"old").unwrap();
        let progress = Progress::default();
        progress.begin(1).unwrap();
        progress.guard_retry(&path, &stamp(&path).unwrap());
        assert!(progress.retry_matches(Some(&path)));
        assert!(!progress.retry_matches(None));
        let moved = dir.path().join("elsewhere");
        fs::rename(&path, &moved).unwrap();
        fs::write(&path, b"replacement").unwrap();
        assert!(!progress.retry_matches(Some(&path)));
        assert!(!progress.retry_matches(Some(&moved)));
        assert_eq!(fs::read(path).unwrap(), b"replacement");
    }

    #[test]
    fn shell_sink_refuses_permanent_delete_and_does_not_charge_ignored_items() {
        use crate::files::{SINK_TABLE, Sink, sink_post_delete, sink_pre_delete, sink_progress};
        use std::ptr::{from_mut, null_mut};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("untouched.txt");
        fs::write(&path, b"untouched").unwrap();
        let second = dir.path().join("other");
        fs::write(&second, b"other").unwrap();
        let progress = Progress::default();
        progress.begin(2).unwrap();
        progress.checked(&path, Some(&fs::metadata(&path).unwrap()), true);
        progress.checked(&second, Some(&fs::metadata(&second).unwrap()), true);
        let mut sink = Sink {
            table: &SINK_TABLE,
            refs: 1.into(),
            recycle_only: true,
            refused: false.into(),
            first_error: 0.into(),
            targets: Default::default(),
            pending: Default::default(),
            recycle: Some(progress.clone()),
            transfer: None,
            deleting: Default::default(),
        };
        // Feed the actual callbacks a null Shell item, using the same cached
        // pre-delete name as a provider with no display name after a delete.
        // No Shell operation is constructed and no real item is recycled.
        sink.deleting.lock().unwrap().insert(0, path.clone());
        // An unrelated rename cannot turn an explicit S_FALSE into success.
        let unrelated = dir.path().join("renamed.txt");
        fs::rename(&path, &unrelated).unwrap();
        let this = from_mut(&mut sink).cast();
        unsafe {
            assert_eq!(sink_progress(this, 1, 1), 0);
            assert_eq!(sink_post_delete(this, 0x80, null_mut(), 1, null_mut()), 0);
        }
        assert!(!progress.confirm_missing(&path));
        let status = progress.snapshot();
        assert_eq!(status.shell_fraction, Some(1.));
        assert_eq!(
            (status.completed, status.bytes, status.total_bytes),
            (0, 0, 14)
        );
        // An explicit S_OK can come without a destination shell item.
        sink.deleting.lock().unwrap().insert(0, second);
        let this = from_mut(&mut sink).cast();
        unsafe {
            assert_eq!(sink_post_delete(this, 0x80, null_mut(), 0, null_mut()), 0);
            assert!(sink_pre_delete(this, 0, null_mut()) < 0);
            progress.cancel();
            assert_eq!(sink_pre_delete(this, 0x80, null_mut()) as u32, 0x800704c7);
        }
        let status = progress.snapshot();
        assert_eq!((status.completed, status.bytes), (1, 5));
        assert_eq!(fs::read(unrelated).unwrap(), b"untouched");
    }

    #[test]
    fn stop_before_preflight_preserves_files_and_counts_selected_roots_once() {
        let _lock = super::super::HISTORY_TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        let child = folder.join("test.txt");
        fs::write(&child, b"keep").unwrap();
        let paths = [&folder, &child, &folder].map(|p| p.to_str().unwrap().to_owned());
        let progress = Progress::default();
        progress.clone().cancel();
        let report = run_with_progress(&paths, None, &progress).unwrap();
        assert_eq!(report["total"], 1);
        assert_eq!(report["skipped"], 1);
        assert_eq!(report["completed"], 0);
        assert_eq!(report["cancelled"], true);
        assert_eq!(report["failures"], json!([]));
        assert_eq!(progress.snapshot().checked, 0);
        assert!(run_with_progress(&paths, None, &progress).is_err());
        assert_eq!(fs::read(child).unwrap(), b"keep");
    }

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
        let progress = Progress::default();
        let result = run_with_progress(&args, None, &progress).unwrap();
        assert_eq!(result["completed"], 0);
        assert_eq!(result["skipped"], 0);
        assert_eq!(result["cancelled"], false);
        let status = progress.snapshot();
        assert_eq!((status.checked, status.failed), (1, 1));
        assert_eq!((status.bytes, status.total_bytes), (0, 5));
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
