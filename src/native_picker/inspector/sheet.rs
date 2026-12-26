//! Read-only, address-aware worksheet batches. Keep the worker's original
//! coordinates even when hidden rows and columns are omitted.
use super::*;
use crate::archive::Activity;
use std::collections::HashMap;
mod view;

const BLOCK: usize = 200;
const WIDTH: usize = 128;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Cell {
    row: usize,
    col: usize,
}
impl Cell {
    fn label(self) -> String {
        format!("{}{}", column_name(self.col), self.row + 1)
    }
    fn from_string(value: &str) -> Option<Self> {
        let raw = value.trim().as_bytes();
        let pos = raw.iter().position(|b| b.is_ascii_digit())?;
        if pos == 0 || pos > 3 {
            return None;
        }
        let mut col = 0;
        for c in raw[..pos].iter().copied() {
            if !c.is_ascii_alphabetic() {
                return None;
            }
            col = col * 26 + usize::from(c.to_ascii_uppercase() - b'A' + 1);
        }
        let row = std::str::from_utf8(&raw[pos..])
            .ok()?
            .parse::<usize>()
            .ok()?;
        if !(1..=WIDTH).contains(&col) || !(1..=1048576).contains(&row) {
            return None;
        }
        Some(Self {
            row: row - 1,
            col: col - 1,
        })
    }
    fn inside(self, a: Self, b: Self) -> bool {
        (a.row.min(b.row)..=a.row.max(b.row)).contains(&self.row)
            && (a.col.min(b.col)..=a.col.max(b.col)).contains(&self.col)
    }
}

fn column_name(mut n: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s
}

