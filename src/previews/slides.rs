//! Read one PresentationML slide in its package order. Only bounded geometry,
//! plain text and sanitized raster images are sent to the preview surface.
//! All coordinates and font sizes use points (12,700 EMU per point).
use super::{
    ooxml::{self, Images, MIB, Node, Package},
    picture, text,
};
use crate::i18n::t;
use serde_json::{Value, json};
use std::{collections::HashMap, io::Cursor};

pub(super) mod paint;
type Result<T> = std::result::Result<T, String>;
const MAX_ITEMS: usize = 1024;
const MAX_RUNS: usize = 8192;
const MAX_PAGES: usize = 10_000;
const EMU: f64 = 12_700.0;
const EXTRA: &[&str] = &[
    "x",
    "y",
    "cx",
    "cy",
    "idx",
    "w",
    "h",
    "sz",
    "b",
    "i",
    "u",
    "rot",
    "algn",
    "anchor",
    "prst",
    "lIns",
    "tIns",
    "rIns",
    "bIns",
    "flipH",
    "flipV",
    "hidden",
    "lastClr",
    "l",
    "t",
    "r",
    "char",
    "lvl",
    "showMasterSp",
];

fn invalid() -> String {
    t(
        "无法安全读取此演示文稿，请使用 PowerPoint 打开。",
        "This presentation could not be read safely. Open it in PowerPoint.",
    )
    .into()
}

fn xml(pkg: &mut Package<'_>, name: &str, root: &str, limit: usize) -> Result<Node> {
    let bytes = ooxml::part_charged(pkg, name, limit, None).map_err(|_| invalid())?;
    ooxml::tree(&bytes, root, EXTRA).map_err(|_| invalid())
}

type Links = HashMap<String, (String, String)>;
// Relationships stay inside ppt/. Only a part of the expected type is
// accepted for each hop. In particular, never expand an external target.
fn resolve(base: &str, target: &str) -> Option<String> {
    if target.is_empty()
        || target.len() > 1024
        || target.starts_with("//")
        || target.contains(['\\', ':', '?', '#', '%'])
        || target.chars().any(char::is_control)
    {
        return None;
    }
    let mut parts = if target.starts_with('/') {
        vec![]
    } else {
        base.split('/').collect()
    };
    for seg in target.trim_start_matches('/').split('/') {
        match seg {
            "" => return None,
            "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(seg),
        }
    }
    let path = parts.join("/");
    path.starts_with("ppt/").then_some(path)
}
fn links(pkg: &mut Package<'_>, path: &str) -> Result<Links> {
    let (base, file) = path.rsplit_once('/').ok_or_else(invalid)?;
    let key = format!("{base}/_rels/{file}.rels");
    if pkg.index_for_name(&key).is_none() {
        return Ok(Links::new());
    }
    let root = xml(pkg, &key, "Relationships", 3 * MIB)?;
    let mut out = Links::new();
    for rel in root.children.iter().filter(|r| r.name == "Relationship") {
        let Some(id) = rel.attr("Id").filter(|s| !s.is_empty() && s.len() <= 128) else {
            continue;
        };
        let pair = (|| {
            if !matches!(rel.attr("TargetMode"), None | Some("Internal")) {
                return None;
            }
            let kind = rel.attr("Type")?;
            let kind = kind
                .strip_prefix(
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/",
                )
                .or_else(|| {
                    kind.strip_prefix("http://purl.oclc.org/ooxml/officeDocument/relationships/")
                })?;
            let target = resolve(base, rel.attr("Target")?)?;
            match kind {
                "slide" | "slideLayout" | "slideMaster" | "theme" if target.ends_with(".xml") => (),
                "image"
                    if target.starts_with("ppt/media/")
                        && target.rsplit_once('.').is_some_and(|(_, ext)| {
                            matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpeg" | "jpg")
                        }) =>
                {
                    ()
                }
                _ => return None,
            }
            Some((kind.to_owned(), target))
        })()
        .unwrap_or_default();
        if out.insert(id.to_owned(), pair).is_some() {
            return Err(invalid());
        }
    }
    Ok(out)
}
fn first(links: &Links, kind: &str) -> Option<String> {
    links
        .values()
        .filter(|(k, _)| k == kind)
        .map(|(_, path)| path)
        .min()
        .cloned()
}

