//! Bounded, read-only SpreadsheetML extraction for the isolated preview process.
//! No Excel automation, worksheet evaluation, external requests or ZIP extraction.
use crate::i18n::t;
use quick_xml::{
    Reader, XmlVersion,
    escape::resolve_xml_entity,
    events::{BytesStart, Event},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
};

const MIB: usize = 1024 * 1024;
const INPUT_LIMIT: usize = 48 * MIB;
const ROWS: u32 = 1_048_576;
const COLS: u32 = 16_384;
const WIDTH: u32 = 128;
const BATCH: u32 = 200;
const MAX_STRING: usize = 128 * 1024;
const OUTPUT: usize = 2 * MIB;
type Result<T> = std::result::Result<T, String>;
fn invalid() -> String {
    t(
        "无法读取此工作簿，请用 Excel 打开。",
        "Could not read the workbook. Open it in Excel.",
    )
    .into()
}
fn limit() -> String {
    t(
        "工作簿超出预览范围，请用 Excel 打开。",
        "This workbook exceeds the preview limits. Open it in Excel.",
    )
    .into()
}
fn bounds() -> String {
    t(
        "工作表或行号超出范围。",
        "The worksheet or row is out of range.",
    )
    .into()
}

struct Book<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    left: usize,
}
impl<'a> Book<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > INPUT_LIMIT {
            return Err(limit());
        }
        if !bytes.starts_with(b"PK\x03\x04") {
            return Err(invalid());
        }
        let zip = super::text::archive(Cursor::new(bytes)).map_err(|_| invalid())?;
        if zip.len() > 8192 {
            return Err(limit());
        }
        Ok(Self {
            zip,
            left: 36 * MIB,
        })
    }

    fn part(&mut self, path: &str, cap: usize) -> Result<Vec<u8>> {
        let part = self.zip.by_name(path).map_err(|_| invalid())?;
        let max = self.left.min(cap);
        let size = part.size();
        if size > max as u64 {
            return Err(limit());
        }
        if !part.is_file()
            || part.is_symlink()
            || part.encrypted()
            || !matches!(
                part.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            )
        {
            return Err(invalid());
        }
        // A forged central-directory size must not disable the read cap.
        let mut out = Vec::new();
        part.take((max + 1) as u64)
            .read_to_end(&mut out)
            .map_err(|_| invalid())?;
        if out.len() > max {
            return Err(limit());
        }
        if out.len() as u64 != size {
            return Err(invalid());
        }
        self.left -= out.len();
        Ok(out)
    }
}