struct Format {
    bold: bool,
    number: bool,
    formula: Option<String>,
}
#[derive(Default)]
pub(super) struct Grid {
    rows: Vec<usize>,
    cols: Vec<usize>,
    start: usize,
    end: usize,
    total: usize,
    styles: HashMap<Cell, Format>,
}
impl Grid {
    fn index(&self, cell: Cell) -> Option<(usize, usize)> {
        Some((
            self.rows.binary_search(&cell.row).ok()?,
            self.cols.binary_search(&cell.col).ok()?,
        ))
    }
    fn at(&self, row: usize, col: usize) -> Option<Cell> {
        Some(Cell {
            row: *self.rows.get(row)?,
            col: *self.cols.get(col)?,
        })
    }
    fn cell_text<'a>(&self, lines: &'a [Line], c: Cell) -> Option<&'a str> {
        let (y, x) = self.index(c)?;
        let Line::Cells(row) = lines.get(y)? else {
            return None;
        };
        row.get(x).map(String::as_str)
    }
    fn tsv(&self, lines: &[Line], a: Cell, b: Cell) -> Option<String> {
        let (y0, x0) = self.index(a)?;
        let (y1, x1) = self.index(b)?;
        let mut text = String::new();
        for y in y0.min(y1)..=y0.max(y1) {
            let Line::Cells(values) = lines.get(y)? else {
                return None;
            };
            if y > y0.min(y1) {
                text.push_str("\r\n");
            }
            for x in x0.min(x1)..=x0.max(x1) {
                if x > x0.min(x1) {
                    text.push('\t');
                }
                let part = values.get(x)?;
                if a != b && part.contains(['\r', '\n', '\t', '"']) {
                    text.push('"');
                    text.push_str(&part.replace('"', "\"\""));
                    text.push('"');
                } else {
                    text.push_str(part)
                }
            }
        }
        Some(text)
    }
}
impl Page {
    pub(super) fn read_sheet(&mut self, v: &Value, expanded: bool) {
        self.current = v["sheet"].as_u64().unwrap_or_default() as usize;
        self.sheet_stamp = v["officeStamp"].as_str().map(str::to_owned);
        self.total = values(&v["sheets"]).count();
        self.badge = limit(v["sheets"][self.current].as_str().unwrap_or_default(), 100);
        let get = |key: &str| v[key].as_u64().unwrap_or_default().min(1048576) as usize;
        let mut grid = Grid {
            start: get("start"),
            end: get("end"),
            total: get("rowCount"),
            ..Default::default()
        };
        let hidden: Vec<usize> = values(&v["hiddenColumns"])
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .collect();
        grid.cols = (0..get("columns").min(WIDTH))
            .filter(|n| !hidden.contains(n))
            .collect();
        let width = grid.cols.len();
        if !expanded {
            grid.cols.truncate(4);
            self.partial |= width > grid.cols.len() || values(&v["entries"]).count() > MAX_ROWS;
        } else {
            // More rows can be fetched. Only a decoder limit is truncation.
            self.partial = v["truncated"] == true;
        }
        for row in values(&v["entries"]).take(if expanded { BLOCK } else { MAX_ROWS }) {
            let Some(y) = row["row"].as_u64().map(|n| n as usize) else {
                continue;
            };
            if !(grid.start..grid.end).contains(&y) || grid.rows.last().is_some_and(|&n| n >= y) {
                continue;
            }
            grid.rows.push(y);
            let mut cells = vec![String::new(); grid.cols.len()];
            for item in values(&row["cells"]) {
                let Some(col) = item["col"].as_u64().map(|n| n as usize) else {
                    continue;
                };
                let Ok(x) = grid.cols.binary_search(&col) else {
                    continue;
                };
                let raw = item["text"].as_str().unwrap_or_default();
                cells[x] = if item["uncalculated"] == true && raw.is_empty() {
                    t("公式无缓存结果", "No cached formula result").into()
                } else {
                    limit(raw, if expanded { 4096 } else { 100 })
                };
                if expanded
                    && (item["bold"] == true
                        || item["numeric"] == true
                        || item["formula"].is_string())
                {
                    grid.styles.insert(
                        Cell { row: y, col },
                        Format {
                            bold: item["bold"] == true,
                            number: item["numeric"] == true,
                            formula: item["formula"].as_str().map(str::to_owned),
                        },
                    );
                }
            }
            self.lines.push(Line::Cells(cells));
        }
        if expanded {
            self.grid = Some(grid);
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    focus: Option<Cell>,
    anchor: Option<Cell>,
    job: Option<Arc<Activity>>,
    hits: Vec<Cell>,
    note: Option<String>,
    incomplete: bool,
    requested: Option<usize>,
}
impl State {
    pub(super) fn reset_job(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel();
        }
        self.requested = None;
    }
    pub(super) fn clear_find(&mut self) {
        self.reset_job();
        self.hits.clear();
        self.note = None;
        self.incomplete = false;
    }
    fn range(&self) -> Option<(Cell, Cell)> {
        let b = self.focus?;
        Some((self.anchor.unwrap_or(b), b))
    }
    pub(super) fn label(&self) -> Option<String> {
        self.focus.map(Cell::label)
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.reset_job();
    }
}

enum Read {
    Find(String),
    Rows(usize, Target),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Top,
    Exact(Cell),
    First(usize),
    Last(usize),
}
impl Target {
    fn resolve(self, grid: &Grid) -> Result<Option<Cell>, ()> {
        let cell = match self {
            Self::Top => return Ok(None),
            Self::Exact(c) => c,
            // An entirely hidden segment can still be browsed past with the row controls.
            Self::First(col) => {
                let Some(&row) = grid.rows.first() else {
                    return Ok(None);
                };
                Cell { row, col }
            }
            Self::Last(col) => {
                let Some(&row) = grid.rows.last() else {
                    return Ok(None);
                };
                Cell { row, col }
            }
        };
        grid.index(cell).ok_or(())?;
        Ok(Some(cell))
    }
}
enum Decoded {
    Rows(Box<Page>, Target),
    Matches(Vec<Cell>, bool),
}
impl Read {
    // A page can contain up to 25,600 cells. Finish constructing it off the UI thread.
    fn decode(self, value: Value, sheet: usize) -> Result<Decoded, String> {
        match self {
            Read::Find(_) if value["kind"] == "sheetMatches" => {
                let mut hits: Vec<Cell> = values(&value["entries"])
                    .take(500)
                    .filter_map(|hit| {
                        let row = usize::try_from(hit["row"].as_u64()?).ok()?;
                        let col = usize::try_from(hit["col"].as_u64()?).ok()?;
                        (row < 1048576 && col < WIDTH).then_some(Cell { row, col })
                    })
                    .collect();
                hits.sort_unstable_by_key(|c| (c.row, c.col));
                hits.dedup();
                Ok(Decoded::Matches(hits, value["limited"] == true))
            }
            Read::Rows(start, target)
                if value["kind"] == "sheet"
                    && value["start"].as_u64() == Some(start as u64)
                    && value["sheet"].as_u64() == Some(sheet as u64) =>
            {
                let page = Page::summarize_for(&value, true);
                if !page
                    .grid
                    .as_ref()
                    .is_some_and(|g| g.end > start && g.end <= start + BLOCK && g.end <= g.total)
                {
                    return Err(previews::worker::failed());
                }
                Ok(Decoded::Rows(Box::new(page), target))
            }
            _ => Err(previews::worker::failed()),
        }
    }
}
impl Inspector {
    fn query_sheet(&mut self, action: Read, cx: &mut Context<Self>) {
        let (Some(stamp), Some(row)) = (&self.page.sheet_stamp, &self.row) else {
            return;
        };
        let index = self.page.current;
        let mut args = json!({"path":row.path,"stamp":stamp,"sheet":index});
        self.grid.reset_job();
        let find = match &action {
            Read::Find(term) => {
                args["query"] = term.as_str().into();
                true
            }
            Read::Rows(start, _) => {
                args["start"] = (*start).into();
                self.grid.requested = Some(*start);
                false
            }
        };
        self.grid.note = None;
        let member = self.member.clone();
        let job = Arc::new(Activity::default());
        self.grid.job = Some(job.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            if find {
                cx.background_executor()
                    .timer(Duration::from_millis(220))
                    .await;
                if job.is_cancelled() {
                    return;
                }
            }
            let task = job.clone();
            let result = cx
                .background_spawn(async move {
                    let payload = if let Some(src) = member {
                        src.payload(index, Some(args.clone()), task)?.0
                    } else {
                        previews::worker::request(
                            if find { "sheet_find" } else { "sheet_page" },
                            &args,
                            &|| task.is_cancelled(),
                        )?
                    };
                    if payload["officeStamp"] != args["stamp"] {
                        return Err(previews::worker::failed());
                    }
                    action.decode(payload, index)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if job.is_cancelled()
                    || !s
                        .grid
                        .job
                        .as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &job))
                {
                    return;
                }
                s.grid.job = None;
                s.grid.requested = None;
                match result {
                    Ok(decoded) => s.accept_sheet(decoded, cx),
                    Err(e) => s.grid.note = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn accept_sheet(&mut self, decoded: Decoded, cx: &mut Context<Self>) {
        match decoded {
            Decoded::Matches(hits, incomplete) => {
                self.grid.hits = hits;
                self.grid.incomplete = incomplete;
                if self.grid.hits.is_empty() {
                    self.grid.note = Some(t("未找到匹配文字", "No matching text").into());
                }
                if let Some(reader) = &mut self.full {
                    reader.matches = self.grid.hits.iter().map(|a| a.row).collect();
                    reader.current = 0;
                }
                self.grid_hit(0, cx);
            }
            Decoded::Rows(next, target) => {
                let Some(Ok(focus)) = next.grid.as_ref().map(|g| target.resolve(g)) else {
                    self.grid.note =
                        Some(t("单元格不可用或已隐藏。", "Cell unavailable or hidden.").into());
                    return;
                };
                self.page = *next;
                self.grid.focus = None;
                self.grid.anchor = None;
                self.copied = false;
                if let Some(reader) = &mut self.full {
                    reader.lines.scroll_to_item_strict(0, ScrollStrategy::Top);
                }
                if let Some(cell) = focus {
                    self.pick_cell(cell, false, matches!(target, Target::Exact(_)), cx);
                }
            }
        }
    }
    pub(super) fn grid_hit(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(cell) = self.grid.hits.get(index).copied() {
            self.go_cell(cell, cx);
        }
    }
    fn go_cell(&mut self, cell: Cell, cx: &mut Context<Self>) {
        let Some(g) = self.page.grid.as_ref() else {
            return;
        };
        self.grid.reset_job();
        if cell.row >= g.total || g.cols.binary_search(&cell.col).is_err() {
            self.grid.note =
                Some(t("单元格不可用或已隐藏。", "Cell unavailable or hidden.").into());
            cx.notify();
        } else if (g.start..g.end).contains(&cell.row) {
            self.pick_cell(cell, false, true, cx);
        } else {
            self.query_sheet(
                Read::Rows((cell.row / BLOCK) * BLOCK, Target::Exact(cell)),
                cx,
            );
        }
    }
    pub(super) fn seek_address(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(cell) = Cell::from_string(text) else {
            return false;
        };
        let Some(g) = self.page.grid.as_ref() else {
            return false;
        };
        if cell.row >= g.total
            || g.cols.binary_search(&cell.col).is_err()
            || ((g.start..g.end).contains(&cell.row) && g.index(cell).is_none())
        {
            return false;
        }
        self.go_cell(cell, cx);
        true
    }
    pub(super) fn find_sheet(&mut self, text: String, cx: &mut Context<Self>) {
        self.grid.clear_find();
        if !text.is_empty() {
            self.query_sheet(Read::Find(text), cx);
        }
        cx.notify();
    }
    pub(super) fn copy_cells(&mut self, cx: &mut Context<Self>) {
        let Some(grid) = &self.page.grid else { return };
        let selected = self.grid.range().or_else(|| {
            Some((
                grid.at(0, 0)?,
                grid.at(
                    grid.rows.len().checked_sub(1)?,
                    grid.cols.len().checked_sub(1)?,
                )?,
            ))
        });
        if let Some((a, b)) = selected
            && let Some(value) = grid.tsv(&self.page.lines, a, b).filter(|v| !v.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(value));
            self.copied = true;
        } else {
            self.grid.note = Some(t("没有可复制的内容", "Nothing to copy").into())
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, Decoded, Page, Read, Target, WIDTH};
    use serde_json::json;

    #[test]
    fn excel_addresses_round_trip_and_stay_inside_reader_limits() {
        for col in 0..WIDTH {
            let c = Cell { row: 1048575, col };
            assert_eq!(Cell::from_string(&c.label()), Some(c));
        }
        assert_eq!(
            Cell::from_string(" dX425 "),
            Some(Cell { row: 424, col: 127 })
        );
        for bad in [
            "", "D", "0", "A0", "A1048577", "a1b2", "DY1", "€22", "D 1", "../A2", "A:4", "7A1",
        ] {
            assert_eq!(Cell::from_string(bad), None, "{bad}");
        }
    }

    #[test]
    fn preserve_original_coordinates_and_copy_only_displayed_values_in_reading_order() {
        let info = json!({"kind":"sheet","start":200,"end":204,"rowCount":425,"columns":5,
            "sheet":0,"sheets":["Current"],"hiddenColumns":[2],
            "entries":[{"row":201,"cells":[{"col":0,"text":"a\tb"},{"col":2,"text":"private"},
              {"col":3,"text":"35","formula":"10+25","numeric":true}]},
              {"row":203,"cells":[{"col":1,"text":"\"r\"\n山"}]}]});
        let page = Page::summarize_for(&info, true);
        let g = page.grid.as_ref().unwrap();
        let a = g.at(0, 0).unwrap();
        let b = g.at(1, 2).unwrap();
        assert_eq!(a.label(), "A202");
        assert_eq!(b.label(), "D204");
        assert!(g.index(Cell { row: 201, col: 2 }).is_none());
        assert_eq!(
            Target::First(3).resolve(g),
            Ok(Some(Cell { row: 201, col: 3 }))
        );
        assert_eq!(Target::Last(3).resolve(g), Ok(Some(b)));
        assert!(Target::Exact(Cell { row: 200, col: 3 }).resolve(g).is_err());
        assert_eq!(g.tsv(&page.lines, a, a).unwrap(), "a\tb");
        assert_eq!(
            g.tsv(&page.lines, b, a).unwrap(),
            "\"a\tb\"\t\t35\r\n\t\"\"\"r\"\"\n山\"\t"
        );
        assert_eq!(g.tsv(&page.lines, a, b), g.tsv(&page.lines, b, a));
    }

    #[test]
    fn stale_or_out_of_bounds_sheet_rows_are_not_swapped_in() {
        for (start, end, sheet) in [
            (201, 202, 0),
            (200, 200, 0),
            (200, 401, 0),
            (200, 250, 1),
            (200, 350, 0),
        ] {
            let p = json!({"kind":"sheet","start":start,"end":end,"rowCount":300,"columns":1,"sheet":sheet});
            assert!(Read::Rows(200, Target::Top).decode(p, 0).is_err());
        }
        let matches = json!({"kind":"sheetMatches","limited":true,"entries":[{"row":5,"col":2},
           {"row":5,"col":2},{"row":0,"col":4},{"row":5,"col":WIDTH},{"row":1048576,"col":1}]});
        let Decoded::Matches(hits, true) = Read::Find("value".into()).decode(matches, 0).unwrap()
        else {
            panic!()
        };
        assert_eq!(hits, vec![Cell { row: 0, col: 4 }, Cell { row: 5, col: 2 }]);
    }
}