fn finite(n: &Node, name: &str) -> Option<f64> {
    n.attr(name)?
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && x.abs() < 1e12)
}
fn pt(n: &Node, name: &str) -> Option<f64> {
    finite(n, name).map(|v| (v / EMU).clamp(-8192., 8192.))
}
fn yes(n: &Node, key: &str) -> bool {
    matches!(n.attr(key), Some("1" | "true" | "on"))
}
fn rgb(value: &str) -> Option<String> {
    (value.len() == 6 && value.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", value.to_ascii_uppercase()))
}
type Theme = HashMap<String, String>;
fn theme(pkg: &mut Package<'_>, path: Option<String>) -> Theme {
    let mut colors = Theme::new();
    if let Some(path) = path
        && let Ok(root) = xml(pkg, &path, "theme", MIB)
        && let Some(scheme) = root.descendant("clrScheme")
    {
        for n in scheme.children.iter().take(16) {
            if let Some(c) = n
                .prop("srgbClr")
                .or_else(|| n.child("sysClr")?.attr("lastClr"))
                .and_then(rgb)
            {
                colors.insert(n.name.clone(), c);
            }
        }
    }
    colors
}
fn color(node: &Node, theme: &Theme) -> Option<String> {
    if let Some(s) = node
        .prop("srgbClr")
        .or_else(|| node.child("sysClr")?.attr("lastClr"))
    {
        return rgb(s);
    }
    let name = match node.prop("schemeClr")? {
        "bg1" => "lt1",
        "bg2" => "lt2",
        "tx1" => "dk1",
        "tx2" => "dk2",
        v => v,
    };
    if let Some(c) = theme.get(name) {
        return Some(c.clone());
    }
    let fallback = match name {
        "lt1" => "FFFFFF",
        "dk1" => "000000",
        "lt2" => "E7E6E6",
        "dk2" => "44546A",
        "accent1" => "4472C4",
        "accent2" => "ED7D31",
        "accent3" => "A5A5A5",
        "accent4" => "FFC000",
        "accent5" => "5B9BD5",
        "accent6" => "70AD47",
        _ => return None,
    };
    rgb(fallback)
}
fn fill(style: &Node, theme: &Theme) -> Option<String> {
    color(style.child("solidFill")?, theme)
}
fn background(node: &Node, theme: &Theme) -> Option<String> {
    let b = node.child("cSld")?.child("bg")?;
    b.child("bgPr")
        .and_then(|n| fill(n, theme))
        .or_else(|| color(b.child("bgRef")?, theme))
}
fn shape_type(n: &Node) -> Option<&Node> {
    n.children
        .iter()
        .find(|v| v.name.starts_with("nv"))?
        .child("nvPr")?
        .child("ph")
}
fn tree(n: &Node) -> Option<&Node> {
    n.child("cSld")?.child("spTree")
}
fn placeholder<'a>(layout: Option<&'a Node>, ph: &Node) -> Option<&'a Node> {
    let id = ph.attr("idx").unwrap_or("0");
    let kind = ph.attr("type").unwrap_or("obj");
    let shapes = tree(layout?)?.children.iter().take(256);
    shapes
        .clone()
        .find(|n| shape_type(n).is_some_and(|v| v.attr("idx").unwrap_or("0") == id))
        .or_else(|| {
            shapes
                .into_iter()
                .find(|n| shape_type(n).is_some_and(|v| v.attr("type") == Some(kind)))
        })
}
fn transform(n: &Node) -> Option<&Node> {
    n.child("spPr")
        .or_else(|| n.child("grpSpPr"))
        .unwrap_or(n)
        .child("xfrm")
}
#[derive(Copy, Clone)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
impl Rect {
    fn place(&self, item: &mut Value) {
        item["x"] = self.x.into();
        item["y"] = self.y.into();
        item["w"] = self.w.into();
        item["h"] = self.h.into();
    }
    fn read(self, tr: &Node) -> Option<Self> {
        let off = tr.child("off")?;
        let ext = tr.child("ext")?;
        Some(Self {
            x: (self.x + pt(off, "x")? * self.w).clamp(-8192., 8192.),
            y: (self.y + pt(off, "y")? * self.h).clamp(-8192., 8192.),
            w: (pt(ext, "cx")? * self.w).clamp(0., 8192.),
            h: (pt(ext, "cy")? * self.h).clamp(0., 8192.),
        })
    }
    fn group(self, tr: &Node) -> Option<Self> {
        let r = self.read(tr)?;
        let off = tr.child("chOff")?;
        let ext = tr.child("chExt")?;
        let w = (r.w / pt(ext, "cx")?.max(0.01)).clamp(0.001, 100.);
        let h = (r.h / pt(ext, "cy")?.max(0.01)).clamp(0.001, 100.);
        Some(Self {
            x: r.x - pt(off, "x")? * w,
            y: r.y - pt(off, "y")? * h,
            w,
            h,
        })
    }
}