enum Node<'a> {
    Open(&'a BytesStart<'a>),
    Close,
    Text(&'a str),
}
fn walk(
    data: &[u8],
    root: &str,
    mut visit: impl FnMut(&[String], Node<'_>) -> Result<()>,
) -> Result<()> {
    let mut doc = Reader::from_reader(data);
    doc.config_mut().expand_empty_elements = true;
    let mut stack = Vec::<String>::new();
    let mut seen = false;
    for _ in 0..2_500_000 {
        match doc.read_event().map_err(|_| invalid())? {
            Event::Start(node) => {
                if stack.len() >= 48
                    || node.len() > 32 * 1024
                    || node.name().as_ref().len() > 256
                    || node.attributes().take(65).count() > 64
                {
                    return Err(limit());
                }
                let name = node.local_name();
                let name = std::str::from_utf8(name.as_ref()).map_err(|_| invalid())?;
                if stack.is_empty() {
                    if seen || name != root {
                        return Err(invalid());
                    }
                    seen = true;
                }
                stack.push(name.to_owned());
                visit(&stack, Node::Open(&node))?;
            }
            Event::End(_) => {
                if stack.is_empty() {
                    return Err(invalid());
                }
                visit(&stack, Node::Close)?;
                stack.pop();
            }
            Event::Text(node) => visit(
                &stack,
                Node::Text(
                    &node
                        .xml_content(XmlVersion::Implicit1_0)
                        .map_err(|_| invalid())?,
                ),
            )?,
            Event::CData(node) => visit(
                &stack,
                Node::Text(
                    &node
                        .xml_content(XmlVersion::Implicit1_0)
                        .map_err(|_| invalid())?,
                ),
            )?,
            Event::GeneralRef(node) => {
                if let Some(c) = node.resolve_char_ref().map_err(|_| invalid())? {
                    visit(&stack, Node::Text(c.encode_utf8(&mut [0; 4])))?;
                } else {
                    let entity = node.decode().map_err(|_| invalid())?;
                    visit(
                        &stack,
                        Node::Text(resolve_xml_entity(&entity).ok_or_else(invalid)?),
                    )?;
                }
            }
            Event::DocType(_) | Event::Empty(_) => return Err(invalid()),
            Event::Eof => {
                return if seen && stack.is_empty() {
                    Ok(())
                } else {
                    Err(invalid())
                };
            }
            _ => {}
        }
    }
    Err(limit())
}

fn attr(node: &BytesStart<'_>, key: &str) -> Result<Option<String>> {
    for item in node.attributes() {
        let item = item.map_err(|_| invalid())?;
        if item.key.as_ref() == key.as_bytes()
            || (key == "id" && item.key.local_name().as_ref() == b"id")
        {
            let text = item
                .decoded_and_normalized_value(XmlVersion::Implicit1_0, node.decoder())
                .map_err(|_| invalid())?;
            return Ok(Some(text.into_owned()));
        }
    }
    Ok(None)
}
fn required(node: &BytesStart<'_>, key: &str) -> Result<String> {
    attr(node, key)?
        .filter(|v| !v.is_empty())
        .ok_or_else(invalid)
}
fn number(node: &BytesStart<'_>, key: &str, default: u32) -> Result<u32> {
    attr(node, key)?.map_or(Ok(default), |v| v.parse().map_err(|_| invalid()))
}
fn boolean(node: &BytesStart<'_>, key: &str, default: bool) -> Result<bool> {
    match attr(node, key)?.as_deref() {
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        None => Ok(default),
        _ => Err(invalid()),
    }
}
fn append(out: &mut String, text: &str) -> Result<()> {
    if out.len() + text.len() > MAX_STRING {
        return Err(limit());
    }
    out.push_str(text);
    Ok(())
}

// Resolve only package parts. Relationship paths never reach the filesystem.
fn resolve(base: &str, target: &str) -> Result<String> {
    if target.is_empty()
        || target.len() > 1024
        || target.starts_with("//")
        || target.contains(['\\', ':', '?', '#', '\0'])
    {
        return Err(invalid());
    }
    let mut path: Vec<_> = if target.starts_with('/') || base.is_empty() {
        vec![]
    } else {
        base.split('/').collect()
    };
    for segment in target.trim_start_matches('/').split('/') {
        match segment {
            "" => return Err(invalid()),
            "." => {}
            ".." => {
                path.pop().ok_or_else(invalid)?;
            }
            _ => path.push(segment),
        }
    }
    if path.is_empty() {
        return Err(invalid());
    }
    Ok(path.join("/"))
}

#[derive(Default)]
struct Links {
    sheets: HashMap<String, String>,
    styles: Option<String>,
    strings: Option<String>,
    document: Option<String>,
}
fn links(bytes: &[u8], base: &str) -> Result<Links> {
    let mut result = Links::default();
    walk(bytes, "Relationships", |path, event| {
        let Node::Open(node) = event else {
            return Ok(());
        };
        if path != ["Relationships", "Relationship"]
            || !matches!(
                attr(node, "TargetMode")?.as_deref(),
                None | Some("Internal")
            )
        {
            return Ok(());
        }
        let kind = required(node, "Type")?;
        let Some(kind) = kind
            .strip_prefix("http://schemas.openxmlformats.org/officeDocument/2006/relationships/")
            .or_else(|| {
                kind.strip_prefix("http://purl.oclc.org/ooxml/officeDocument/relationships/")
            })
        else {
            return Ok(());
        };
        if !matches!(
            kind,
            "officeDocument" | "worksheet" | "styles" | "sharedStrings"
        ) {
            return Ok(());
        }
        let target = resolve(base, &required(node, "Target")?)?;
        let old = match kind {
            "officeDocument" => result.document.replace(target),
            "styles" => result.styles.replace(target),
            "sharedStrings" => result.strings.replace(target),
            _ => {
                if result.sheets.len() >= 1024 {
                    return Err(limit());
                }
                result.sheets.insert(required(node, "Id")?, target)
            }
        };
        if old.is_some() {
            return Err(invalid());
        }
        Ok(())
    })?;
    Ok(result)
}

#[derive(Default)]
struct Index {
    names: Vec<String>,
    paths: Vec<String>,
    epoch_1904: bool,
}
fn index(xml: &[u8], rel: &Links) -> Result<Index> {
    let mut book = Index::default();
    walk(xml, "workbook", |path, event| {
        let Node::Open(node) = event else {
            return Ok(());
        };
        if path == ["workbook", "workbookPr"] {
            book.epoch_1904 = boolean(node, "date1904", false)?;
        }
        if path == ["workbook", "sheets", "sheet"]
            && matches!(attr(node, "state")?.as_deref(), None | Some("visible"))
            && let Some(target) = rel.sheets.get(&required(node, "id")?)
        {
            let name = required(node, "name")?;
            if book.paths.len() >= 512 || name.len() > 256 {
                return Err(limit());
            }
            book.names.push(name);
            book.paths.push(target.clone());
        }
        Ok(())
    })?;
    if book.names.is_empty() {
        return Err(t(
            "没有可预览的可见工作表。",
            "No visible worksheets to preview.",
        )
        .into());
    }
    Ok(book)
}

fn shared(xml: &[u8]) -> Result<Vec<String>> {
    let mut strings = Vec::new();
    let mut value = String::new();
    walk(xml, "sst", |path, event| {
        match event {
            Node::Text(text) if path == ["sst", "si", "t"] || path == ["sst", "si", "r", "t"] => {
                append(&mut value, text)?
            }
            Node::Close if path == ["sst", "si"] => {
                if strings.len() >= 150_000 {
                    return Err(limit());
                }
                strings.push(std::mem::take(&mut value));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(strings)
}

// Common Excel formats only. Unknown masks keep the original numeric text.
#[derive(Default, Clone, Copy)]
enum Format {
    #[default]
    General,
    Hidden,
    Fixed {
        places: usize,
        group: bool,
        money: Option<char>,
        percent: bool,
    },
    Calendar {
        date: bool,
        time: bool,
        seconds: bool,
        elapsed: bool,
    },
}
fn format(id: u32, code: Option<&str>) -> Format {
    use Format::*;
    if let Some(code) = code {
        if code.trim() == ";;;" {
            return Hidden;
        }
        let section = code.split(';').next().unwrap_or("").to_ascii_lowercase();
        let mut mask = String::new();
        let (mut quoted, mut escaped, mut bracket) = (false, false, false);
        for c in section.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '"' => quoted = !quoted,
                _ if quoted => {}
                '\\' | '_' | '*' => escaped = true,
                '[' => bracket = true,
                ']' => bracket = false,
                _ if !bracket => mask.push(c),
                _ => {}
            }
        }
        let elapsed = section.contains("[h]");
        let date = mask.contains(['y', 'd']);
        let time = elapsed || mask.contains(['h', 's']);
        if date || time {
            return Calendar {
                date,
                time,
                seconds: mask.contains('s'),
                elapsed,
            };
        }
        if !mask.contains('0') || mask.contains(['e', '/', '?']) {
            return General;
        }
        let places = mask
            .split_once('.')
            .map_or(0, |(_, s)| s.chars().take_while(|c| *c == '0').count());
        if places > 10 {
            return General;
        }
        let money = section
            .replace("[$-", "[")
            .replace("[$", "[")
            .chars()
            .find(|c| "$€¥￥£₩₹".contains(*c));
        return Fixed {
            places,
            group: mask.contains("#,"),
            money,
            percent: mask.contains('%'),
        };
    }
    match id {
        1..=10 | 37..=44 => Fixed {
            places: if matches!(id, 2 | 4 | 7 | 8 | 10 | 39 | 40 | 43 | 44) {
                2
            } else {
                0
            },
            group: matches!(id,3..=8|37..=44),
            money: matches!(id, 5..=8 | 42 | 44).then_some('$'),
            percent: matches!(id, 9 | 10),
        },
        14..=22 | 27..=36 | 45..=47 | 50..=58 => Calendar {
            date: matches!(id,14..=17|22|27..=31|34..=36|50..=58),
            time: matches!(id,18..=22|32|33|45..=47),
            seconds: matches!(id, 19 | 21 | 33 | 45..=47),
            elapsed: id == 46,
        },
        _ => General,
    }
}

#[derive(Clone, Copy, Default)]
struct Style {
    fmt: Format,
    bold: bool,
    hide_formula: bool,
}
fn styles(xml: &[u8]) -> Result<Vec<Style>> {
    let mut fonts = Vec::new();
    let mut formats = HashMap::new();
    let mut styles = Vec::new();
    walk(xml, "styleSheet", |path, event| {
        let Node::Open(node) = event else {
            return Ok(());
        };
        if path == ["styleSheet", "numFmts", "numFmt"] {
            if formats.len() >= 4096 {
                return Err(limit());
            }
            let id = number(node, "numFmtId", 0)?;
            formats.insert(id, format(id, Some(&required(node, "formatCode")?)));
        } else if path == ["styleSheet", "fonts", "font"] {
            if fonts.len() >= 8192 {
                return Err(limit());
            }
            fonts.push(false);
        } else if path == ["styleSheet", "fonts", "font", "b"] {
            *fonts.last_mut().ok_or_else(invalid)? = boolean(node, "val", true)?;
        } else if path == ["styleSheet", "cellXfs", "xf"] {
            if styles.len() >= 65536 {
                return Err(limit());
            }
            let id = number(node, "numFmtId", 0)?;
            styles.push(Style {
                fmt: formats
                    .get(&id)
                    .copied()
                    .unwrap_or_else(|| format(id, None)),
                bold: fonts
                    .get(number(node, "fontId", 0)? as usize)
                    .copied()
                    .unwrap_or(false),
                hide_formula: false,
            });
        } else if path == ["styleSheet", "cellXfs", "xf", "protection"] {
            styles.last_mut().ok_or_else(invalid)?.hide_formula = boolean(node, "hidden", false)?;
        }
        Ok(())
    })?;
    Ok(styles)
}

fn before(year: u32) -> u32 {
    let y = year - 1;
    y * 365 + y / 4 - y / 100 + y / 400
}
fn day_label(serial: u32, epoch_1904: bool) -> Option<String> {
    // Excel intentionally retains a fictitious leap day in the 1900 system.
    if !epoch_1904 && serial == 60 {
        return Some("1900-02-29".into());
    }
    let day = if epoch_1904 {
        before(1904) + serial
    } else {
        before(1900) - 1 + serial - u32::from(serial > 60)
    };
    if day >= before(10_000) {
        return None;
    }
    let (mut year, mut upper) = (1899, 10000);
    while upper - year > 1 {
        let mid = (year + upper) / 2;
        if before(mid) <= day {
            year = mid;
        } else {
            upper = mid;
        }
    }
    let mut rest = day - before(year);
    let feb = if before(year + 1) - before(year) == 366 {
        29
    } else {
        28
    };
    for (i, days) in [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        .into_iter()
        .enumerate()
    {
        if rest < days {
            return Some(format!("{year:04}-{:02}-{:02}", i + 1, rest + 1));
        }
        rest -= days;
    }
    None
}

fn display(num: f64, fmt: Format, epoch_1904: bool) -> Option<String> {
    match fmt {
        Format::Calendar {
            date,
            time,
            seconds,
            elapsed,
        } if (0.0..3_000_000.0).contains(&num) => {
            let mut result = String::new();
            let mut days = num.floor() as u32;
            let mut sec = (num.fract() * 86400.0).round() as u32;
            if time && sec == 86400 {
                sec = 0;
                days += 1;
            }
            if date {
                result = day_label(days, epoch_1904)?;
            }
            if time {
                let hours = sec / 3600 + if elapsed { days * 24 } else { 0 };
                if date {
                    result.push(' ');
                }
                result.push_str(&format!("{hours:02}:{:02}", sec / 60 % 60));
                if seconds {
                    result.push_str(&format!(":{:02}", sec % 60));
                }
            }
            Some(result)
        }
        Format::Fixed {
            places,
            group,
            money,
            percent,
        } if num.abs() < 1e15 => {
            let n = num.abs() * if percent { 100.0 } else { 1.0 };
            let numeric = format!("{n:.places$}");
            let mut result = String::new();
            if num < 0.0 {
                result.push('-');
            }
            if let Some(symbol) = money {
                result.push(symbol);
            }
            let end = numeric.find('.').unwrap_or(numeric.len());
            for (i, c) in numeric.char_indices() {
                if group && i > 0 && i < end && (end - i) % 3 == 0 {
                    result.push(',');
                }
                result.push(c);
            }
            if percent {
                result.push('%');
            }
            Some(result)
        }
        _ => None,
    }
}

fn coordinate(s: &str) -> Result<(u32, u32)> {
    let letters = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&letters) {
        return Err(invalid());
    }
    let mut col = 0;
    for c in s.bytes().take(letters) {
        col = col * 26 + u32::from(c.to_ascii_uppercase() - b'A' + 1);
    }
    let row = s[letters..].parse::<u32>().map_err(|_| invalid())?;
    if col > COLS || !(1..=ROWS).contains(&row) {
        return Err(invalid());
    }
    Ok((row - 1, col - 1))
}

#[derive(Default)]
struct Cell {
    col: u32,
    kind: String,
    style: Style,
    raw: String,
    formula: String,
    calculated: bool,
    has_formula: bool,
}
struct Table {
    strings: Vec<String>,
    styles: Vec<Style>,
    epoch_1904: bool,
}
struct Shown<'a> {
    text: std::borrow::Cow<'a, str>,
    numeric: bool,
}
impl Cell {
    fn show<'a>(&'a self, table: &'a Table) -> Result<Shown<'a>> {
        use std::borrow::Cow;
        let raw = self.raw.as_str();
        let mut numeric = false;
        let text = match self.kind.as_str() {
            "s" if !raw.trim().is_empty() => {
                let index = raw.trim().parse::<usize>().map_err(|_| invalid())?;
                Cow::Borrowed(table.strings.get(index).ok_or_else(invalid)?.as_str())
            }
            "b" if !raw.is_empty() => Cow::Borrowed(if matches!(raw, "1" | "true") {
                "TRUE"
            } else {
                "FALSE"
            }),
            "" | "n" if !raw.is_empty() => {
                if let Ok(n) = raw.trim().parse::<f64>()
                    && n.is_finite()
                {
                    numeric = true;
                    display(n, self.style.fmt, table.epoch_1904)
                        .map(Cow::Owned)
                        .unwrap_or(Cow::Borrowed(raw))
                } else {
                    Cow::Borrowed(raw)
                }
            }
            _ => Cow::Borrowed(raw),
        };
        Ok(Shown { text, numeric })
    }
}

fn clipped(s: &str, cap: usize, truncated: &mut bool) -> String {
    if s.len() <= cap {
        return s.to_owned();
    }
    *truncated = true;
    let end = s.floor_char_boundary(cap.saturating_sub(3));
    format!("{}…", &s[..end])
}
fn snippet(text: &str, offset: usize) -> String {
    let mut bytes = 0;
    let n = text
        .chars()
        .take_while(|c| {
            bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            bytes <= offset
        })
        .count();
    let start = n.saturating_sub(28);
    let mut chars = text.chars().skip(start);
    let mut result = String::new();
    if start != 0 {
        result.push('…');
    }
    result.extend(chars.by_ref().take(118));
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

struct Output<'a> {
    start: u32,
    query: Option<&'a str>,
    cells: Vec<Vec<Value>>,
    matches: Vec<Value>,
    total: usize,
    truncated: bool,
    left: usize,
}
impl<'a> Output<'a> {
    fn new(start: u32, query: Option<&'a str>) -> Self {
        Self {
            start,
            query,
            cells: vec![vec![]; BATCH as usize],
            matches: vec![],
            total: 0,
            truncated: false,
            left: if query.is_some() { 32 * MIB } else { OUTPUT },
        }
    }
    fn emit(&mut self, row: u32, cell: &Cell, table: &Table) -> Result<()> {
        let shown = cell.show(table)?;
        let text = shown.text.as_ref();
        if let Some(needle) = self.query {
            // Shared strings can be referenced thousands of times.
            self.left = self.left.checked_sub(text.len()).ok_or_else(limit)?;
            if let Some(first) = text.to_lowercase().find(needle) {
                self.total += 1;
                if self.matches.len() < 500 {
                    self.matches
                        .push(json!({"row":row,"col":cell.col,"text":snippet(text,first)}));
                }
            }
            return Ok(());
        }
        if text.is_empty() && !cell.has_formula {
            return Ok(());
        }
        let expense = 64
            + text.len().min(4096)
            + cell.formula.len().min(4096)
            + if shown.numeric {
                cell.raw.len().min(4096)
            } else {
                0
            };
        if self.left < expense {
            self.truncated = true;
            return Ok(());
        }
        self.left -= expense;
        let mut item = json!({"col":cell.col,"text":clipped(text,4096,&mut self.truncated)});
        if shown.numeric {
            item["numeric"] = true.into();
            if text != cell.raw {
                item["value"] = clipped(&cell.raw, 4096, &mut self.truncated).into();
            }
        }
        if cell.style.bold {
            item["bold"] = true.into();
        }
        if cell.has_formula {
            if !cell.calculated {
                item["uncalculated"] = true.into();
            }
            // Hidden formulas and references to other sheets, external books
            // or structured tables must not disclose private names or paths.
            if !cell.style.hide_formula
                && !cell.formula.is_empty()
                && !cell.formula.contains(['!', '['])
            {
                item["formula"] = clipped(
                    cell.formula.strip_prefix('=').unwrap_or(&cell.formula),
                    4096,
                    &mut self.truncated,
                )
                .into();
            }
        }
        self.cells[(row - self.start) as usize].push(item);
        Ok(())
    }
}

fn worksheet(
    data: &[u8],
    index: Index,
    sheet: usize,
    start: u32,
    query: Option<&str>,
    table: &Table,
) -> Result<Value> {
    let mut out = Output::new(start, query);
    let mut hidden = [false; WIDTH as usize];
    let mut col_styles = [0u32; WIDTH as usize];
    let mut hidden_rows = Vec::new();
    let mut merges = Vec::new();
    let mut zero_height = false;
    let mut visible_rows = [false; BATCH as usize];
    let (mut row, mut next_row, mut row_count, mut row_style) = (0, 0, 0, None);
    let (mut next_col, mut columns, mut visited) = (0, 0, 0);
    let mut in_batch = false;
    let mut active = false;
    let mut cell = None::<Cell>;
    let mut started = false;
    walk(data, "worksheet", |path, event| {
        match event {
            Node::Open(n) if path == ["worksheet", "sheetFormatPr"] => {
                if started {
                    return Err(invalid());
                }
                zero_height = boolean(n, "zeroHeight", false)?;
                if attr(n, "defaultColWidth")?.is_some_and(|x| x.parse::<f64>() == Ok(0.0)) {
                    hidden.fill(true);
                }
            }
            Node::Open(n) if path == ["worksheet", "cols", "col"] => {
                if started {
                    return Err(invalid());
                }
                let (a, b) = (number(n, "min", 0)?, number(n, "max", 0)?);
                if a == 0 || a > b || b > COLS {
                    return Err(invalid());
                }
                let hide = boolean(n, "hidden", false)?
                    || attr(n, "width")?.is_some_and(|x| x.parse::<f64>() == Ok(0.0));
                let style = number(n, "style", 0)?;
                for i in a - 1..b.min(WIDTH) {
                    hidden[i as usize] = hide;
                    col_styles[i as usize] = style;
                }
            }
            Node::Open(_) if path == ["worksheet", "sheetData"] => {
                if started {
                    return Err(invalid());
                }
                started = true;
            }
            Node::Open(n) if path == ["worksheet", "sheetData", "row"] => {
                row = number(n, "r", next_row + 1)?
                    .checked_sub(1)
                    .ok_or_else(invalid)?;
                if row < next_row || row >= ROWS {
                    return Err(invalid());
                }
                next_row = row + 1;
                next_col = 0;
                let height = attr(n, "ht")?
                    .map(|v| v.parse::<f64>().map_err(|_| invalid()))
                    .transpose()?;
                let hide = boolean(n, "hidden", zero_height && height.is_none())?
                    || height.is_some_and(|h| !h.is_finite() || h <= 0.0);
                in_batch = (start..start + BATCH).contains(&row);
                active = !hide && (query.is_some() || in_batch);
                row_style = attr(n, "s")?
                    .map(|v| v.parse::<u32>().map_err(|_| invalid()))
                    .transpose()?;
                if hide {
                    hidden_rows.push(row);
                } else {
                    row_count = row + 1;
                    if in_batch {
                        visible_rows[(row - start) as usize] = true;
                    }
                }
            }
            Node::Open(n) if path == ["worksheet", "sheetData", "row", "c"] => {
                visited += 1;
                if visited > 300_000 {
                    return Err(limit());
                }
                let (y, col) = match attr(n, "r")? {
                    Some(s) => coordinate(&s)?,
                    None => (row, next_col),
                };
                if y != row || col < next_col || col >= COLS {
                    return Err(invalid());
                }
                next_col = col + 1;
                if hidden_rows.last() == Some(&row) {
                    return Ok(());
                }
                if col >= WIDTH {
                    out.truncated = true;
                    return Ok(());
                }
                if hidden[col as usize] {
                    return Ok(());
                }
                columns = columns.max(col + 1);
                if active {
                    let style =
                        number(n, "s", row_style.unwrap_or(col_styles[col as usize]))? as usize;
                    let style = if style == 0 && table.styles.is_empty() {
                        Style::default()
                    } else {
                        *table.styles.get(style).ok_or_else(invalid)?
                    };
                    if !matches!(style.fmt, Format::Hidden) {
                        cell = Some(Cell {
                            col,
                            style,
                            kind: attr(n, "t")?.unwrap_or_default(),
                            ..Default::default()
                        });
                    }
                }
            }
            Node::Open(_) if path == ["worksheet", "sheetData", "row", "c", "f"] => {
                if let Some(c) = &mut cell {
                    c.has_formula = true;
                }
            }
            Node::Text(s) if cell.is_some() => {
                let c = cell.as_mut().ok_or_else(invalid)?;
                if path == ["worksheet", "sheetData", "row", "c", "v"] {
                    append(&mut c.raw, s)?;
                    c.calculated |= !s.is_empty();
                } else if path == ["worksheet", "sheetData", "row", "c", "f"] {
                    append(&mut c.formula, s)?;
                } else if path == ["worksheet", "sheetData", "row", "c", "is", "t"]
                    || path == ["worksheet", "sheetData", "row", "c", "is", "r", "t"]
                {
                    append(&mut c.raw, s)?;
                }
            }
            Node::Close if path == ["worksheet", "sheetData", "row", "c"] => {
                if let Some(c) = cell.take() {
                    out.emit(row, &c, table)?;
                }
            }
            Node::Open(n)
                if path == ["worksheet", "mergeCells", "mergeCell"] && query.is_none() =>
            {
                let span = required(n, "ref")?;
                let Some((a, b)) = span.split_once(':') else {
                    return Ok(());
                };
                let (r, c) = coordinate(a)?;
                let (last, right) = coordinate(b)?;
                if last < r || right < c || !started {
                    return Err(invalid());
                }
                if right >= WIDTH {
                    out.truncated = true;
                    return Ok(());
                }
                let pos = hidden_rows.partition_point(|x| *x < r);
                if zero_height
                    || hidden_rows.get(pos).is_some_and(|x| *x <= last)
                    || hidden[c as usize..=right as usize].contains(&true)
                {
                    return Ok(());
                }
                row_count = row_count.max(last + 1);
                columns = columns.max(right + 1);
                if last >= start && r < start + BATCH {
                    if merges.len() >= 2048 {
                        out.truncated = true;
                        return Ok(());
                    }
                    merges.push(json!({"row":r,"col":c,"rows":last-r+1,"cols":right-c+1}));
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    if !started {
        return Err(invalid());
    }
    if query.is_some() {
        return Ok(
            json!({"kind":"sheetMatches","entries":out.matches,"total":out.total,"limited":out.total>500||out.truncated}),
        );
    }
    if start != 0 && start >= row_count {
        return Err(bounds());
    }
    let end = (start + BATCH).min(row_count);
    let mut entries = Vec::new();
    for r in start..end {
        let i = (r - start) as usize;
        if (!zero_height && hidden_rows.binary_search(&r).is_err()) || visible_rows[i] {
            entries.push(json!({"row":r,"cells":std::mem::take(&mut out.cells[i])}));
        }
    }
    let hidden_columns: Vec<u32> = (0..columns).filter(|&i| hidden[i as usize]).collect();
    Ok(
        json!({"kind":"sheet","sheets":index.names,"sheet":sheet,"start":start,"end":end,"more":end<row_count,
        "columns":columns,"rowCount":row_count,"hiddenColumns":hidden_columns,"entries":entries,
        "merges":merges,"truncated":out.truncated}),
    )
}

fn extract(bytes: &[u8], sheet: usize, start: u32, query: Option<&str>) -> Result<Value> {
    if start >= ROWS {
        return Err(bounds());
    }
    let mut package = Book::open(bytes)?;
    let file = if package.zip.file_names().any(|n| n == "_rels/.rels") {
        links(&package.part("_rels/.rels", MIB)?, "")?
            .document
            .ok_or_else(invalid)?
    } else {
        "xl/workbook.xml".into()
    };
    let (base, leaf) = file.rsplit_once('/').unwrap_or(("", file.as_str()));
    let rel_path = if base.is_empty() {
        format!("_rels/{leaf}.rels")
    } else {
        format!("{base}/_rels/{leaf}.rels")
    };
    let rel = links(&package.part(&rel_path, MIB)?, base)?;
    let index = index(&package.part(&file, 2 * MIB)?, &rel)?;
    let path = index.paths.get(sheet).ok_or_else(bounds)?;
    let xml = package.part(path, 20 * MIB)?;
    let table = Table {
        epoch_1904: index.epoch_1904,
        strings: match rel.strings {
            Some(n) => shared(&package.part(&n, 12 * MIB)?)?,
            None => vec![],
        },
        styles: match rel.styles {
            Some(n) => styles(&package.part(&n, 3 * MIB)?)?,
            None => vec![],
        },
    };
    worksheet(&xml, index, sheet, start, query, &table)
}

pub(super) fn read(bytes: &[u8], sheet: usize, start: u32) -> Result<Value> {
    extract(bytes, sheet, start, None)
}

pub(super) fn find(bytes: &[u8], sheet: usize, query: &str) -> Result<Value> {
    let q = query.trim();
    if q.is_empty() || q.contains('\0') || q.chars().take(129).count() > 128 {
        return Err(t(
            "请输入 1 到 128 个字符。",
            "Enter between 1 and 128 characters.",
        )
        .into());
    }
    extract(bytes, sheet, 0, Some(&q.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(xml: &str, strings: &str, epoch_1904: bool) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut part = |name: &str, data: &str| {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        };
        let prefix = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        part(
            "_rels/.rels",
            &format!(
                "<Relationships><Relationship Id='root' Type='{prefix}/officeDocument' Target='/demo/book.xml'/></Relationships>"
            ),
        );
        part("demo/book.xml",&format!("<workbook xmlns:r='relations'><workbookPr date1904='{epoch_1904}'/>
            <sheets><sheet name='旅行 &amp; 工作' r:id='second'/><sheet name='Private' state='veryHidden' r:id='private'/>
            <sheet name='Cloud' r:id='external'/><sheet name='First' r:id='first'/></sheets></workbook>"));
        part("demo/_rels/book.xml.rels",&format!("<Relationships>
            <Relationship Id='first' Type='{prefix}/worksheet' Target='first.xml'/>
            <Relationship Id='external' Type='{prefix}/worksheet' TargetMode='External' Target='https://example.invalid/never'/>
            <Relationship Id='private' Type='{prefix}/worksheet' Target='secret.xml'/>
            <Relationship Id='second' Type='{prefix}/worksheet' Target='../data/main.xml'/>
            <Relationship Id='st' Type='{prefix}/styles' Target='style.xml'/>
            <Relationship Id='ss' Type='{prefix}/sharedStrings' Target='/demo/strings.xml'/>
            </Relationships>"));
        part(
            "demo/style.xml",
            r#"<styleSheet>
            <numFmts><numFmt numFmtId="170" formatCode="&quot;¥&quot;#,##0.00"/>
                <numFmt numFmtId="171" formatCode=";;;"/></numFmts>
            <fonts><font/><font><b/></font></fonts>
            <cellXfs><xf/><xf numFmtId="14"/><xf numFmtId="170" fontId="1"/>
                <xf numFmtId="10"/><xf numFmtId="171"/><xf><protection hidden="1"/></xf></cellXfs></styleSheet>"#,
        );
        part("demo/strings.xml", strings);
        part(
            "demo/first.xml",
            "<worksheet><sheetData><row><c><v>47</v></c></row></sheetData></worksheet>",
        );
        part("data/main.xml", xml);
        part("demo/vbaProject.bin", "not a program");
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn relationship_order_sparse_coordinates_and_hidden_content() {
        let xml="<worksheet><cols><col min='2' max='2' hidden='1'/></cols>
            <sheetData><row r='1'><c r='A1' t='s'><v>0</v></c>
              <c r='B1' t='str'><v>secret</v></c>
              <c r='C1' t='inlineStr'><is><r><t>青</t></r><r><t>屿</t></r></is></c>
            </row><row r='2' hidden='true'><c t='str'><v>secret</v></c></row>
            <row r='4'><c r='A4' s='4' t='str'><v>secret</v></c>
             <c r='D4' s='5'><f>secret()</f><v>9</v></c><c r='E4'><f>Private!B1</f><v>3</v></c></row>
            <row r='201'><c r='AB201' t='str'><v>Late BEACON</v></c></row></sheetData>
            <mergeCells><mergeCell ref='C1:D1'/><mergeCell ref='A3:B3'/><mergeCell ref='F1:F3'/></mergeCells></worksheet>";
        let bytes = package(
            xml,
            "<sst><si><r><t>A&amp;</t></r><r><t>&#66;</t></r><rPh><t>secret</t></rPh></si></sst>",
            false,
        );
        let first = read(&bytes, 0, 0).unwrap();
        assert_eq!(first["sheets"], json!(["旅行 & 工作", "First"]));
        assert_eq!(first["hiddenColumns"], json!([1]));
        assert_eq!(first["rowCount"], 201);
        assert_eq!(first["columns"], 28);
        assert_eq!(first["more"], true);
        assert_eq!(first["end"], 200);
        assert_eq!(
            first["entries"][0]["cells"],
            json!([{"col":0,"text":"A&B"},{"col":2,"text":"青屿"}])
        );
        assert_eq!(first["entries"][1], json!({"row":2,"cells":[]}));
        assert_eq!(
            first["merges"],
            json!([{"row":0,"col":2,"rows":1,"cols":2}])
        );
        assert!(!first.to_string().contains("secret"));
        assert!(!first.to_string().contains("Private"));
        assert_eq!(find(&bytes, 0, "secret").unwrap()["total"], 0);
        assert_eq!(
            find(&bytes, 0, "beacon").unwrap()["entries"],
            json!([{"row":200,"col":27,"text":"Late BEACON"}])
        );
        let tail = read(&bytes, 0, 200).unwrap();
        assert_eq!(tail["entries"][0]["row"], 200);
        assert_eq!(tail["more"], false);
        assert_eq!(
            read(&bytes, 1, 0).unwrap()["entries"][0]["cells"][0]["text"],
            "47"
        );
        assert!(read(&bytes, 2, 0).is_err());
        assert!(read(&bytes, 0, 201).is_err());
    }

    #[test]
    fn date_systems_styles_and_cached_formulas() {
        let sheet = "<worksheet><sheetData><row>
            <c s='1'><v>0</v></c><c s='2'><f>1212+22.5</f><v>1234.5</v></c>
            <c s='3'><v>0.125</v></c><c><f>1+2</f><v/></c><c t='b'><v>1</v></c>
            </row></sheetData></worksheet>";
        let bytes = package(sheet, "<sst/>", true);
        let doc = read(&bytes, 0, 0).unwrap();
        let cells = &doc["entries"][0]["cells"];
        assert_eq!(cells[0]["text"], "1904-01-01");
        assert_eq!(
            cells[1],
            json!({"col":1,"text":"¥1,234.50","value":"1234.5","numeric":true,"bold":true,"formula":"1212+22.5"})
        );
        assert_eq!(cells[2]["text"], "12.50%");
        assert_eq!(cells[3]["uncalculated"], true);
        assert_eq!(cells[3]["text"], "");
        assert_eq!(cells[4]["text"], "TRUE");
        assert_eq!(find(&bytes, 0, "12.50%").unwrap()["total"], 1);
        assert_eq!(find(&bytes, 0, "1212+22.5").unwrap()["total"], 0);
        for (n, expect) in [
            (1, "1900-01-01"),
            (59, "1900-02-28"),
            (60, "1900-02-29"),
            (61, "1900-03-01"),
            (46083, "2026-03-02"),
        ] {
            assert_eq!(day_label(n, false).unwrap(), expect);
        }
        assert_eq!(
            display(46083.5, format(202, Some("yyyy-mm-dd hh:mm")), false).unwrap(),
            "2026-03-02 12:00"
        );
    }

    #[test]
    fn refuse_unsafe_xml_parameters_and_out_of_range_references() {
        for invalid in [
            "<!DOCTYPE worksheet [<!ENTITY x SYSTEM 'file:///invalid'>]><worksheet><sheetData/></worksheet>",
            "<worksheet><sheetData><row><c r='C2'><v>1</v></c></row></sheetData></worksheet>",
            "<worksheet><sheetData><row><c t='s'><v>55</v></c></row></sheetData></worksheet>",
            "<worksheet><sheetData/><cols><col min='1' max='2'/></cols></worksheet>",
            "<worksheet><sheetData><row>",
        ] {
            assert!(read(&package(invalid, "<sst/>", false), 0, 0).is_err());
        }
        for target in [
            "//host/data",
            "file:///anything",
            "../../outside",
            "a\\b",
            "a#b",
        ] {
            assert!(resolve("xl", target).is_err());
        }
        assert!(coordinate("XFE1").is_err());
        assert!(coordinate("A1048577").is_err());
        assert!(coordinate("A0").is_err());
        assert!(find(&[], 0, " ").is_err());
        assert!(find(&[], 0, &"a".repeat(129)).is_err());
        let book = Book::open(b"invalid");
        assert!(book.is_err());
    }

    #[test]
    fn cap_duplicate_strings_search_output_and_unpacked_xml() {
        let lines = "<row><c t='s'><v>0</v></c></row>".repeat(503);
        let sheet = format!("<worksheet><sheetData>{lines}</sheetData></worksheet>");
        let text = format!("<sst><si><t>{}Target</t></si></sst>", "星".repeat(1700));
        let bytes = package(&sheet, &text, false);
        let page = read(&bytes, 0, 0).unwrap();
        assert_eq!(page["truncated"], true);
        assert!(
            page["entries"][0]["cells"][0]["text"]
                .as_str()
                .unwrap()
                .len()
                <= 4096
        );
        let result = find(&bytes, 0, "target").unwrap();
        assert_eq!(result["entries"].as_array().unwrap().len(), 500);
        assert_eq!(result["total"], 503);
        assert_eq!(result["limited"], true);
        let sample = result["entries"][0]["text"].as_str().unwrap();
        assert!(sample.contains("Target") && sample.chars().count() <= 120);
        assert!(
            Book::open(&bytes)
                .unwrap()
                .part("data/main.xml", 12)
                .is_err()
        );
        let huge = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(MAX_STRING + 1));
        assert!(shared(huge.as_bytes()).is_err());
    }
}
