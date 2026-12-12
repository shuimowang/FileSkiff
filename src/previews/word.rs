//! Read-only WordprocessingML preview. Only typed text runs, cell strings and
//! PNGs re-encoded by the local decoder cross the UI boundary. No HTML,
//! relationship URLs, macros or document instructions are sent to the view.
use crate::i18n::t;
use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity, events::Event};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
};
use zip::{CompressionMethod, ZipArchive};

type Package<'a> = ZipArchive<Cursor<&'a [u8]>>;
type Result<T> = std::result::Result<T, String>;

const MIB: usize = 1024 * 1024;
const BODY: usize = 12 * MIB;
const MAX_BLOCKS: usize = 4096;
const MAX_RUNS: usize = 16_384;
const MAX_CELLS: usize = 4096;
const MAX_TEXT: usize = 512 * 1024;
const MAX_PICTURES: usize = 16;
const MAX_PNG_URI: usize = MIB;
const IMAGE_BYTES: usize = 12 * MIB;
const IMAGE_PIXELS: u64 = 32_000_000;

fn invalid() -> String {
    t(
        "无法安全读取此 Word 文档。请使用 Word 打开。",
        "This Word document could not be read safely. Open it in Word.",
    )
    .into()
}

fn body_limit() -> String {
    t(
        "Word 正文超过 12 MiB，请用 Word 打开。",
        "The document body exceeds 12 MiB. Open the file in Word.",
    )
    .into()
}

// Office ZIP members use Store or Deflate. Bound actual output even if the
// sizes in the directory are forged. Never extract a path to disk.
fn part(package: &mut Package<'_>, name: &str, limit: usize) -> Result<Vec<u8>> {
    part_charged(package, name, limit, None)
}