struct Page<'a> {
    package: Package<'a>,
    theme: Theme,
    width: f64,
    height: f64,
    background: String,
    images: Images,
    items: Vec<Value>,
    omitted: usize,
    truncated: bool,
    remaining: usize,
    runs: usize,
    paragraphs: usize,
}
impl Page<'_> {
    fn paragraphs(&mut self, body: &Node, base: f64, center: bool, fg: &str) -> Vec<Value> {
        let mut result = vec![];
        for p in body.children.iter().filter(|c| c.name == "p") {
            if self.paragraphs >= 2048 || self.remaining == 0 || self.runs >= MAX_RUNS {
                self.truncated = true;
                break;
            }
            self.paragraphs += 1;
            let props = p.child("pPr");
            let defaults = props
                .and_then(|s| s.child("defRPr"))
                .or_else(|| body.child("lstStyle")?.child("lvl1pPr")?.child("defRPr"));
            let align = match props.and_then(|s| s.attr("algn")) {
                Some("ctr") => "center",
                Some("r") => "right",
                None if center => "center",
                _ => "left",
            };
            let mut runs = vec![];
            for r in &p.children {
                let value = match r.name.as_str() {
                    "r" | "fld" => r.child("t").map(|t| t.value.as_str()).unwrap_or_default(),
                    "br" => "\n",
                    "t" => &r.value,
                    _ => continue,
                };
                if value.is_empty() {
                    continue;
                }
                if self.remaining == 0 || self.runs >= MAX_RUNS {
                    self.truncated = true;
                    break;
                }
                let end = value.floor_char_boundary(self.remaining.min(value.len()));
                if end < value.len() {
                    self.truncated = true;
                }
                self.remaining -= end;
                self.runs += 1;
                let style = r.child("rPr");
                let text = &value[..end];
                let attr = |key| {
                    style
                        .and_then(|n| n.attr(key))
                        .or_else(|| defaults?.attr(key))
                };
                let flag = |key| matches!(attr(key), Some("true" | "1" | "on"));
                let size = attr("sz")
                    .and_then(|s| s.parse::<u32>().ok())
                    .map_or(base, |v| (v as f64 / 100.).clamp(1., 400.));
                let color = style
                    .and_then(|s| fill(s, &self.theme))
                    .or_else(|| fill(defaults?, &self.theme));
                let mut run = json!({"text":text,"size":size,"bold":flag("b"),"italic":flag("i"),
                    "underline":!matches!(attr("u"),None|Some("0"|"false"|"none")),"color":color.as_deref().unwrap_or(fg)});
                if runs.is_empty() && props.and_then(|s| s.child("buChar")).is_some() {
                    run["text"] = format!("• {text}").into();
                }
                runs.push(run);
            }
            result.push(json!({"align":align,"runs":runs}));
        }
        result
    }

    fn draw_image(&mut self, node: &Node, rels: &Links, rect: Rect) -> Option<Value> {
        let blip = node.child("blip")?;
        if blip.attr("link").is_some() {
            return None;
        }
        let (kind, path) = rels.get(blip.attr("embed")?)?;
        if kind != "image" {
            return None;
        }
        let edge = (rect.w.max(rect.h) * 2.).clamp(240., 1024.) as u32;
        let src = self.images.decode(&mut self.package, path, edge, 2 * MIB)?;
        let crop = ["l", "t", "r", "b"].map(|k| {
            node.child("srcRect")
                .and_then(|s| finite(s, k))
                .unwrap_or(0.)
                .clamp(0., 99_999.)
                / 1000.
        });
        let mut result = json!({"kind":"image","crop":crop,"alt":""});
        result["src"] = src;
        rect.place(&mut result);
        Some(result)
    }

    fn table(&mut self, table: &Node, rect: Rect) {
        let cols: Vec<_> = table
            .child("tblGrid")
            .into_iter()
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "gridCol")
            .map(|n| pt(n, "w").unwrap_or(1.).max(0.1))
            .collect();
        let rows: Vec<_> = table.children.iter().filter(|r| r.name == "tr").collect();
        if cols.is_empty() || rows.is_empty() {
            self.truncated = true;
            return;
        }
        let total_w = cols.iter().sum::<f64>();
        let total_h = rows
            .iter()
            .map(|r| pt(r, "h").unwrap_or(1.).max(0.1))
            .sum::<f64>();
        let mut y = rect.y;
        for (idx, row) in rows.iter().enumerate() {
            let mut x = rect.x;
            let h = rect.h * pt(row, "h").unwrap_or(1.).max(0.1) / total_h;
            for (cell, width) in row.children.iter().filter(|c| c.name == "tc").zip(&cols) {
                if self.items.len() >= MAX_ITEMS {
                    self.truncated = true;
                    return;
                }
                let w = rect.w * width / total_w;
                let bg = cell.child("tcPr").and_then(|p| fill(p, &self.theme));
                let bg = bg
                    .as_deref()
                    .unwrap_or(if idx == 0 { "#DFEAF6" } else { "#FFFFFF" });
                let paragraphs = cell
                    .child("txBody")
                    .map(|n| self.paragraphs(n, 14., false, contrast(bg)))
                    .unwrap_or_default();
                self.items.push(json!({"kind":"shape","shape":"rect","x":x,"y":y,"w":w,"h":h,"padding":[2,4,2,4],
                    "fill":bg,"stroke":"#B6C2CB","strokeWidth":0.75,"rotation":0,"vAlign":"middle","paragraphs":paragraphs}));
                x += w;
            }
            y += h;
        }
    }

    fn draw(
        &mut self,
        group: &Node,
        rels: &Links,
        layout: Option<&Node>,
        master: Option<&Node>,
        parent: Rect,
        decorations: bool,
    ) {
        for n in &group.children {
            if self.items.len() >= MAX_ITEMS {
                self.truncated = true;
                break;
            }
            if n.children
                .iter()
                .find(|v| v.name.starts_with("nv"))
                .and_then(|s| s.child("cNvPr"))
                .is_some_and(|v| yes(v, "hidden"))
            {
                continue;
            }
            if n.name == "grpSp" {
                let r = transform(n)
                    .and_then(|tr| parent.group(tr))
                    .unwrap_or(parent);
                self.draw(n, rels, layout, master, r, decorations);
                continue;
            }
            if !matches!(n.name.as_str(), "pic" | "cxnSp" | "sp" | "graphicFrame") {
                continue;
            }
            let ph = shape_type(n);
            if decorations && ph.is_some() {
                continue;
            }
            let inherited = ph.and_then(|p| placeholder(layout, p));
            let master_shape = inherited
                .and_then(shape_type)
                .or(ph)
                .and_then(|p| placeholder(master, p));
            let tr = transform(n)
                .or_else(|| inherited.and_then(transform))
                .or_else(|| master_shape.and_then(transform));
            let kind = ph
                .and_then(|p| p.attr("type"))
                .or_else(|| shape_type(inherited?)?.attr("type"))
                .unwrap_or("");
            let title = matches!(kind, "title" | "ctrTitle");
            let center = matches!(kind, "ctrTitle" | "subTitle");
            let rect = tr.and_then(|s| parent.read(s)).unwrap_or_else(|| {
                let (y, h) = match kind {
                    "title" => (0.04, 0.17),
                    "ctrTitle" => (0.26, 0.23),
                    "subTitle" => (0.51, 0.23),
                    "ftr" | "dt" | "sldNum" => (0.90, 0.08),
                    _ => (0.23, 0.62),
                };
                Rect {
                    x: self.width * 0.06,
                    y: self.height * y,
                    w: self.width * 0.88,
                    h: self.height * h,
                }
            });
            if n.name == "graphicFrame" {
                if let Some(table) = n
                    .child("graphic")
                    .and_then(|g| g.child("graphicData"))
                    .and_then(|d| d.child("tbl"))
                {
                    self.table(table, rect);
                } else {
                    self.truncated = true;
                }
                continue;
            }
            let pr = n.child("spPr");
            let image = n.child("blipFill").or_else(|| pr?.child("blipFill"));
            let mut item = if let Some(image) = image {
                if let Some(img) = self.draw_image(image, rels, rect) {
                    img
                } else {
                    self.omitted += 1;
                    self.truncated = true;
                    continue;
                }
            } else {
                let shape = match pr.and_then(|s| s.child("prstGeom")?.attr("prst")) {
                    Some("ellipse") => "ellipse",
                    Some("roundRect") => "roundRect",
                    Some("line") => "line",
                    _ if n.name == "cxnSp" => "line",
                    _ => "rect",
                };
                let style = n.child("style");
                let color_ref = |kind: &str| {
                    let reference = style?.child(kind)?;
                    if reference.attr("idx") == Some("0") {
                        return None;
                    }
                    color(reference, &self.theme)
                };
                let bg = pr.and_then(|s| fill(s, &self.theme)).or_else(|| {
                    if pr?.child("noFill").is_some() {
                        None
                    } else {
                        color_ref("fillRef")
                    }
                });
                let outline = pr.and_then(|p| p.child("ln"));
                let stroke = outline.and_then(|ln| fill(ln, &self.theme)).or_else(|| {
                    if outline.is_some_and(|l| l.child("noFill").is_some()) {
                        None
                    } else {
                        color_ref("lnRef")
                    }
                });
                let stroke_width = outline
                    .and_then(|s| pt(s, "w"))
                    .unwrap_or(1.)
                    .clamp(0., 36.);
                let body = n.child("txBody");
                let props = body.and_then(|s| s.child("bodyPr"));
                let valign = match props.and_then(|p| p.attr("anchor")) {
                    Some("ctr") => "middle",
                    Some("b") => "bottom",
                    None if title => "middle",
                    _ => "top",
                };
                let padding = [("tIns", 3.6), ("rIns", 7.2), ("bIns", 3.6), ("lIns", 7.2)]
                    .map(|(k, d)| props.and_then(|n| pt(n, k)).unwrap_or(d).clamp(0., 512.));
                let fg = color_ref("fontRef")
                    .unwrap_or_else(|| contrast(bg.as_deref().unwrap_or(&self.background)).into());
                let size = if title { 32. } else { 18. };
                let paragraphs = body
                    .map(|b| self.paragraphs(b, size, center, &fg))
                    .unwrap_or_default();
                if paragraphs.is_empty() && bg.is_none() && stroke.is_none() {
                    continue;
                }
                let mut item = json!({"kind":"shape","shape":shape,"fill":bg,"stroke":stroke,"strokeWidth":stroke_width,
                    "vAlign":valign,"padding":padding,"paragraphs":paragraphs});
                rect.place(&mut item);
                item
            };
            item["rotation"] = tr
                .and_then(|t| finite(t, "rot"))
                .map_or(0., |f| (f / 60000.) % 360.)
                .into();
            item["flipH"] = tr.is_some_and(|s| yes(s, "flipH")).into();
            item["flipV"] = tr.is_some_and(|s| yes(s, "flipV")).into();
            self.items.push(item);
        }
    }
}

