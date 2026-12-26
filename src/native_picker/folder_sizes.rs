//! Folder sizes are snapshots. They never mutate the directory rows or
//! file-operation payloads, and never participate in navigation readiness.
pub(crate) mod cache;
mod walk;
mod worker;

use super::{Browser, Mode, Row, Sort, data, view};
use crate::i18n::t;
use gpui::Context;
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use worker::{Plan, Reply, Service};

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::{Reading, Row, State};

    #[test]
    fn unknown_is_distinct_from_empty_and_partial() {
        let mut sizes = State::default();
        let rows = vec![
            Row::folder("empty".into()),
            Row::folder("locked".into()),
            Row::folder("partial".into()),
            Row::folder("ready".into()),
        ];
        sizes
            .values
            .insert(0, Reading::Complete { bytes: 0, at: 12 });
        sizes.values.insert(1, Reading::Unavailable);
        sizes.values.insert(2, Reading::Partial(77));
        sizes
            .values
            .insert(3, Reading::Complete { bytes: 989, at: 12 });
        assert_eq!(sizes.reading(0).label(), "0 B");
        assert_eq!(sizes.reading(1).label(), "—");
        assert_eq!(sizes.reading(2).label(), "≥ 77 B");
        let mut shown = [0, 1, 2, 3];
        sizes.order(&mut shown, &rows, true);
        assert_eq!(shown, [3, 2, 0, 1]);
        sizes.order(&mut shown, &rows, false);
        assert_eq!(shown, [0, 2, 3, 1]);
    }
    #[test]
    fn old_view_cannot_publish_into_a_reused_row() {
        let mut sizes = State::default();
        let (out, rx) = async_channel::unbounded();
        sizes.out = Some(out);
        sizes
            .values
            .insert(3, Reading::Complete { bytes: 300, at: 42 });
        sizes.reset(true);
        assert!(rx.is_closed());
        assert_eq!(sizes.reading(3), Reading::Running(0));
        assert!(sizes.force);
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Reading {
    Running(u64),
    Complete { bytes: u64, at: u64 },
    Partial(u64),
    Unavailable,
}
impl Reading {
    fn settled(self) -> bool {
        !matches!(self, Self::Running(_))
    }
    fn bytes(self) -> Option<u64> {
        match self {
            Self::Complete { bytes, .. } | Self::Partial(bytes) => Some(bytes),
            _ => None,
        }
    }
    pub fn label(self) -> String {
        match self {
            Self::Running(0) => "…".into(),
            Self::Running(n) => format!("{}…", view::bytes(n)),
            Self::Complete { bytes, .. } => view::bytes(bytes),
            Self::Partial(0) | Self::Unavailable => "—".into(),
            Self::Partial(n) => format!("≥ {}", view::bytes(n)),
        }
    }
    pub fn note(self, cx: &gpui::App) -> String {
        let shortcut = super::keys::label(cx, super::keys::Scope::Main, "F5");
        let refresh = if shortcut.is_empty() {
            t("刷新", "Refresh")
        } else {
            &shortcut
        };
        match self {
            Self::Complete { at, .. } => {
                let when = data::modified(i64::try_from(at).ok().and_then(|s| s.checked_mul(1000)));
                format!(
                    "{} {} · {}",
                    t("统计于", "Measured"),
                    when,
                    t("F5 重新统计", "F5 to recalculate").replace("F5", refresh)
                )
            }
            Self::Running(_) => t(
                "正在后台统计文件夹大小…",
                "Calculating folder size in the background…",
            )
            .into(),
            Self::Partial(_) => t(
                "部分项目无法统计，显示已统计的大小。",
                "Some items were skipped. Only the measured size is shown.",
            )
            .into(),
            Self::Unavailable => t(
                "暂时无法统计此文件夹，按 F5 重试。",
                "Folder size unavailable. Press F5 to retry.",
            )
            .replace("F5", refresh),
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    // The channel belongs to one immutable directory listing. Closing it
    // invalidates all old replies, even when both pages contain the same name.
    out: Option<async_channel::Sender<Reply>>,
    values: HashMap<usize, Reading>,
    requested: Vec<usize>,
    more: VecDeque<usize>,
    force: bool,
    manual_refresh: bool,
    order_pending: bool,
    viewport: Option<std::ops::Range<usize>>,
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(out) = self.out.take() {
            out.close();
        }
    }
}
impl State {
    pub fn reset(&mut self, force: bool) {
        *self = Self::default();
        self.force = force;
    }
    pub fn suspend(&mut self) {
        self.viewport = None;
        if let Some(out) = self.out.take() {
            out.close();
        }
        self.requested.clear();
        self.order_pending = false;
    }
    pub fn reading(&self, index: usize) -> Reading {
        self.values
            .get(&index)
            .copied()
            .unwrap_or(Reading::Running(0))
    }
    pub fn prepare(&mut self, shown: &[usize], rows: &[Row], sort: bool) {
        self.more.clear();
        if sort {
            self.more.extend(
                shown
                    .iter()
                    .copied()
                    .filter(|i| rows[*i].dir && !self.values.get(i).is_some_and(|v| v.settled())),
            );
        }
    }
    pub fn order(&self, shown: &mut [usize], rows: &[Row], desc: bool) {
        // Unknown folders remain below measured folders in both directions.
        // Index is the original, naturally sorted filename tie-breaker.
        shown.sort_by_cached_key(|&i| {
            let row = &rows[i];
            let n = if row.dir {
                self.reading(i).bytes()
            } else {
                Some(row.bytes)
            };
            (
                !row.dir,
                n.is_none(),
                if desc {
                    u64::MAX - n.unwrap_or_default()
                } else {
                    n.unwrap_or_default()
                },
                i,
            )
        });
    }
}

impl Browser {
    pub(super) fn measure_folders(&self) -> bool {
        self.session.mode == Mode::Browse
            && !self.is_shelf_panel()
            && matches!(self.source.as_str(), "" | "downloads")
    }
    pub(super) fn folder_reading(&self, index: usize) -> Option<Reading> {
        (self.measure_folders() && self.rows.get(index).is_some_and(|r| r.dir))
            .then(|| self.sizes.reading(index))
    }
    pub(super) fn manual_refresh(&mut self, w: &mut gpui::Window, cx: &mut Context<Self>) {
        self.address.clear();
        if self.session.mode != Mode::Browse {
            // Keep the picker's file name, scroll position and type filter.
            if !self.source.is_empty() {
                self.reload(w, cx);
            } else {
                self.invalidate_content(None, cx);
                self.refresh_preserving(w, cx);
            }
            return;
        }
        // Carry the refresh across re-enumeration. Clearing it immediately
        // would lose F5 when a second item also changed in this directory.
        self.sizes.manual_refresh = self.measure_folders();
        self.invalidate_content(None, cx);
        self.refresh_preserving(w, cx);
    }
    pub(super) fn reset_listing_sizes(&mut self, changed: bool) {
        let force = self.sizes.manual_refresh;
        if force || changed {
            self.sizes.reset(force);
            if !changed {
                self.sizes.prepare(
                    &self.shown,
                    &self.rows,
                    self.sort == Sort::Size && self.measure_folders(),
                );
            }
        }
    }
    pub(super) fn selection_size(&self) -> String {
        let mut sum = 0u64;
        let mut known = true;
        let mut pending = false;
        for &i in &self.selected {
            let Some(row) = self.rows.get(i) else {
                continue;
            };
            let bytes = if row.dir {
                match self.folder_reading(i) {
                    Some(Reading::Complete { bytes, .. }) => bytes,
                    Some(Reading::Partial(n)) => {
                        known = false;
                        n
                    }
                    Some(Reading::Running(_)) => {
                        pending = true;
                        known = false;
                        0
                    }
                    _ => {
                        known = false;
                        0
                    }
                }
            } else {
                row.bytes
            };
            sum = sum.saturating_add(bytes);
        }
        if known {
            view::bytes(sum)
        } else if sum != 0 {
            format!("≥ {}", view::bytes(sum))
        } else if pending {
            "…".into()
        } else {
            String::new()
        }
    }
    // GPUI asks for a single row when measuring the list, then requests
    // the viewport. Only the last range is an instruction to scan.
    pub(super) fn size_viewport(
        &mut self,
        range: std::ops::Range<usize>,
        w: &gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.sizes.viewport.replace(range).is_none() {
            cx.defer_in(w, |s, _, cx| {
                if let Some(visible) = s.sizes.viewport.take() {
                    s.schedule_sizes(visible, cx)
                }
            });
        }
    }
    /// Called with the visible range supplied by GPUI's virtualized list.
    pub(super) fn schedule_sizes(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        if !self.visible || self.busy || !self.measure_folders() {
            self.sizes.suspend();
            return;
        }
        let now = unix_now();
        let mut ids = Vec::with_capacity(range.len().min(96) + 8);
        let cursor = self.cursor.and_then(|pos| self.shown.get(pos)).copied();
        let selected = cursor.filter(|i| self.selected.contains(i));
        let visible = range
            .filter_map(|pos| self.shown.get(pos).copied())
            .take(96);
        // A small multi-selection gets a total even after scrolling. Ctrl+A
        // must not silently start enumerating every directory on a drive.
        let group = self
            .selected
            .iter()
            .copied()
            .take(if self.selected.len() <= 32 { 32 } else { 0 });
        for i in selected.into_iter().chain(visible).chain(group) {
            if !self.rows[i].dir || ids.contains(&i) {
                continue;
            }
            if let Reading::Complete { at, .. } = self.sizes.reading(i)
                && (at > now || now - at >= 600)
            {
                self.sizes.values.remove(&i);
            }
            if !self.sizes.reading(i).settled() {
                ids.push(i);
            }
        }
        if self.sort == Sort::Size {
            // Size sort also requests off-screen folders, in bounded batches.
            while self
                .sizes
                .more
                .front()
                .is_some_and(|i| self.sizes.reading(*i).settled())
            {
                self.sizes.more.pop_front();
            }
            for i in self.sizes.more.iter().take(64) {
                if !self.sizes.reading(*i).settled() && !ids.contains(i) {
                    ids.push(*i)
                }
            }
        }
        if ids == self.sizes.requested {
            return;
        }
        if ids.is_empty() {
            self.sizes.requested.clear();
            if let Some(out) = &self.sizes.out {
                let _ = cx.global::<Service>().send(Plan {
                    rows: vec![],
                    out: out.clone(),
                    force: false,
                });
            }
            return;
        }
        if cx.try_global::<Service>().is_none() {
            cx.set_global(Service::start(self.session.storage.clone()));
        }
        let rows = ids
            .iter()
            .filter_map(|&i| {
                let path = &self.rows[i].path;
                if data::in_scope(path, &self.session.roots) && Path::new(path).parent().is_some() {
                    Some((i, path.clone()))
                } else {
                    self.sizes.values.insert(i, Reading::Unavailable);
                    None
                }
            })
            .collect();
        self.sizes.requested = ids;
        if self.sizes.out.is_none() {
            let (out, rx) = async_channel::unbounded::<Reply>();
            self.sizes.out = Some(out);
            cx.spawn(async move |this, cx| {
                while let Ok(first) = rx.recv().await {
                    cx.background_executor()
                        .timer(Duration::from_millis(55))
                        .await;
                    if rx.is_closed() {
                        break;
                    }
                    if this
                        .update(cx, |s, cx| {
                            let mut completed = false;
                            for reply in std::iter::once(first)
                                .chain(std::iter::from_fn(|| rx.try_recv().ok()))
                            {
                                completed |= reply.value.settled();
                                s.sizes.values.insert(reply.index, reply.value);
                            }
                            if completed && s.sort == Sort::Size {
                                s.defer_size_order(cx);
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let out = self.sizes.out.as_ref().unwrap().clone();
        if !cx.global::<Service>().send(Plan {
            rows,
            out,
            force: self.sizes.force,
        }) {
            for &i in &self.sizes.requested {
                self.sizes.values.insert(i, Reading::Unavailable);
            }
        }
    }

    fn defer_size_order(&mut self, cx: &mut Context<Self>) {
        if self.sizes.order_pending {
            return;
        }
        self.sizes.order_pending = true;
        let Some(token) = self.sizes.out.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                if token.is_closed() {
                    return;
                }
                let wait = this
                    .update(cx, |b, cx| {
                        if b.sort != Sort::Size || !b.visible {
                            b.sizes.order_pending = false;
                            return false;
                        }
                        if !b.ready_for_refresh() {
                            return true;
                        }
                        b.sizes.order_pending = false;
                        let selected = b.cursor.and_then(|n| b.shown.get(n)).copied();
                        let anchor = b.anchor.and_then(|n| b.shown.get(n)).copied();
                        let focus = b.focus_only.and_then(|n| b.shown.get(n)).copied();
                        let dirs = b.shown.partition_point(|i| b.rows[*i].dir);
                        b.sizes.order(&mut b.shown[..dirs], &b.rows, b.reverse);
                        let locate = |i| b.shown.iter().position(|idx| *idx == i);
                        b.cursor = selected.and_then(locate);
                        b.anchor = anchor.and_then(locate);
                        b.focus_only = focus.and_then(locate);
                        cx.notify();
                        false
                    })
                    .unwrap_or(false);
                if !wait {
                    return;
                }
            }
        })
        .detach();
    }
}
