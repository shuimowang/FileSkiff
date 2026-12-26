//! Literal folder filtering. The data set owns names; at most one query is
//! retained. A narrower query cannot introduce rows previously filtered out.
use super::data::Row;

#[derive(Default)]
pub(super) struct Filter {
    generation: Option<u64>,
    needle: String,
}
impl Filter {
    // Returns true when we kept the view order, including an explicit
    // descending or type sort. A fresh listing always rebuilds the view.
    pub(super) fn apply(
        &mut self,
        generation: Option<u64>,
        rows: &[Row],
        shown: &mut Vec<usize>,
        query: &str,
    ) -> bool {
        let q = query.trim().to_lowercase();
        let narrower = generation.is_some()
            && self.generation == generation
            && !self.needle.is_empty()
            && q.contains(&self.needle);
        self.generation = generation;
        if narrower && q == self.needle {
            return true;
        }
        self.needle = q;
        let test = Matcher::new(&self.needle);
        if narrower {
            shown.retain(|&i| test.matches(&rows[i].name));
            return true;
        }
        shown.clear();
        if shown.capacity() > rows.len().saturating_mul(4).max(8192) {
            shown.shrink_to(rows.len());
        }
        if self.needle.is_empty() {
            shown.extend(0..rows.len());
        } else {
            shown.extend(
                rows.iter()
                    .enumerate()
                    .filter_map(|(i, row)| test.matches(&row.name).then_some(i)),
            );
        }
        false
    }
}

// Names arrive in directory-first natural order. Keep that grouping in both
// directions, as the type, date and size columns do.
pub(super) fn descending(rows: &[Row], shown: &mut [usize]) {
    let n = shown.partition_point(|&i| rows[i].dir);
    shown[..n].reverse();
    shown[n..].reverse();
}

struct Matcher<'a> {
    needle: &'a str,
    literal: bool,
    ascii: bool,
}
impl<'a> Matcher<'a> {
    fn new(needle: &'a str) -> Self {
        // Common Han characters, numbers and ASCII punctuation are unchanged
        // by lowercase conversion. Keep full Unicode handling for other terms.
        let literal = needle.chars().all(|c| {
            (c.is_ascii() && !c.is_ascii_alphabetic()) || ('\u{3400}'..='\u{9fff}').contains(&c)
        });
        Self {
            needle,
            literal,
            ascii: needle.is_ascii(),
        }
    }
    fn matches(&self, name: &str) -> bool {
        if self.literal {
            return name.contains(self.needle);
        }
        if name.is_ascii() {
            if !self.ascii {
                return false;
            }
            return name
                .as_bytes()
                .windows(self.needle.len())
                .any(|v| v.eq_ignore_ascii_case(self.needle.as_bytes()));
        }
        name.contains(self.needle) || name.to_lowercase().contains(self.needle)
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, Row, descending};
    #[test]
    fn narrowing_and_replacing_follow_unicode_literal_rules() {
        let rows = [
            "项目-01.docx",
            "aBc",
            "ABC REPORT",
            "报表2025.xls",
            "abc 中文",
            "a b C",
            "aBc.HTML",
            "ＡＢＣ",
            "İstanbul",
            "Straße",
            "résumé.txt",
            "ΟΣ",
            "ΣοΣ",
            "AKb",
            "😀.PNG",
            "资料2026-02-01",
            "a*?.txt",
            "☕️",
            "한글과英語",
        ]
        .map(|n| Row::folder(n.into()));
        let mut shown = vec![];
        let mut filter = Filter::default();
        for q in [
            "",
            "a",
            "aB",
            "ABC",
            " ABC ",
            "abc r",
            "a",
            "B",
            "ab",
            "c",
            "中文",
            "abc 中",
            "项目",
            "项目-",
            "01",
            "02",
            "二",
            "二季度",
            "I",
            "İ",
            "i",
            "i̇",
            "strasse",
            "straße",
            "é",
            "Σ",
            "Σο",
            "σ",
            "ς",
            "k",
            "K",
            "😀",
            "*.",
            "?",
            "☕",
            "한글",
            "",
        ] {
            filter.apply(Some(7), &rows, &mut shown, q);
            let folded = q.trim().to_lowercase();
            let expected = (0..rows.len())
                .filter(|&i| rows[i].name.to_lowercase().contains(&folded))
                .collect::<Vec<_>>();
            assert_eq!(shown, expected, "{q}");
        }
    }
    #[test]
    fn narrowed_results_keep_sort_order_but_not_stale_row_numbers() {
        let mut rows = [
            "folder 1",
            "folder 2",
            "folder 10",
            "file 1",
            "file 2",
            "file 10",
        ]
        .map(|s| Row::folder(s.into()));
        for r in &mut rows[3..] {
            r.dir = false;
        }
        let mut f = Filter::default();
        let mut shown = vec![];
        assert!(!f.apply(Some(1), &rows, &mut shown, "f"));
        descending(&rows, &mut shown);
        assert_eq!(shown, [2, 1, 0, 5, 4, 3]);
        assert!(f.apply(Some(1), &rows, &mut shown, "fi"));
        assert_eq!(shown, [5, 4, 3]);
        rows[0].name = "file 1".into();
        assert!(!f.apply(Some(2), &rows[..1], &mut shown, "file"));
        assert_eq!(shown, [0]);
        assert!(!f.apply(None, &rows, &mut shown, "file"));
        assert!(!f.apply(None, &rows[3..], &mut shown, "file 1"));
        assert_eq!(shown, [0, 2]);
    }
}