fn contrast(hex: &str) -> &'static str {
    let rgb = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0xffffff);
    if (rgb >> 16) * 299 + ((rgb >> 8) & 255) * 587 + (rgb & 255) * 114 > 140_000 {
        "#182434"
    } else {
        "#FFFFFF"
    }
}

fn slide_list(
    pkg: &mut Package<'_>,
    requested: u32,
) -> Result<(String, u32, usize, f64, f64, Option<String>)> {
    let name = "ppt/presentation.xml";
    let doc = xml(pkg, name, "presentation", 3 * MIB)?;
    let ids = doc.child("sldIdLst").ok_or_else(invalid)?;
    let count = ids.children.iter().filter(|n| n.name == "sldId").count();
    if !(1..=MAX_PAGES).contains(&count) {
        return Err(invalid());
    }
    let page = requested.min(count as u32 - 1);
    let node = ids
        .children
        .iter()
        .filter(|n| n.name == "sldId")
        .nth(page as usize)
        .ok_or_else(invalid)?;
    let id = node
        .attr("relId")
        .or_else(|| node.attr("id"))
        .ok_or_else(invalid)?;
    let refs = links(pkg, name)?;
    let path = refs
        .get(id)
        .filter(|(kind, _)| kind == "slide")
        .ok_or_else(invalid)?
        .1
        .clone();
    let size = doc.child("sldSz");
    let dim = |key, default| {
        size.and_then(|n| pt(n, key))
            .filter(|v| *v >= 1.)
            .unwrap_or(default)
    };
    Ok((
        path,
        page,
        count,
        dim("cx", 960.),
        dim("cy", 540.),
        first(&refs, "theme"),
    ))
}