fn part_charged(
    package: &mut Package<'_>,
    name: &str,
    limit: usize,
    budget: Option<&mut usize>,
) -> Result<Vec<u8>> {
    let file = package.by_name(name).map_err(|_| invalid())?;
    if !file.is_file()
        || file.encrypted()
        || !matches!(
            file.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Err(invalid());
    }
    let too_big = || {
        if name == "word/document.xml" {
            body_limit()
        } else {
            invalid()
        }
    };
    if file.size() > limit as u64 {
        return Err(too_big());
    }
    let size = file.size() as usize;
    // Charge before decompression, so even a failed CRC consumes its budget.
    if let Some(left) = budget {
        *left = left.checked_sub(size).ok_or_else(too_big)?;
    }
    let mut bytes = Vec::with_capacity(size);
    file.take((size + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > limit {
        return Err(too_big());
    }
    if size != bytes.len() {
        return Err(invalid());
    }
    Ok(bytes)
}

#[derive(Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    value: String,
    children: Vec<Node>,
}
impl Node {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, v)| v.as_str())
    }
    fn child(&self, key: &str) -> Option<&Self> {
        self.children.iter().find(|n| n.name == key)
    }
    fn prop(&self, key: &str) -> Option<&str> {
        self.child(key)?.attr("val")
    }
    fn flag(&self, key: &str) -> Option<bool> {
        self.child(key)
            .map(|n| !matches!(n.attr("val"), Some("0" | "false" | "off" | "none")))
    }
    fn descendant(&self, key: &str) -> Option<&Self> {
        if self.name == key {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.descendant(key))
    }

    // Follow only visible layout wrappers. Never scan an arbitrary subtree:
    // deleted revisions, field metadata and duplicate fallbacks also contain
    // paragraphs. The XML reader already bounds node count and nesting.
    fn content(&self, tag: &str) -> Vec<&Self> {
        fn visit<'a>(node: &'a Node, tag: &str, found: &mut Vec<&'a Node>) {
            for child in &node.children {
                match child.name.as_str() {
                    name if name == tag => found.push(child),
                    "sdt" | "sdtContent" | "ins" | "moveTo" | "customXml" | "smartTag" => {
                        visit(child, tag, found);
                    }
                    "AlternateContent" => {
                        if let Some(choice) =
                            child.child("Choice").or_else(|| child.child("Fallback"))
                        {
                            visit(choice, tag, found);
                        }
                    }
                    "anchor" | "inline" | "graphic" | "graphicData" | "wsp" | "wgp" | "txbx"
                    | "textbox" | "shape" | "group" | "rect"
                        if tag == "txbxContent" =>
                    {
                        visit(child, tag, found);
                    }
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        visit(self, tag, &mut found);
        found
    }
}

// Collect one bounded XML part at a time. Attributes are retained only when
// needed for formatting or an internal media reference. No DTD expansion.
fn tree(bytes: &[u8], expected: &str) -> Result<Node> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Node::default()];
    let mut elements = 0usize;
    for _ in 0..600_000 {
        let event = reader.read_event().map_err(|_| invalid())?;
        let depth = stack.len();
        let current = stack.last_mut().ok_or_else(invalid)?;
        match event {
            Event::Start(e) => {
                elements += 1;
                if elements > 120_000 || depth > 64 || e.name().as_ref().len() > 256 {
                    return Err(invalid());
                }
                let mut node = Node {
                    name: std::str::from_utf8(e.local_name().as_ref())
                        .map_err(|_| invalid())?
                        .to_owned(),
                    ..Node::default()
                };
                for (i, attr) in e.attributes().enumerate() {
                    if i >= 96 {
                        return Err(invalid());
                    }
                    let a = attr.map_err(|_| invalid())?;
                    let key = a.key.local_name();
                    let key = std::str::from_utf8(key.as_ref()).map_err(|_| invalid())?;
                    if !matches!(
                        key,
                        "val"
                            | "default"
                            | "type"
                            | "styleId"
                            | "Id"
                            | "Type"
                            | "Target"
                            | "TargetMode"
                            | "id"
                            | "embed"
                            | "link"
                            | "descr"
                    ) {
                        continue;
                    }
                    if a.value.len() > 4096 {
                        if key == "descr" {
                            continue;
                        }
                        return Err(invalid());
                    }
                    let value = a
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| invalid())?;
                    node.attrs.push((key.into(), value.into_owned()));
                }
                stack.push(node);
            }
            Event::Text(e) if current.name == "t" => {
                current.value.push_str(
                    &e.xml_content(XmlVersion::Implicit1_0)
                        .map_err(|_| invalid())?,
                );
            }
            Event::CData(e) if current.name == "t" => {
                current.value.push_str(
                    &e.xml_content(XmlVersion::Implicit1_0)
                        .map_err(|_| invalid())?,
                );
            }
            Event::GeneralRef(r) if current.name == "t" => {
                if let Some(ch) = r.resolve_char_ref().map_err(|_| invalid())? {
                    current.value.push(ch);
                } else {
                    let entity = r.decode().map_err(|_| invalid())?;
                    current
                        .value
                        .push_str(resolve_xml_entity(&entity).ok_or_else(invalid)?);
                }
            }
            Event::End(_) => {
                let finished = stack.pop().ok_or_else(invalid)?;
                stack
                    .last_mut()
                    .ok_or_else(invalid)?
                    .children
                    .push(finished);
            }
            Event::DocType(_) => {
                return Err(t(
                    "Word 正文含有外部实体定义。",
                    "The Word document contains an external entity declaration.",
                )
                .into());
            }
            Event::Eof => {
                if depth != 1 || current.children.len() != 1 {
                    return Err(invalid());
                }
                let document = current.children.pop().ok_or_else(invalid)?;
                if document.name != expected {
                    return Err(invalid());
                }
                return Ok(document);
            }
            _ => {}
        }
    }
    Err(invalid())
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Style {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    hidden: bool,
    center: Option<bool>,
    list: Option<bool>,
    heading: Option<u8>,
}

