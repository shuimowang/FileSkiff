//! Bounded text as a single immutable buffer. Store byte offsets rather than a
//! String per row. Soft wrapping, search and copying all use the same source.
use super::*;
use crate::native_picker::row_metrics::RowMetrics;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod view;
const DEFAULT_COLUMNS: usize = 96;
const MAX_HITS: usize = 10000;
const ROW_HEIGHT: f32 = 26.;

#[derive(Clone)]
pub(super) struct Document {
    raw: Arc<str>,
    lines: Arc<Vec<u32>>,
    first: Arc<Vec<u32>>,
    width_bound: usize,
}

fn index_at(starts: &[u32], byte: usize) -> usize {
    starts
        .partition_point(|&b| b as usize <= byte)
        .saturating_sub(1)
}

impl std::ops::Deref for Document {
    type Target = str;
    fn deref(&self) -> &str {
        &self.raw
    }
}
impl Document {
    pub(super) fn new(raw: &str) -> Self {
        let bytes = raw.as_bytes();
        let mut starts = Vec::new();
        let mut width_bound = 0;
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            starts.push(i as u32);
            let mut tabs = 0;
            while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                tabs += usize::from(bytes[i] == b'\t');
                i += 1;
            }
            width_bound = width_bound.max(i - start + 3 * tabs);
            if i < bytes.len() {
                i += 1;
                if bytes[i - 1] == b'\r' && bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
            }
        }
        let mut result = Self {
            raw: Arc::from(raw),
            lines: Arc::new(starts),
            first: Default::default(),
            width_bound,
        };
        result.first = result.wrap(DEFAULT_COLUMNS);
        result
    }

    pub(super) fn len_lines(&self) -> usize {
        self.lines.len()
    }
    fn end(&self, starts: &[u32], i: usize) -> usize {
        starts.get(i + 1).map_or(self.raw.len(), |&n| n as usize)
    }
    fn slice(&self, starts: &[u32], i: usize) -> Option<Range<usize>> {
        let a = *starts.get(i)? as usize;
        let b = self.end(starts, i);
        let s = self.raw.get(a..b)?.trim_end_matches(['\r', '\n']);
        Some(a..a + s.len())
    }
    fn selected(&self, first: usize, last: usize) -> Option<&str> {
        let a = self.slice(&self.lines, first.min(last))?;
        let b = self.slice(&self.lines, first.max(last))?;
        self.raw.get(a.start..b.end)
    }
    fn wrap(&self, cols: usize) -> Arc<Vec<u32>> {
        if self.width_bound <= cols {
            return self.lines.clone();
        }
        let mut rows = Vec::with_capacity(self.lines.len());
        for (index, &start) in self.lines.iter().enumerate() {
            rows.push(start);
            let end = self.end(&self.lines, index);
            let line = self.raw[start as usize..end].trim_end_matches(['\r', '\n']);
            if !line.as_bytes().contains(&b'\t') {
                if line.len() <= cols {
                    continue;
                }
                if line.is_ascii() {
                    rows.extend((cols..line.len()).step_by(cols).map(|i| start + i as u32));
                    continue;
                }
            }
            let mut col = 0;
            for (offset, glyph) in line.grapheme_indices(true) {
                let w = if glyph == "\t" {
                    4
                } else {
                    glyph.width().max(1)
                };
                if col > 0 && col + w > cols {
                    rows.push(start + offset as u32);
                    col = 0;
                }
                col += w;
            }
        }
        Arc::new(rows)
    }

    fn find(&self, needle: &str) -> Result<(Vec<Range<usize>>, bool), String> {
        if needle.is_empty() {
            return Ok((Vec::new(), false));
        }
        let invalid = || {
            t(
                "查找内容过长，请缩短后重试。",
                "Search text is too long. Try a shorter phrase.",
            )
            .to_string()
        };
        if needle.chars().nth(512).is_some() {
            return Err(invalid());
        }
        // Literal matching. Unicode case folding must not change the byte offsets
        // used by the GUI to highlight characters from the original document.
        let pattern = regex::RegexBuilder::new(&regex::escape(needle))
            .case_insensitive(true)
            .size_limit(2 << 20)
            .build()
            .map_err(|_| invalid())?;
        let mut hits = Vec::new();
        for found in pattern.find_iter(&self.raw) {
            if hits.len() == MAX_HITS {
                return Ok((hits, true));
            }
            hits.push(found.range());
        }
        Ok((hits, false))
    }
}