fn related(pkg: &mut Package<'_>, rels: &Links, kind: &str, root: &str) -> (Option<Node>, Links) {
    let Some(path) = first(rels, kind) else {
        return Default::default();
    };
    let doc = xml(pkg, &path, root, 2 * MIB).ok();
    (doc, links(pkg, &path).unwrap_or_default())
}

pub(super) fn read(bytes: &[u8], requested: u32) -> Result<Value> {
    let mut pkg = text::archive(Cursor::new(bytes)).map_err(|_| invalid())?;
    let (path, page, count, width, height, theme_path) = slide_list(&mut pkg, requested)?;
    let doc = xml(&mut pkg, &path, "sld", 6 * MIB)?;
    let refs = links(&mut pkg, &path)?;
    let (layout, layout_refs) = related(&mut pkg, &refs, "slideLayout", "sldLayout");
    let (master, master_refs) = related(&mut pkg, &layout_refs, "slideMaster", "sldMaster");
    let colors = theme(&mut pkg, first(&master_refs, "theme").or(theme_path));
    let layers = [
        (Some(&doc), &refs),
        (layout.as_ref(), &layout_refs),
        (master.as_ref(), &master_refs),
    ];
    let mut art = Page {
        package: pkg,
        width,
        height,
        background: "#FFFFFF".into(),
        theme: colors,
        images: Images::default(),
        items: vec![],
        omitted: 0,
        truncated: false,
        remaining: 256 * 1024,
        paragraphs: 0,
        runs: 0,
    };
    for (layer, rels) in layers {
        let Some(slide) = layer else { continue };
        if let Some(color) = background(slide, &art.theme) {
            art.background = color;
            break;
        }
        if let Some(img) = slide
            .child("cSld")
            .and_then(|s| s.child("bg")?.child("bgPr")?.child("blipFill"))
        {
            if let Some(bg) = art.draw_image(
                img,
                rels,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: width,
                    h: height,
                },
            ) {
                art.items.push(bg);
            } else {
                art.omitted += 1;
                art.truncated = true;
            }
            break;
        }
    }
    let unit = Rect {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };
    let master_visible = |n: &Node| !matches!(n.attr("showMasterSp"), Some("false" | "0" | "off"));
    if master_visible(&doc) {
        if layout.as_ref().is_none_or(master_visible)
            && let Some(t) = master.as_ref().and_then(tree)
        {
            art.draw(t, &master_refs, None, None, unit, true);
        }
        if let Some(t) = layout.as_ref().and_then(tree) {
            art.draw(t, &layout_refs, None, None, unit, true);
        }
    }
    art.draw(
        tree(&doc).ok_or_else(invalid)?,
        &refs,
        layout.as_ref(),
        master.as_ref(),
        unit,
        false,
    );
    let mut result = json!({"kind":"slides","width":width,"height":height,"background":art.background,
       "page":page,"pageCount":count,"officeStamp":picture::fingerprint(bytes),
       "truncated":art.truncated,"omittedImages":art.omitted});
    result["items"] = Value::Array(art.items);
    Ok(result)
}

#[cfg(test)]
mod tests;