impl Style {
    fn overlay(&mut self, later: Self) {
        self.bold = later.bold.or(self.bold);
        self.italic = later.italic.or(self.italic);
        self.underline = later.underline.or(self.underline);
        self.center = later.center.or(self.center);
        self.list = later.list.or(self.list);
        self.heading = later.heading.or(self.heading);
        self.hidden |= later.hidden;
    }
    fn run(&mut self, props: &Node) {
        self.bold = props.flag("b").or_else(|| props.flag("bCs")).or(self.bold);
        self.italic = props
            .flag("i")
            .or_else(|| props.flag("iCs"))
            .or(self.italic);
        self.underline = props.flag("u").or(self.underline);
        self.hidden |= ["vanish", "webHidden", "specVanish"]
            .iter()
            .any(|k| props.flag(k) == Some(true));
    }
    fn paragraph(&mut self, p: &Node) {
        if let Some(level) = p.prop("outlineLvl").and_then(|s| s.parse::<u8>().ok()) {
            self.heading = Some(if level < 6 { level + 1 } else { 0 });
        }
        if let Some(align) = p.prop("jc") {
            self.center = Some(align == "center");
        }
        if let Some(num) = p.child("numPr") {
            self.list = Some(num.prop("numId") != Some("0"));
        }
        if let Some(r) = p.child("rPr") {
            self.run(r);
        }
    }
    fn named(&mut self, name: &str) {
        let normalized = name.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "title" | "标题" | "標題") {
            self.heading = Some(1);
        }
        for prefix in ["heading", "标题", "標題", "見出し", "제목"] {
            if let Some(level) = normalized
                .strip_prefix(prefix)
                .and_then(|n| n.trim().parse::<u8>().ok())
                .filter(|n| (1..=6).contains(n))
            {
                self.heading = Some(level);
            }
        }
        if ["listbullet", "list bullet", "listnumber", "list number"]
            .iter()
            .any(|p| normalized.starts_with(*p))
        {
            self.list = Some(true);
        }
    }
}

#[derive(Default)]
struct Styles {
    defaults: Style,
    paragraph: Option<String>,
    rules: HashMap<String, (Option<String>, Style)>,
}

impl Styles {
    fn load(package: &mut Package<'_>) -> Result<Self> {
        let mut result = Self::default();
        let key = "word/styles.xml";
        if package.index_for_name(key).is_none() {
            return Ok(result);
        }
        let styles = tree(&part(package, key, MIB)?, "styles")?;
        if let Some(defaults) = styles.child("docDefaults") {
            if let Some(r) = defaults.child("rPrDefault").and_then(|d| d.child("rPr")) {
                result.defaults.run(r);
            }
            if let Some(p) = defaults.child("pPrDefault").and_then(|d| d.child("pPr")) {
                result.defaults.paragraph(p);
            }
        }
        for style in styles.children.iter().filter(|n| n.name == "style") {
            let Some(id) = style.attr("styleId") else {
                continue;
            };
            if result.rules.len() >= 4096
                || id.len() > 256
                || style.prop("basedOn").is_some_and(|s| s.len() > 256)
            {
                return Err(invalid());
            }
            if style.attr("type") == Some("paragraph")
                && matches!(style.attr("default"), Some("1" | "true" | "on"))
            {
                result.paragraph = Some(id.into());
            }
            let mut data = Style::default();
            data.named(id);
            if let Some(name) = style.prop("name") {
                data.named(name);
            }
            if let Some(p) = style.child("pPr") {
                data.paragraph(p);
            }
            if let Some(r) = style.child("rPr") {
                data.run(r);
            }
            if result
                .rules
                .insert(id.into(), (style.prop("basedOn").map(str::to_owned), data))
                .is_some()
            {
                return Err(invalid());
            }
        }
        Ok(result)
    }
    fn apply(&self, data: &mut Style, id: &str, depth: usize) {
        if depth >= 16 {
            // An unresolvable inheritance loop must not disclose hidden runs.
            data.hidden = true;
        } else if let Some((base, props)) = self.rules.get(id) {
            if let Some(parent) = base {
                self.apply(data, parent, depth + 1);
            }
            data.overlay(*props);
        } else {
            data.named(id);
        }
    }
}

fn media_path(target: &str) -> Option<String> {
    let leaf = target
        .strip_prefix("media/")
        .or_else(|| target.strip_prefix("/word/media/"))?;
    if leaf.len() > 255
        || leaf.starts_with('.')
        || leaf.contains(['/', '\\', ':', '%', '?', '#'])
        || leaf.chars().any(char::is_control)
    {
        return None;
    }
    let extension = leaf.rsplit_once('.')?.1.to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
        return None;
    }
    Some(format!("word/media/{leaf}"))
}

