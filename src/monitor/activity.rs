//! Translate Windows write noise into user-visible activity, independently
//! for each rule. Custom JSON integrations keep their original event stream.
use super::{Change, ChangeType, DEDUP, MAX_RAW, PUMP};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    time::Instant,
};

#[derive(Default)]
pub(super) struct Activity {
    // Windows can report the parent's last-write time before *or* after
    // the write that caused it. No extra filesystem probes, even on UNC.
    recent_children: HashMap<String, Instant>,
    waiting: VecDeque<(Instant, Change)>,
    staging: HashSet<String>,
}

// Match the copy writer's exact nonce format, not arbitrary .partial files.
fn copy_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(".fileskiff-"))
        .and_then(|s| s.strip_suffix(".partial"))
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl Activity {
    pub(super) fn push(&mut self, mut change: Change, now: Instant, recursive: bool) {
        if recursive {
            // Observe before applying the user's event mask. A create that
            // isn't being watched mustn't surface as a parent modification.
            for p in std::iter::once(&change.path).chain(change.old.iter()) {
                if let Some(parent) = p.parent() {
                    self.recent_children
                        .insert(crate::files::path_key(parent), now);
                }
            }
        }
        if let Some(old) = &change.old
            && copy_name(old)
            && self.staging.remove(&crate::files::path_key(old))
            && old.parent() == change.path.parent()
        {
            change.kind = ChangeType::Created;
            change.old = None;
        }
        if copy_name(&change.path) {
            let key = crate::files::path_key(&change.path);
            if change.kind == ChangeType::Created && self.staging.len() < MAX_RAW {
                self.staging.insert(key);
                return;
            }
            if self.staging.contains(&key) {
                if change.kind == ChangeType::Deleted {
                    self.staging.remove(&key);
                }
                return;
            }
        }
        self.waiting.push_back((now, change));
    }

    pub(super) fn ready(&mut self, now: Instant, recursive: bool) -> Vec<Change> {
        self.recent_children
            .retain(|_, t| now.saturating_duration_since(*t) < DEDUP);
        if self.waiting.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Some((at, item)) = self.waiting.front() {
            if recursive && item.kind == ChangeType::Changed {
                if self
                    .recent_children
                    .contains_key(&crate::files::path_key(&item.path))
                {
                    self.waiting.pop_front();
                    continue;
                }
                // Give the next watcher tick a chance to deliver a related
                // child. Keep the ordering of all later changes in this rule.
                if now.saturating_duration_since(*at) < PUMP && self.waiting.len() < MAX_RAW * 2 {
                    break;
                }
            }
            if let Some((_, item)) = self.waiting.pop_front() {
                out.push(item);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChangeType::*;
    use std::path::PathBuf;
    fn event(kind: ChangeType, path: &str) -> Change {
        Change::new(kind, PathBuf::from(path), None)
    }
    #[test]
    fn internal_copy_becomes_one_creation_without_parent_even_across_ticks() {
        let mut a = Activity::default();
        let now = Instant::now();
        let temp = r"D:\示例\收件箱\.fileskiff-fedcba9876543210fedcba9876543210.partial";
        let parent = r"D:\示例\收件箱";
        let file = r"D:\示例\收件箱\示例应用.lnk";
        for kind in [Created, Changed] {
            a.push(event(kind, temp), now, true);
        }
        assert!(a.ready(now + DEDUP, true).is_empty());
        let t = now + DEDUP + DEDUP;
        a.push(event(Changed, parent), t, true);
        assert!(a.ready(t, true).is_empty());
        a.push(
            Change::new(Renamed, file.into(), Some(temp.into())),
            t + PUMP,
            true,
        );
        let out = a.ready(t + PUMP, true);
        assert_eq!(out.len(), 1);
        assert!(out[0].kind == Created && out[0].old.is_none());
        assert_eq!(out[0].path, Path::new(file));
        a.push(event(Changed, parent), t + PUMP + PUMP, true);
        assert!(a.ready(t + PUMP + PUMP, true).is_empty());
    }
    #[test]
    fn preserve_explicit_folder_events_and_unrelated_or_standalone_changes() {
        let now = Instant::now();
        let mut a = Activity::default();
        for kind in [Created, Renamed, Deleted] {
            a.push(event(kind, r"D:\Work"), now, true);
        }
        a.push(event(Deleted, r"D:\work\file.txt"), now, true);
        a.push(event(Changed, r"D:\Work"), now, true);
        a.push(event(Changed, r"D:\Work2"), now, true);
        let out = a.ready(now + PUMP, true);
        assert_eq!(out.len(), 5);
        assert_eq!(out.last().unwrap().path, Path::new(r"D:\Work2"));
        let later = now + DEDUP + PUMP;
        a.push(event(Changed, r"D:\Work"), later, true);
        assert_eq!(a.ready(later + PUMP, true).len(), 1);
        a.push(event(Created, r"D:\test.partial"), later, false);
        a.push(event(Created, r"D:\.fileskiff-real.partial"), later, false);
        assert_eq!(a.ready(later, false).len(), 2);
    }
    #[test]
    fn both_parents_of_a_move_are_quiet_and_cancelled_copy_has_no_activity() {
        let now = Instant::now();
        let mut a = Activity::default();
        let temp = r"D:\a\.fileskiff-0123456789abcdef0123456789abcdef.partial";
        for kind in [Created, Changed, Deleted] {
            a.push(event(kind, temp), now, true);
        }
        a.push(event(Changed, r"D:\a"), now, true);
        a.push(
            Change::new(Renamed, r"D:\b\new".into(), Some(r"D:\a\old".into())),
            now,
            true,
        );
        a.push(event(Changed, r"D:\b"), now, true);
        let out = a.ready(now + PUMP, true);
        assert_eq!(out.len(), 1);
        assert!(out[0].kind == Renamed);
    }
}