#[derive(Default)]
pub(super) struct Selection {
    wraps: Option<Arc<Vec<u32>>>,
    columns: usize,
    hits: Vec<Range<usize>>,
    anchor: Option<usize>,
    lead: Option<usize>,
    pub(super) limited: bool,
    pub(super) error: Option<String>,
}
impl Selection {
    fn rows<'a>(&'a self, doc: &'a Document) -> &'a [u32] {
        self.wraps.as_deref().unwrap_or(&doc.first)
    }
    pub(super) fn clear_find(&mut self) {
        self.hits.clear();
        self.limited = false;
        self.error = None;
    }
    pub(super) fn reset_selected(&mut self) -> bool {
        self.anchor = None;
        self.lead.take().is_some()
    }
    pub(super) fn count(&self, doc: &Document) -> usize {
        self.rows(doc).len()
    }
    pub(super) fn line(&self) -> Option<usize> {
        self.lead
    }
    pub(super) fn selected<'a>(&self, doc: &'a Document) -> Option<&'a str> {
        doc.selected(self.anchor?, self.lead?)
    }
    fn extend(&mut self, line: usize, shift: bool) {
        if !shift || self.anchor.is_none() {
            self.anchor = Some(line);
        }
        self.lead = Some(line);
    }
    pub(super) fn index_of(&self, doc: &Document, byte: usize) -> usize {
        index_at(self.rows(doc), byte)
    }
}

impl Page {
    pub(super) fn has_lines(&self) -> bool {
        !self.lines.is_empty() || self.text.as_ref().is_some_and(|d| d.len_lines() != 0)
    }
}