fn relationships(package: &mut Package<'_>) -> HashMap<String, String> {
    let mut links = HashMap::new();
    let key = "word/_rels/document.xml.rels";
    if package.index_for_name(key).is_none() {
        return links;
    }
    let Ok(root) = part(package, key, MIB / 2).and_then(|bytes| tree(&bytes, "Relationships"))
    else {
        return links;
    };
    for rel in root.children.iter().filter(|n| n.name == "Relationship") {
        let Some(id) = rel.attr("Id") else { continue };
        if id.is_empty() || id.len() > 128 {
            continue;
        }
        let image = matches!(
            rel.attr("Type"),
            Some(
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image"
                    | "http://purl.oclc.org/ooxml/officeDocument/relationships/image"
            )
        );
        let path = if image && matches!(rel.attr("TargetMode"), None | Some("Internal")) {
            rel.attr("Target").and_then(media_path)
        } else {
            None
        };
        // An ambiguous ID, including collisions with external links, is unusable.
        links
            .entry(id.to_owned())
            .and_modify(|s: &mut String| s.clear())
            .or_insert_with(|| path.unwrap_or_default());
    }
    links
}

// Reject oversized frames before asking WIC to allocate a decoder. Only
// raster formats whose signatures agree with their extensions are admitted.
fn dimensions(path: &str, bytes: &[u8]) -> Option<(u32, u32)> {
    if path.to_ascii_lowercase().ends_with(".png") {
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
            return None;
        }
        return Some((
            u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?),
            u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?),
        ));
    }
    let mut data = bytes.strip_prefix(b"\xff\xd8")?;
    for _ in 0..256 {
        data = data.strip_prefix(&[0xff])?;
        while data.first() == Some(&0xff) {
            data = &data[1..];
        }
        let (&marker, rest) = data.split_first()?;
        if matches!(marker, 0x00 | 0xd9 | 0xda) {
            return None;
        }
        let len = usize::from(u16::from_be_bytes(rest.get(..2)?.try_into().ok()?));
        if len < 2 {
            return None;
        }
        let segment = rest.get(..len)?;
        if matches!(marker, 0xc0 | 0xc1 | 0xc2) {
            return Some((
                u16::from_be_bytes(segment.get(5..7)?.try_into().ok()?).into(),
                u16::from_be_bytes(segment.get(3..5)?.try_into().ok()?).into(),
            ));
        }
        data = rest.get(len..)?;
    }
    None
}

#[derive(Default)]
struct Paragraph {
    style: Style,
    runs: Vec<(Style, String)>,
}

struct Preview<'a> {
    package: Package<'a>,
    styles: Styles,
    links: HashMap<String, String>,
    entries: Vec<Value>,
    text_left: usize,
    runs: usize,
    cells: usize,
    pictures: usize,
    bytes_left: usize,
    pixels_left: u64,
    uri_left: usize,
    omitted: usize,
    truncated: bool,
}

