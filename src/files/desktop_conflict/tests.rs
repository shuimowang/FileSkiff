use super::*;
use crate::files::{self, TransferControl, history};

fn transfer(
    paths: &[PathBuf],
    dest: &Path,
    moving: bool,
    ask: Prompt,
) -> Result<Vec<String>, String> {
    let list = paths
        .iter()
        .map(|p| p.to_str().unwrap().to_string())
        .collect::<Vec<_>>();
    TransferControl::with_prompt(ask).run(|| {
        files::transfer_items(
            &list,
            dest.to_str().unwrap(),
            moving,
            &mut history::Entry::default(),
        )
    })
}

fn choose_replace(q: &Question) -> (Choice, bool) {
    assert!(q.can_replace);
    (Choice::Replace, false)
}
fn unexpected(_: &Question) -> (Choice, bool) {
    panic!("unexpected conflict")
}

#[test]
fn replace_shortcut_in_place_without_changing_other_items() {
    for moving in [true, false] {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("个人应用");
        fs::create_dir(&out).unwrap();
        let a = t.path().join("PotPlayer 64 bit.lnk");
        let b = out.join(a.file_name().unwrap());
        fs::write(&a, b"incoming").unwrap();
        fs::write(&b, b"previous").unwrap();
        fs::write(out.join("PotPlayer 64 bit (2).lnk"), b"unrelated").unwrap();
        let r = transfer(std::slice::from_ref(&a), &out, moving, choose_replace).unwrap();
        assert_eq!(r, vec![b.to_string_lossy().to_string()]);
        assert_eq!(fs::read(&b).unwrap(), b"incoming");
        assert_eq!(a.exists(), !moving);
        assert_eq!(
            fs::read(out.join("PotPlayer 64 bit (2).lnk")).unwrap(),
            b"unrelated"
        );
        assert_eq!(out.read_dir().unwrap().count(), 2);
    }
}

#[test]
fn cancel_during_planning_keeps_even_the_earlier_decisions_untouched() {
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("mapped");
    fs::create_dir(&out).unwrap();
    let paths = ["first.txt", "a.lnk", "b.lnk"].map(|name| t.path().join(name));
    for f in &paths {
        fs::write(f, b"new").unwrap();
    }
    for f in &paths[1..] {
        fs::write(out.join(f.file_name().unwrap()), b"old").unwrap();
    }
    let r = transfer(&paths, &out, true, |q| {
        if q.source.ends_with("a.lnk") {
            (Choice::Replace, false)
        } else {
            (Choice::Cancel, false)
        }
    })
    .unwrap();
    assert!(r.is_empty());
    for p in paths {
        assert_eq!(fs::read(p).unwrap(), b"new");
    }
    assert!(!out.join("first.txt").exists());
    for n in ["a.lnk", "b.lnk"] {
        assert_eq!(fs::read(out.join(n)).unwrap(), b"old");
    }
}

