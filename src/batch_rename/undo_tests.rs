//! These tests exercise the real Windows journal and handles, not a simulated rename.
use super::*;
use crate::files::{HISTORY_TEST_LOCK, operations, replay_history};
use std::sync::MutexGuard;

fn fresh() -> MutexGuard<'static, ()> {
    let lock = HISTORY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    operation("clear");
    lock
}
fn operation(action: &str) -> Value {
    operations(&json!({"action":action})).unwrap()
}
fn rename(args: Value) -> Value {
    let mut args = args;
    let reviewed = preview(&args).unwrap();
    assert_eq!(reviewed["errors"], 0, "{reviewed}");
    args["token"] = reviewed["token"].clone();
    let result = apply(&args).unwrap();
    assert_eq!(result["applied"], true, "{result}");
    result
}
fn filename_cases(path: &Path) -> Vec<String> {
    let mut names = fs::read_dir(path)
        .unwrap()
        .map(|item| item.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn one_history_row_handles_cycles_case_changes_and_edited_bytes() {
    let _lock = fresh();
    let temp = tempfile::tempdir().unwrap();
    let paths =
        ["甲.txt", "乙.txt", "丙.txt", "case.txt", "unchanged.bin"].map(|n| temp.path().join(n));
    for (i, p) in paths.iter().enumerate() {
        fs::write(p, i.to_string()).unwrap();
    }
    let result = rename(
        json!({"paths":paths,"overrides":{"0":"乙.txt","1":"丙.txt","2":"甲.txt","3":"CASE.txt"}}),
    );
    assert_eq!(result["undoable"], true);
    let status = operation("status");
    let row = &status["items"][0];
    assert_eq!(row["kind"], "batchRename");
    assert_eq!(status["items"].as_array().unwrap().len(), 1);
    assert_eq!(row["count"], 4);
    assert_eq!(row["completed"], 4);
    assert_eq!(row["reversible"], true);
    assert!(!status.to_string().contains("丙.txt"));
    let id = row["id"].as_u64().unwrap();
    assert!(replay_history(false, Some(id + 1)).is_err());
    assert_eq!(fs::read(&paths[1]).unwrap(), b"0");
    fs::write(&paths[1], b"edited after renaming").unwrap();
    // An unchanged file is not part of the receipt, even if it disappears.
    fs::remove_file(&paths[4]).unwrap();
    let (undo, changes) = replay_history(false, Some(id)).unwrap();
    assert_eq!(undo["canUndo"], false);
    assert_eq!(undo["redoId"], id);
    assert_eq!(changes.len(), 4);
    assert_eq!(Path::new(&changes[0].0), paths[1]);
    assert_eq!(Path::new(&changes[0].1), paths[0]);
    assert_eq!(fs::read(&paths[0]).unwrap(), b"edited after renaming");
    assert_eq!(fs::read(&paths[1]).unwrap(), b"1");
    assert_eq!(fs::read(&paths[2]).unwrap(), b"2");
    assert!(filename_cases(temp.path()).contains(&"case.txt".to_owned()));
    let redo = operation("redo");
    assert_eq!(redo["undoId"], id);
    assert_eq!(redo["items"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(&paths[1]).unwrap(), b"edited after renaming");
    assert!(filename_cases(temp.path()).contains(&"CASE.txt".to_owned()));
    assert_eq!(filename_cases(temp.path()).len(), 4);
}

#[test]
fn last_item_blocks_whole_batch_across_folders_then_retry_succeeds() {
    let _lock = fresh();
    let temp = tempfile::tempdir().unwrap();
    let dirs = ["one", "two"].map(|d| temp.path().join(d));
    for dir in &dirs {
        fs::create_dir(dir).unwrap();
    }
    let names = dirs.clone().map(|dir| dir.join("same.txt"));
    let outputs = dirs.clone().map(|dir| dir.join("new-same.txt"));
    fs::write(&names[0], b"left").unwrap();
    fs::write(&names[1], b"right").unwrap();
    rename(json!({"paths":names,"rules":{"prefix":"new-"}}));
    let id = operation("status")["undoId"].as_u64().unwrap();
    let blocked = || {
        assert!(replay_history(false, Some(id)).is_err());
        assert_eq!(operation("status")["undoId"], id);
        assert_eq!(fs::read(&outputs[0]).unwrap(), b"left");
        assert!(!names[0].exists());
    };
    fs::write(&names[1], b"occupied").unwrap();
    blocked();
    assert_eq!(fs::read(&names[1]).unwrap(), b"occupied");
    fs::remove_file(&names[1]).unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(&outputs[1])
        .unwrap();
    blocked();
    drop(held);
    let moved = temp.path().join("elsewhere");
    fs::rename(&outputs[1], &moved).unwrap();
    blocked();
    fs::write(&outputs[1], b"right").unwrap();
    blocked();
    fs::remove_file(&outputs[1]).unwrap();
    fs::rename(&moved, &outputs[1]).unwrap();
    operation("undo");
    assert_eq!(fs::read(&names[1]).unwrap(), b"right");
    fs::write(&outputs[1], b"external").unwrap();
    assert!(replay_history(true, Some(id)).is_err());
    assert_eq!(operation("status")["redoId"], id);
    assert_eq!(fs::read(&names[0]).unwrap(), b"left");
    assert_eq!(fs::read(&outputs[1]).unwrap(), b"external");
    fs::remove_file(&outputs[1]).unwrap();
    operation("redo");
    assert_eq!(fs::read(&outputs[0]).unwrap(), b"left");
    assert_eq!(fs::read(&outputs[1]).unwrap(), b"right");
}

#[test]
fn replacing_parent_but_keeping_file_id_is_detected() {
    let _lock = fresh();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("origin");
    let other = tmp.path().join("renamed-folder");
    fs::create_dir(&dir).unwrap();
    let original = dir.join("data.txt");
    let renamed = dir.join("new-data.txt");
    fs::write(&original, b"preserve").unwrap();
    rename(json!({"paths":[original],"rules":{"prefix":"new-"}}));
    fs::rename(&dir, &other).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::rename(other.join("new-data.txt"), &renamed).unwrap();
    assert!(replay_history(false, None).is_err());
    assert!(renamed.exists() && !original.exists());
    fs::rename(&renamed, other.join("new-data.txt")).unwrap();
    fs::remove_dir(&dir).unwrap();
    fs::rename(&other, &dir).unwrap();
    operation("undo");
    assert_eq!(fs::read(original).unwrap(), b"preserve");
}

#[test]
fn only_changed_rows_are_undoable_and_new_success_clears_redo() {
    let _lock = fresh();
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.txt");
    let b = tmp.path().join("b.txt");
    fs::write(&a, b"1").unwrap();
    fs::write(&b, b"2").unwrap();
    rename(json!({"paths":[a,b],"overrides":{"1":"c.txt"}}));
    assert_eq!(operation("status")["items"][0]["count"], 1);
    operation("undo");
    assert_eq!(operation("status")["canRedo"], true);
    rename(json!({"paths":[a,b],"rules":{"suffix":"-other"}}));
    assert_eq!(operation("status")["canRedo"], false);
    assert!(replay_history(true, None).is_err());
    assert_eq!(operation("clear")["canUndo"], false);
    assert!(replay_history(false, None).is_err());
    assert!(tmp.path().join("a-other.txt").exists());
}

#[test]
fn unsupported_item_never_allows_partial_batch_replay() {
    let _lock = fresh();
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.txt");
    let b = tmp.path().join("b.txt");
    fs::write(&a, b"one").unwrap();
    fs::write(&b, b"two").unwrap();
    fs::hard_link(&b, tmp.path().join("peer.txt")).unwrap();
    let result = rename(json!({"paths":[a,b],"rules":{"prefix":"new-"}}));
    assert_eq!(result["undoable"], false);
    let status = operation("status");
    assert_eq!(status["items"][0]["reversible"], false);
    assert_eq!(status["canUndo"], false);
    assert!(replay_history(false, None).is_err());
    assert_eq!(fs::read(tmp.path().join("new-a.txt")).unwrap(), b"one");
    assert_eq!(fs::read(tmp.path().join("peer.txt")).unwrap(), b"two");
}