impl Preview<'_> {
    fn image(&mut self, drawing: &Node) -> Option<Value> {
        let id = if let Some(blip) = drawing.descendant("blip") {
            if blip.attr("link").is_some() {
                return None;
            }
            blip.attr("embed")?
        } else {
            drawing.descendant("imagedata")?.attr("id")?
        };
        let path = self.links.get(id).filter(|p| !p.is_empty())?;
        if self.pictures >= MAX_PICTURES || self.bytes_left == 0 || self.uri_left == 0 {
            return None;
        }
        self.pictures += 1;
        let image =
            part_charged(&mut self.package, path, 4 * MIB, Some(&mut self.bytes_left)).ok()?;
        let (width, height) = dimensions(path, &image)?;
        let pixels = u64::from(width) * u64::from(height);
        if width == 0
            || height == 0
            || width.max(height) > 8192
            || pixels > 16_000_000
            || pixels > self.pixels_left
        {
            return None;
        }
        self.pixels_left -= pixels;
        let mut decoded = super::native::image(&image, 420, 0).ok()?;
        let uri = decoded["uri"].take();
        let value = uri.as_str()?;
        if !value.starts_with("data:image/png;base64,")
            || value.len() > MAX_PNG_URI
            || value.len() > self.uri_left
        {
            return None;
        }
        self.uri_left -= value.len();
        let mut entry = json!({"kind":"image"});
        entry["uri"] = uri;
        if let Some(alt) = drawing.descendant("docPr").and_then(|n| n.attr("descr")) {
            let label: String = alt.chars().filter(|c| !c.is_control()).take(160).collect();
            if !label.is_empty() && !label.contains(['<', '>']) && !label.contains("://") {
                entry["alt"] = label.into();
            }
        }
        Some(entry)
    }

    fn add(&mut self, p: &mut Paragraph, style: Style, text: &str) {
        if self.truncated || style.hidden || text.is_empty() {
            return;
        }
        let end = text.floor_char_boundary(self.text_left.min(text.len()));
        if end < text.len() {
            self.truncated = true;
        }
        if end == 0 {
            return;
        }
        let s = &text[..end];
        self.text_left -= end;
        if let Some((last, value)) = p.runs.last_mut()
            && *last == style
        {
            value.push_str(s);
        } else if self.runs < MAX_RUNS {
            self.runs += 1;
            p.runs.push((style, s.to_owned()));
        } else {
            self.truncated = true;
        }
    }

    fn emit(&mut self, p: &mut Paragraph) {
        if p.runs.is_empty() {
            return;
        }
        if self.entries.len() >= MAX_BLOCKS {
            self.truncated = true;
            return;
        }
        let runs = p
            .runs
            .drain(..)
            .map(|(style, text)| {
                let mut run = json!({});
                run["text"] = text.into();
                for (key, flag) in [
                    ("bold", style.bold),
                    ("italic", style.italic),
                    ("underline", style.underline),
                ] {
                    if flag == Some(true) {
                        run[key] = true.into();
                    }
                }
                run
            })
            .collect::<Vec<_>>();
        let mut block = json!({"kind":"paragraph","level":p.style.heading.unwrap_or(0)});
        block["runs"] = runs.into();
        if p.style.list == Some(true) {
            block["list"] = "•".into();
            p.style.list = Some(false);
        }
        if p.style.center == Some(true) {
            block["align"] = "center".into();
        }
        self.entries.push(block);
    }

    fn paragraph(&mut self, node: &Node, cell: bool) -> Paragraph {
        let mut style = self.styles.defaults;
        let props = node.child("pPr");
        if let Some(id) = props
            .and_then(|p| p.prop("pStyle"))
            .or(self.styles.paragraph.as_deref())
        {
            self.styles.apply(&mut style, id, 0);
        }
        if let Some(props) = props {
            style.paragraph(props);
        }
        let mut p = Paragraph {
            style,
            runs: Vec::new(),
        };
        self.inline(node, &mut p, style, cell);
        p
    }

    fn inline(&mut self, parent: &Node, p: &mut Paragraph, mut style: Style, cell: bool) {
        if parent.name == "r"
            && let Some(props) = parent.child("rPr")
        {
            if let Some(id) = props.prop("rStyle") {
                self.styles.apply(&mut style, id, 0);
            }
            style.run(props);
        }
        if style.hidden {
            return;
        }
        for child in &parent.children {
            if self.truncated {
                return;
            }
            match child.name.as_str() {
                "r" | "hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple"
                | "sdt" | "sdtContent" | "Choice" | "Fallback" => {
                    self.inline(child, p, style, cell)
                }
                "AlternateContent" => {
                    if let Some(choice) = child.child("Choice").or_else(|| child.child("Fallback"))
                    {
                        self.inline(choice, p, style, cell);
                    }
                }
                "t" => self.add(p, style, &child.value),
                "br" | "cr" => self.add(p, style, "\n"),
                "tab" => self.add(p, style, "\t"),
                "noBreakHyphen" => self.add(p, style, "\u{2011}"),
                "drawing" | "pict" => {
                    let boxes = child.content("txbxContent");
                    if !boxes.is_empty() {
                        for content in boxes {
                            if cell {
                                for text in content.content("p") {
                                    let nested = self.paragraph(text, true);
                                    if !p.runs.is_empty() && !nested.runs.is_empty() {
                                        self.add(p, style, "\n");
                                    }
                                    p.runs.extend(nested.runs);
                                    if self.truncated {
                                        return;
                                    }
                                }
                            } else {
                                self.emit(p);
                                self.blocks(content);
                            }
                            if self.truncated {
                                return;
                            }
                        }
                        continue;
                    }
                    if cell {
                        self.omitted += 1;
                        continue;
                    }
                    self.emit(p);
                    if self.entries.len() >= MAX_BLOCKS {
                        self.truncated = true;
                        return;
                    }
                    if let Some(image) = self.image(child) {
                        self.entries.push(image);
                    } else {
                        self.omitted += 1;
                    }
                }
                // Skip old revisions, field instructions, embedded programs,
                // comments and metadata instead of interpreting them.
                _ => {}
            }
        }
    }

    fn table(&mut self, table: &Node) {
        let mut rows = Vec::new();
        for row in table.content("tr") {
            if row
                .child("trPr")
                .is_some_and(|props| props.child("del").is_some())
            {
                continue;
            }
            let mut cells = Vec::new();
            for cell in row.content("tc") {
                if cell
                    .child("tcPr")
                    .is_some_and(|props| props.child("cellDel").is_some())
                {
                    continue;
                }
                if self.cells >= MAX_CELLS || cells.len() >= 64 {
                    self.truncated = true;
                    break;
                }
                self.cells += 1;
                let mut content = String::new();
                for p in cell.content("p") {
                    let paragraph = self.paragraph(p, true);
                    if !content.is_empty() && !paragraph.runs.is_empty() {
                        content.push('\n');
                    }
                    for (_, value) in paragraph.runs {
                        content.push_str(&value);
                    }
                    if self.truncated {
                        break;
                    }
                }
                cells.push(content);
                if self.truncated {
                    break;
                }
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
            if self.truncated {
                break;
            }
        }
        if !rows.is_empty() {
            self.entries.push(json!({"kind":"table","rows":rows}));
        }
    }

    fn blocks(&mut self, node: &Node) {
        for child in &node.children {
            if self.truncated {
                return;
            }
            if self.entries.len() >= MAX_BLOCKS {
                self.truncated = true;
                return;
            }
            match child.name.as_str() {
                "p" => {
                    let mut p = self.paragraph(child, false);
                    self.emit(&mut p);
                }
                "tbl" => self.table(child),
                "body" | "ins" | "moveTo" | "smartTag" | "customXml" | "sdt" | "sdtContent" => {
                    self.blocks(child)
                }
                "AlternateContent" => {
                    if let Some(choice) = child.child("Choice").or_else(|| child.child("Fallback"))
                    {
                        self.blocks(choice);
                    }
                }
                _ => {}
            }
        }
    }
}

