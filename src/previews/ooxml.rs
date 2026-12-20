//! Bounded OOXML ZIP parts, XML nodes and internal raster images.
//! Only read named entries in memory. No filesystem or network resolution.
use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity, events::Event};
use serde_json::Value;
use std::io::{Cursor, Read};
use zip::{CompressionMethod, ZipArchive};

pub(super) type Package<'a> = ZipArchive<Cursor<&'a [u8]>>;
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub(super) enum Error {
    Invalid,
    TooLarge,
    Dtd,
}

pub(super) const MIB: usize = 1024 * 1024;
const MAX_PICTURES: usize = 16;
const IMAGE_BYTES: usize = 12 * MIB;
const IMAGE_PIXELS: u64 = 32_000_000;

// Office ZIP members use Store or Deflate. Bound actual output even if the
// sizes in the directory are forged. Never extract a path to disk.
pub(super) fn part_charged(
    package: &mut Package<'_>,
    name: &str,
    limit: usize,
    budget: Option<&mut usize>,
) -> Result<Vec<u8>> {
    let file = package.by_name(name).map_err(|_| Error::Invalid)?;
    if !file.is_file()
        || file.encrypted()
        || !matches!(
            file.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Err(Error::Invalid);
    }
    let too_big = || Error::TooLarge;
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
        .map_err(|_| Error::Invalid)?;
    if bytes.len() > limit {
        return Err(too_big());
    }
    if size != bytes.len() {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

#[derive(Default)]
pub(super) struct Node {
    pub name: String,
    attrs: Vec<(String, String)>,
    pub value: String,
    pub children: Vec<Node>,
}
impl Node {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, v)| v.as_str())
    }
    pub fn child(&self, key: &str) -> Option<&Self> {
        self.children.iter().find(|n| n.name == key)
    }
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.child(key)?.attr("val")
    }
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.child(key)
            .map(|n| !matches!(n.attr("val"), Some("0" | "false" | "off" | "none")))
    }
    pub fn descendant(&self, key: &str) -> Option<&Self> {
        if self.name == key {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.descendant(key))
    }
}

// Collect one bounded XML part at a time. Attributes are retained only when
// needed for formatting or an internal media reference. No DTD expansion.
pub(super) fn tree(bytes: &[u8], expected: &str, extra: &[&str]) -> Result<Node> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Node::default()];
    let mut elements = 0usize;
    for _ in 0..600_000 {
        let event = reader.read_event().map_err(|_| Error::Invalid)?;
        let depth = stack.len();
        let current = stack.last_mut().ok_or(Error::Invalid)?;
        match event {
            Event::Start(e) => {
                elements += 1;
                if elements > 120_000 || depth > 64 || e.name().as_ref().len() > 256 {
                    return Err(Error::Invalid);
                }
                let mut node = Node {
                    name: std::str::from_utf8(e.local_name().as_ref())
                        .map_err(|_| Error::Invalid)?
                        .to_owned(),
                    ..Node::default()
                };
                for (i, attr) in e.attributes().enumerate() {
                    if i >= 96 {
                        return Err(Error::Invalid);
                    }
                    let a = attr.map_err(|_| Error::Invalid)?;
                    let key = a.key.local_name();
                    let key = std::str::from_utf8(key.as_ref()).map_err(|_| Error::Invalid)?;
                    if !extra.contains(&key)
                        && !matches!(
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
                        )
                    {
                        continue;
                    }
                    if a.value.len() > 4096 {
                        if key == "descr" {
                            continue;
                        }
                        return Err(Error::Invalid);
                    }
                    let value = a
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| Error::Invalid)?;
                    // PresentationML uses both numeric id and a qualified relationship id.
                    let key = if key == "id" && !extra.is_empty() && a.key.prefix().is_some() {
                        "relId"
                    } else {
                        key
                    };
                    node.attrs.push((key.into(), value.into_owned()));
                }
                stack.push(node);
            }
            Event::Text(e) if current.name == "t" => {
                current.value.push_str(
                    &e.xml_content(XmlVersion::Implicit1_0)
                        .map_err(|_| Error::Invalid)?,
                );
            }
            Event::CData(e) if current.name == "t" => {
                current.value.push_str(
                    &e.xml_content(XmlVersion::Implicit1_0)
                        .map_err(|_| Error::Invalid)?,
                );
            }
            Event::GeneralRef(r) if current.name == "t" => {
                if let Some(ch) = r.resolve_char_ref().map_err(|_| Error::Invalid)? {
                    current.value.push(ch);
                } else {
                    let entity = r.decode().map_err(|_| Error::Invalid)?;
                    current
                        .value
                        .push_str(resolve_xml_entity(&entity).ok_or(Error::Invalid)?);
                }
            }
            Event::End(_) => {
                let finished = stack.pop().ok_or(Error::Invalid)?;
                stack
                    .last_mut()
                    .ok_or(Error::Invalid)?
                    .children
                    .push(finished);
            }
            Event::DocType(_) => return Err(Error::Dtd),
            Event::Eof => {
                if depth != 1 || current.children.len() != 1 {
                    return Err(Error::Invalid);
                }
                let document = current.children.pop().ok_or(Error::Invalid)?;
                if document.name != expected {
                    return Err(Error::Invalid);
                }
                return Ok(document);
            }
            _ => {}
        }
    }
    Err(Error::Invalid)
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

pub(super) struct Images {
    pictures: usize,
    bytes_left: usize,
    pixels_left: u64,
    uri_left: usize,
}
impl Default for Images {
    fn default() -> Self {
        Self {
            pictures: 0,
            bytes_left: IMAGE_BYTES,
            pixels_left: IMAGE_PIXELS,
            uri_left: 4 * MIB,
        }
    }
}
impl Images {
    pub fn decode(
        &mut self,
        package: &mut Package<'_>,
        path: &str,
        edge: u32,
        max_uri: usize,
    ) -> Option<Value> {
        if self.pictures >= MAX_PICTURES || self.bytes_left == 0 || self.uri_left == 0 {
            return None;
        }
        self.pictures += 1;
        let image = part_charged(package, path, 4 * MIB, Some(&mut self.bytes_left)).ok()?;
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
        let mut decoded = super::native::image(&image, edge, 0).ok()?;
        let uri = decoded["uri"].take();
        let value = uri.as_str()?;
        if !value.starts_with("data:image/png;base64,")
            || value.len() > max_uri
            || value.len() > self.uri_left
        {
            return None;
        }
        self.uri_left -= value.len();
        Some(uri)
    }
}