impl Inspector {
    pub(super) fn line_at_top(&self) -> usize {
        let (Some(doc), Some(r)) = (&self.page.text, &self.full) else {
            return 0;
        };
        let rows = r.plain.rows(doc);
        let first = RowMetrics::measure(&r.lines, rows.len(), ROW_HEIGHT).first;
        rows.get(first)
            .map_or(0, |&byte| index_at(&doc.lines, byte as usize))
    }
    pub(super) fn line_number(&self) -> usize {
        let Some(r) = &self.full else { return 0 };
        if let Some(lead) = r.plain.line() {
            return lead;
        }
        if let Some(hit) = r.plain.hits.get(r.current)
            && let Some(doc) = &self.page.text
        {
            return index_at(&doc.lines, hit.start);
        }
        self.line_at_top()
    }
    pub(super) fn plain_key(&mut self, key: &str, mods: Modifiers, cx: &mut Context<Self>) -> bool {
        if mods.platform || mods.alt {
            return false;
        }
        let (Some(doc), Some(r)) = (&self.page.text, &self.full) else {
            return false;
        };
        let Some(last) = doc.len_lines().checked_sub(1) else {
            return false;
        };
        let current = self.line_number().min(last);
        let base = r.plain.line().unwrap_or(current);
        let target = match (key, mods.control, mods.shift) {
            ("home", true, false) => 0,
            ("end", true, false) => last,
            ("up", false, true) => base.saturating_sub(1),
            ("down", false, true) => (base + 1).min(last),
            _ => return false,
        };
        if !mods.shift {
            self.seek_line(target, cx);
            return true;
        }
        let r = self.full.as_mut().unwrap();
        if r.plain.line().is_none() {
            r.plain.extend(base, false);
        }
        r.plain.extend(target, true);
        r.lines.scroll_to_item(
            r.plain.index_of(doc, doc.lines[target] as usize),
            ScrollStrategy::Nearest,
        );
        self.copied = false;
        cx.notify();
        true
    }
    pub(super) fn seek_line(&mut self, index: usize, cx: &mut Context<Self>) {
        if let (Some(doc), Some(r)) = (&self.page.text, &mut self.full)
            && let Some(&start) = doc.lines.get(index)
        {
            r.plain.extend(index, false);
            r.lines.scroll_to_item_strict(
                r.plain.index_of(doc, start as usize),
                ScrollStrategy::Center,
            );
            self.copied = false;
            cx.notify();
        }
    }
    pub(super) fn reflow(&mut self, w: &Window, cx: &mut Context<Self>) {
        let (Some(doc), Some(reader)) = (&self.page.text, &mut self.full) else {
            return;
        };
        let width = f32::from(reader.lines.0.borrow().base_handle.bounds().size.width);
        let width = if width > 0. {
            width
        } else {
            f32::from(w.viewport_size().width) - 110.
        };
        let cols = (((width - 96.) / 7.85).floor() as usize).clamp(20, 360);
        if reader.plain.columns == cols {
            return;
        }
        reader.plain.columns = cols;
        if doc.width_bound <= cols
            && reader.plain.wraps.is_none()
            && doc.width_bound <= DEFAULT_COLUMNS
        {
            return;
        }
        let doc = doc.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(95))
                .await;
            let still_current = |s: &Inspector| {
                s.full.as_ref().is_some_and(|r| r.plain.columns == cols)
                    && s.page
                        .text
                        .as_ref()
                        .is_some_and(|v| Arc::ptr_eq(&v.raw, &doc.raw))
            };
            if !this.read_with(cx, |s, _| still_current(s)).unwrap_or(false) {
                return;
            }
            let model = doc.clone();
            let rows = cx.background_spawn(async move { model.wrap(cols) }).await;
            let _ = this.update(cx, |s, cx| {
                if !still_current(s) {
                    return;
                }
                let Some(reader) = &mut s.full else {
                    return;
                };
                let first =
                    RowMetrics::measure(&reader.lines, reader.plain.count(&doc), ROW_HEIGHT).first;
                let byte = reader.plain.rows(&doc).get(first).copied().unwrap_or(0) as usize;
                let (anchor, align) = if let Some(hit) = reader.plain.hits.get(reader.current) {
                    (hit.start, ScrollStrategy::Center)
                } else if let Some(index) = reader.plain.line() {
                    (doc.lines[index] as usize, ScrollStrategy::Center)
                } else {
                    (byte, ScrollStrategy::Top)
                };
                reader.plain.wraps = Some(rows);
                reader
                    .lines
                    .scroll_to_item_strict(reader.plain.index_of(&doc, anchor), align);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn search_plain(&mut self, term: String, cx: &mut Context<Self>) {
        let (Some(doc), Some(r)) = (&self.page.text, &mut self.full) else {
            return;
        };
        r.plain.clear_find();
        r.plain.reset_selected();
        self.copied = false;
        cx.notify();
        if term.is_empty() {
            return;
        }
        let model = doc.clone();
        let revision = r.query_rev;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(110))
                .await;
            let valid = |s: &Inspector| {
                s.full.as_ref().is_some_and(|r| r.query_rev == revision)
                    && s.page
                        .text
                        .as_ref()
                        .is_some_and(|d| Arc::ptr_eq(&d.raw, &model.raw))
            };
            if !this.read_with(cx, |s, _| valid(s)).unwrap_or(false) {
                return;
            }
            let source = model.clone();
            let outcome = cx.background_spawn(async move { source.find(&term) }).await;
            let _ = this.update(cx, |s, cx| {
                if !valid(s) {
                    return;
                }
                let Some(r) = &mut s.full else {
                    return;
                };
                match outcome {
                    Ok((hits, limited)) => {
                        r.matches = hits.iter().map(|hit| hit.start).collect();
                        r.plain.hits = hits;
                        r.plain.limited = limited;
                        r.current = 0;
                        if let Some(&at) = r.matches.first() {
                            r.lines.scroll_to_item_strict(
                                r.plain.index_of(&model, at),
                                ScrollStrategy::Center,
                            );
                        }
                    }
                    Err(e) => r.plain.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Document, MAX_HITS, Selection, index_at};
    #[test]
    fn offsets_preserve_mixed_endings_and_blank_lines() {
        let doc = Document::new("a\r\n\r\n海岛\rtest\n");
        assert_eq!(doc.len_lines(), 4);
        assert_eq!(doc.selected(2, 0), Some("a\r\n\r\n海岛"));
        assert_eq!(doc.selected(1, 1), Some(""));
        assert_eq!(doc.selected(2, 3), Some("海岛\rtest"));
        let mut state = Selection::default();
        state.extend(3, false);
        state.extend(1, true);
        assert_eq!(state.selected(&doc), Some("\r\n海岛\rtest"));
        assert!(state.reset_selected());
        assert_eq!(state.selected(&doc), None);
        assert_eq!(Document::new("").len_lines(), 0);
    }
    #[test]
    fn long_line_and_late_hits_remain_searchable_across_visual_folds() {
        let log = format!(
            "{}My.Term 🚢\r\n{}z my.term then MY.TERM",
            "abc".repeat(700),
            "entry\n".repeat(19000)
        );
        let doc = Document::new(&log);
        let rows = doc.wrap(21);
        let (hits, capped) = doc.find("my.term").unwrap();
        assert!(!capped);
        assert_eq!(hits.len(), 3);
        assert_eq!(&doc[hits[0].clone()], "My.Term");
        assert_eq!(index_at(&doc.lines, hits[2].start), 19001);
        assert!(index_at(&rows, hits[2].start) > 19001);
        assert!(doc.find("my.*").unwrap().0.is_empty());
        assert_eq!(doc.selected(0, 0), log.lines().next());
    }
    #[test]
    fn unicode_boundaries_and_bounded_duplicate_results() {
        let doc = Document::new("👩‍💻e\u{301}🌊\t航行");
        let parts = doc.wrap(2);
        let values = parts
            .iter()
            .enumerate()
            .map(|(i, _)| &doc[doc.slice(&parts, i).unwrap()])
            .collect::<Vec<_>>();
        assert_eq!(values, ["👩‍💻", "e\u{301}", "🌊", "\t", "航", "行"]);
        let text = Document::new(&"A A ".repeat(MAX_HITS));
        let (all, more) = text.find("a").unwrap();
        assert_eq!(all.len(), MAX_HITS);
        assert!(more);
        assert!(text.find(&"A".repeat(513)).is_err());
    }
}