#[test]
fn apply_all_is_scoped_to_this_batch_and_file_kind() {
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("mapped");
    fs::create_dir(&out).unwrap();
    let paths = ["one.lnk", "two.LNK", "real.txt", "next.txt"].map(|n| t.path().join(n));
    for p in &paths {
        fs::write(p, b"new").unwrap();
        fs::write(out.join(p.file_name().unwrap()), b"old").unwrap();
    }
    let r = transfer(&paths, &out, false, |q| {
        assert!(q.batch);
        if q.source.ends_with("one.lnk") {
            (Choice::Replace, true)
        } else if q.source.ends_with("real.txt") {
            (Choice::Skip, true)
        } else {
            panic!("same decision should have been reused")
        }
    })
    .unwrap();
    assert_eq!(r.len(), 2);
    for p in &paths {
        let expected = if shortcut(p) { b"new" } else { b"old" };
        assert_eq!(
            &fs::read(out.join(p.file_name().unwrap())).unwrap(),
            expected
        );
    }
    assert!(
        transfer(&paths[..1], &out, false, |_| (Choice::Skip, false))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn repeated_source_name_cannot_overwrite_another_selection() {
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("mapped");
    let other = t.path().join("other");
    fs::create_dir(&out).unwrap();
    fs::create_dir(&other).unwrap();
    let paths = [t.path().join("a.txt"), other.join("a.txt")];
    fs::write(&paths[0], b"first").unwrap();
    fs::write(&paths[1], b"second").unwrap();
    let r = transfer(&paths, &out, false, |q| {
        assert!(q.repeated && !q.can_replace);
        (Choice::Keep, false)
    })
    .unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(fs::read(out.join("a.txt")).unwrap(), b"first");
    assert_eq!(fs::read(out.join("a (2).txt")).unwrap(), b"second");
}

#[test]
fn directory_and_hard_link_replacements_are_not_offered() {
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("mapped");
    fs::create_dir(&out).unwrap();
    let d = t.path().join("dir");
    fs::create_dir(&d).unwrap();
    fs::create_dir(out.join("dir")).unwrap();
    let f = t.path().join("other.lnk");
    fs::write(&f, b"source").unwrap();
    fs::hard_link(&f, out.join("other.lnk")).unwrap();
    let paths = [d, f];
    let r = transfer(&paths, &out, true, |q| {
        assert!(!q.can_replace);
        (Choice::Skip, false)
    })
    .unwrap();
    assert!(r.is_empty());
    assert!(paths.iter().all(|f| f.exists()));
    assert_eq!(out.read_dir().unwrap().count(), 2);
}

#[test]
fn stale_or_locked_replacement_never_turns_into_a_numbered_copy() {
    for mode in 0..5 {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("mapped");
        fs::create_dir(&out).unwrap();
        let source = t.path().join("app.lnk");
        let dest = out.join("app.lnk");
        fs::write(&source, b"new").unwrap();
        fs::write(&dest, b"old").unwrap();
        let pending = Replacement::capture(&source, &dest, mode == 0).unwrap();
        let changed = if mode == 0 || mode == 3 {
            &source
        } else {
            &dest
        };
        let mut lock = None;
        match mode {
            0 | 1 => {
                fs::rename(changed, t.path().join("saved")).unwrap();
                fs::write(changed, b"other").unwrap();
            }
            2 => lock = Some(identity::open(&dest, GENERIC_READ, FILE_SHARE_READ).unwrap()),
            _ => fs::write(changed, b"edit").unwrap(),
        }
        let before = (fs::read(&source).unwrap(), fs::read(&dest).unwrap());
        assert!(pending.apply().is_err());
        drop(lock);
        assert_eq!(fs::read(&source).unwrap(), before.0);
        assert_eq!(fs::read(&dest).unwrap(), before.1);
        assert_eq!(out.read_dir().unwrap().count(), 1);
    }
}

#[test]
fn copy_in_its_own_folder_still_duplicates_and_move_is_a_noop() {
    let t = tempfile::tempdir().unwrap();
    let paths = [t.path().join("file.lnk")];
    fs::write(&paths[0], b"abc").unwrap();
    assert!(
        transfer(&paths, t.path(), true, unexpected)
            .unwrap()
            .is_empty()
    );
    let r = transfer(&paths, t.path(), false, unexpected).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(fs::read(t.path().join("file (2).lnk")).unwrap(), b"abc");
    assert!(paths[0].exists());
}

#[test]
fn desktop_paste_uses_the_same_conflict_plan_without_touching_clipboard() {
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("mapped");
    fs::create_dir(&out).unwrap();
    let a = t.path().join("new.txt");
    let b = out.join("new.txt");
    fs::write(&a, b"new").unwrap();
    fs::write(&b, b"old").unwrap();
    let paths = [a.to_str().unwrap().to_owned()];
    let dir = out.to_str().unwrap();
    let ctl = TransferControl::with_prompt(|q| {
        assert!(q.can_replace && !q.batch && q.moving);
        (Choice::Skip, false)
    });
    let result = ctl
        .run(|| files::paste_files(dir, &paths, true, 0, &mut history::Entry::default()))
        .unwrap();
    assert!(result.is_empty() && ctl.has_skipped());
    assert_eq!(fs::read(&b).unwrap(), b"old");
    let ctl = TransferControl::with_prompt(choose_replace);
    let result = ctl
        .run(|| files::paste_files(dir, &paths, false, 0, &mut history::Entry::default()))
        .unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(fs::read(a).unwrap(), b"new");
    assert_eq!(fs::read(b).unwrap(), b"new");
}

#[test]
fn read_only_destination_has_no_replace_option() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;
    let t = tempfile::tempdir().unwrap();
    let target = t.path().join("out");
    fs::create_dir(&target).unwrap();
    let source = t.path().join("read-only.txt");
    fs::write(&source, b"incoming").unwrap();
    let old = target.join("read-only.txt");
    drop(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .attributes(FILE_ATTRIBUTE_READONLY)
            .open(&old)
            .unwrap(),
    );
    let result = transfer(std::slice::from_ref(&source), &target, false, |q| {
        assert!(!q.can_replace);
        (Choice::Skip, false)
    })
    .unwrap();
    assert!(
        result.is_empty() && source.exists() && old.metadata().unwrap().permissions().readonly()
    );
    assert!(fs::read(&old).unwrap().is_empty());
}