pub(super) fn read(bytes: &[u8]) -> Result<Value> {
    let mut package = super::text::archive(Cursor::new(bytes))?;
    if package.index_for_name("word/document.xml").is_none() {
        return Err(t("缺少 Word 文档正文。", "The Word document body is missing.").into());
    }
    let styles = Styles::load(&mut package)?;
    let links = relationships(&mut package);
    let body = tree(&part(&mut package, "word/document.xml", BODY)?, "document")?;
    let mut preview = Preview {
        package,
        styles,
        links,
        entries: vec![],
        text_left: MAX_TEXT,
        runs: 0,
        cells: 0,
        pictures: 0,
        bytes_left: IMAGE_BYTES,
        pixels_left: IMAGE_PIXELS,
        uri_left: 4 * MIB,
        omitted: 0,
        truncated: false,
    };
    preview.blocks(&body);
    let mut result =
        json!({"kind":"word","truncated":preview.truncated,"omittedImages":preview.omitted});
    result["entries"] = preview.entries.into();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture(xml: &[u8], extra: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated);
        writer.start_file("word/document.xml", options).unwrap();
        writer.write_all(xml).unwrap();
        for &(name, bytes) in extra {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn word_keeps_heading_styles_numbered_paragraphs_emphasis_and_table_cells() {
        let xml = r#"<w:document xmlns:w="urn:word"><w:body>
            <w:p><w:pPr><w:pStyle w:val="24"/></w:pPr>
              <w:r><w:t>计划 &amp; &#x6D77;</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:t>标题</w:t></w:p>
            <w:p><w:pPr><w:numPr><w:numId w:val="4"/></w:numPr></w:pPr>
             <w:r><w:rPr><w:i/><w:u w:val="single"/></w:rPr><w:t>A</w:t><w:tab/><w:t>B</w:t></w:r>
             <w:r><w:br/><w:t xml:space="preserve"> plain</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:t>甲</w:t></w:p><w:p><w:t>乙</w:t></w:p></w:tc>
            <w:tc><w:p><w:r><w:t>丙</w:t></w:r></w:p></w:tc></w:tr>
            <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:t>已删除</w:t></w:p></w:tc></w:tr>
            </w:tbl></w:body></w:document>"#;
        let styles = br#"<w:styles xmlns:w="urn:word">
            <w:style w:styleId="HeadingBase"><w:rPr><w:b/></w:rPr></w:style>
            <w:style w:styleId="24"><w:name w:val="heading 2"/><w:basedOn w:val="HeadingBase"/>
            <w:pPr><w:jc w:val="center"/></w:pPr></w:style></w:styles>"#;
        let doc = read(&fixture(xml.as_bytes(), &[("word/styles.xml", styles)])).unwrap();
        assert_eq!(doc["kind"], "word");
        assert_eq!(doc["truncated"], false);
        let rows = &doc["entries"];
        assert_eq!(
            rows[0],
            json!({"kind":"paragraph","level":2,"align":"center","runs":[{"text":"计划 & 海","bold":true}]})
        );
        assert_eq!(rows[1]["level"], 3);
        assert_eq!(rows[2]["list"], "•");
        assert_eq!(
            rows[2]["runs"],
            json!([{"italic":true,"underline":true,"text":"A\tB"},{"text":"\n plain"}])
        );
        assert_eq!(rows[3], json!({"kind":"table","rows":[["甲\n乙","丙"]]}));
    }

    #[test]
    fn word_excludes_hidden_revision_metadata_field_instructions_and_macros() {
        let xml = br#"<document><body><p>
         <del><r><t>old</t></r></del><moveFrom><r><t>moved</t></r></moveFrom>
         <r><rPr><vanish/></rPr><t>private</t></r>
         <r><rPr><webHidden/></rPr><t>hidden</t></r>
         <r><rPr><rStyle val="secret"/></rPr><t>secret</t></r>
         <r><instrText>shell field</instrText></r>
         <ins><r><t>updated</t></r></ins>
         <hyperlink id="external"><r><t> label</t></r></hyperlink>
         <object><t>object</t></object></p></body></document>"#;
        let styles = br#"<styles><style styleId="hidden"><rPr><vanish/></rPr></style>
          <style styleId="secret"><basedOn val="hidden"/></style></styles>"#;
        let pkg = fixture(
            xml,
            &[
                ("word/styles.xml", styles),
                ("word/vbaProject.bin", b"NOT VISIBLE"),
            ],
        );
        let doc = read(&pkg).unwrap();
        assert_eq!(
            doc["entries"],
            json!([{"kind":"paragraph","level":0,"runs":[{"text":"updated label"}]}])
        );
    }

    #[test]
    fn word_reads_visible_form_fields_and_text_boxes_once() {
        let xml = br#"<document><body>
        <tbl><sdt><sdtPr><tr><tc><p><t>metadata</t></p></tc></tr></sdtPr><sdtContent>
          <tr><tc><p><t>Left</t></p></tc><sdt><sdtContent><tc>
            <sdt><sdtContent><p><r><t>Amount</t></r></p></sdtContent></sdt>
            <ins><p><r><t>120</t></r></p></ins><del><p><r><t>deleted</t></r></p></del>
            <p><r><pict><shape><textbox><txbxContent><p><t>Note</t></p></txbxContent></textbox></shape></pict></r></p>
          </tc></sdtContent></sdt></tr>
        </sdtContent></sdt></tbl>
        <p><r><t>Before</t><drawing><anchor><graphic><graphicData><wsp><txbx>
          <txbxContent><p><r><rPr><b/></rPr><t>Visible</t></r>
            <r><rPr><vanish/></rPr><t>hidden</t></r></p>
            <del><p><t>deleted</t></p></del></txbxContent>
        </txbx></wsp></graphicData></graphic></anchor></drawing><t>After</t></r></p>
        <p><r><rPr><vanish/></rPr><drawing><txbxContent><p><t>secret</t></p></txbxContent></drawing></r></p>
        </body></document>"#;
        let doc = read(&fixture(xml, &[])).unwrap();
        assert_eq!(doc["omittedImages"], 0);
        assert_eq!(
            doc["entries"],
            json!([
                {"kind":"table","rows":[["Left","Amount\n120\nNote"]]},
                {"kind":"paragraph","level":0,"runs":[{"text":"Before"}]},
                {"kind":"paragraph","level":0,"runs":[{"text":"Visible","bold":true}]},
                {"kind":"paragraph","level":0,"runs":[{"text":"After"}]}
            ])
        );
    }

    #[test]
    fn word_uses_local_relationships_and_reencodes_embedded_images() {
        let mut image = Vec::new();
        {
            let mut png = png::Encoder::new(&mut image, 2, 1);
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            png.write_header()
                .unwrap()
                .write_image_data(&[255; 8])
                .unwrap();
        }
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
        let links = format!(
            r#"<Relationships>
           <Relationship Id="r1" Type="{rel}" Target="media/test.png"/>
           <Relationship Id="r2" Type="{rel}" TargetMode="External" Target="https://example.invalid/photo.png"/>
           <Relationship Id="r3" Type="{rel}" Target="media/fake.png"/>
           <Relationship Id="r4" Type="{rel}" Target="media/test.png"/>
           <Relationship Id="r4" Type="{rel}" Target="media/test.png"/>
           </Relationships>"#
        );
        let xml = br#"<document><body><p><r><t>Before</t>
           <drawing><docPr descr="Chart"/><blip embed="r1"/></drawing>
           <drawing><blip embed="r2"/></drawing><drawing><blip embed="r3"/></drawing>
           <drawing><blip embed="r4"/></drawing><drawing><blip link="r2" embed="r1"/></drawing>
           <t>After</t></r></p></body></document>"#;
        let doc = read(&fixture(
            xml,
            &[
                ("word/_rels/document.xml.rels", links.as_bytes()),
                ("word/media/test.png", &image),
                ("word/media/fake.png", b"<svg/>"),
            ],
        ))
        .unwrap();
        let blocks = doc["entries"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["runs"][0]["text"], "Before");
        assert_eq!(blocks[1]["kind"], "image");
        assert_eq!(blocks[1]["alt"], "Chart");
        let uri = blocks[1]["uri"].as_str().unwrap();
        assert!(uri.starts_with("data:image/png;base64,iVBOR") && uri.len() <= MAX_PNG_URI);
        assert_eq!(blocks[2]["runs"][0]["text"], "After");
        assert_eq!(doc["omittedImages"], 4);
        assert!(!doc.to_string().contains("example.invalid"));
        for invalid in [
            "../image.png",
            "media/../outside.jpg",
            "media/file.png:stream",
            r"media\file.png",
            "media/PIC.svg",
            "media/%2e%2e%2fimg.jpg",
            "https://example.invalid/a.png",
        ] {
            assert!(media_path(invalid).is_none());
        }
    }

    #[test]
    fn word_rejects_malformed_or_unbounded_markup_and_limits_the_view() {
        for bad in [
            "<document><p>",
            "<document><p><t>&bogus;</t></p></document>",
            "<!DOCTYPE document SYSTEM 'file:///none'><document/>",
            "<document/><document/>",
        ] {
            assert!(read(&fixture(bad.as_bytes(), &[])).is_err());
        }
        let nested = format!(
            "<document>{}{}</document>",
            "<p>".repeat(70),
            "</p>".repeat(70)
        );
        assert!(read(&fixture(nested.as_bytes(), &[])).is_err());
        let text = format!(
            "<document><p><t>{}</t></p></document>",
            "海".repeat(MAX_TEXT / 3 + 2)
        );
        let doc = read(&fixture(text.as_bytes(), &[])).unwrap();
        assert_eq!(doc["truncated"], true);
        assert_eq!(
            doc["entries"][0]["runs"][0]["text"].as_str().unwrap().len(),
            MAX_TEXT / 3 * 3
        );
        let many = format!(
            "<document>{}</document>",
            "<p><t>ok</t></p>".repeat(MAX_BLOCKS + 1)
        );
        let doc = read(&fixture(many.as_bytes(), &[])).unwrap();
        assert_eq!(doc["truncated"], true);
        assert_eq!(doc["entries"].as_array().unwrap().len(), MAX_BLOCKS);
        let huge = fixture(&vec![b' '; BODY + 1], &[]);
        assert_eq!(read(&huge).unwrap_err(), body_limit());
    }
}
