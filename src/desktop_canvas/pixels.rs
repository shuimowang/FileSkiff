//! Immutable, premultiplied icon tiles. Positions are relative to the
//! virtual desktop in physical pixels. No wallpaper data is copied here.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc};
use windows_sys::Win32::Foundation::RECT;

#[cfg(test)]
mod tests;

const MAX_TILES: usize = 4096;
const MAX_EDGE: u32 = 1024;
const MAX_PIXELS: usize = 32 * 1024 * 1024;
// Alpha zero is a hole in a layered window's hit map. Preserve the ability
// to right-click or double-click the empty pixels even inside an icon tile.
pub(super) const CLEAR: u32 = 0x01000000;

struct Tile {
    width: i32,
    height: i32,
    pixels: Vec<u32>,
}

fn premultiply(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let scale = |v: u8| (u32::from(v) * u32::from(a) + 127) / 255;
    (u32::from(a) << 24) | (scale(r) << 16) | (scale(g) << 8) | scale(b)
}

fn over(top: u32, bottom: u32) -> u32 {
    match top >> 24 {
        0 => bottom,
        255 => top,
        alpha => {
            let inv = 255 - alpha;
            let channel = |shift: u32| ((((bottom >> shift) & 255) * inv + 127) / 255) << shift;
            top + (channel(24) | channel(16) | channel(8) | channel(0))
        }
    }
}

impl Tile {
    fn decode(source: &str) -> Option<Self> {
        let url = source.strip_prefix("data:image/png;base64,")?;
        if url.len() > 4 << 20 {
            return None;
        }
        let bytes = STANDARD.decode(url).ok()?;
        let mut decoder =
            png::Decoder::new_with_limits(bytes.as_slice(), png::Limits { bytes: 8 << 20 });
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let info = decoder.read_header_info().ok()?;
        if !(1..=MAX_EDGE).contains(&info.width)
            || !(1..=MAX_EDGE).contains(&info.height)
            || info.animation_control.is_some()
        {
            return None;
        }
        let mut reader = decoder.read_info().ok()?;
        let n = reader.output_buffer_size();
        if n > 4 * MAX_EDGE as usize * MAX_EDGE as usize {
            return None;
        }
        let mut dst = vec![0; n];
        let output = reader.next_frame(&mut dst).ok()?;
        if output.bit_depth != png::BitDepth::Eight {
            return None;
        }
        let channels = output.color_type.samples();
        let mut pixels = Vec::with_capacity(output.width as usize * output.height as usize);
        for pixel in dst.get(..output.buffer_size())?.chunks_exact(channels) {
            pixels.push(match pixel {
                [r, g, b, a] => premultiply(*r, *g, *b, *a),
                [r, g, b] => premultiply(*r, *g, *b, 255),
                [v, a] => premultiply(*v, *v, *v, *a),
                [v] => premultiply(*v, *v, *v, 255),
                _ => return None,
            });
        }
        if pixels.len() != output.width as usize * output.height as usize {
            return None;
        }
        Some(Self {
            width: output.width as i32,
            height: output.height as i32,
            pixels,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Box2 {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
impl Box2 {
    pub fn screen(width: i32, height: i32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }
    fn bounds(x: i32, y: i32, width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(Self {
            left: x,
            top: y,
            right: x.checked_add(width)?,
            bottom: y.checked_add(height)?,
        })
    }
    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
    fn clip(self, other: Self) -> Option<Self> {
        let r = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (r.left < r.right && r.top < r.bottom).then_some(r)
    }
    pub fn rect(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}
struct Placed {
    glass: bool,
    bounds: Box2,
    image: Rc<Tile>,
}
#[derive(Default)]
pub(super) struct Frame {
    layers: Vec<Placed>,
    band: Option<Box2>,
}
#[derive(Default)]
pub(super) struct Cache {
    icons: HashMap<String, Rc<Tile>>,
    pixels: usize,
}
fn coordinate(n: &Value) -> Option<i32> {
    i32::try_from(n.as_i64()?).ok()
}
impl Cache {
    // Validate a complete frame before modifying either the current canvas
    // or the cache. The renderer changes its ID when the tile art changes.
    pub fn frame(&mut self, args: &Value) -> Option<Frame> {
        let tiles = args.get("tiles")?.as_array()?;
        if tiles.len() > MAX_TILES {
            return None;
        }
        let band = if let Some(raw) = args.get("band").filter(|b| !b.is_null()) {
            let a = raw.as_array()?;
            if a.len() != 4 {
                return None;
            }
            Box2::bounds(
                coordinate(&a[0])?,
                coordinate(&a[1])?,
                coordinate(&a[2])?,
                coordinate(&a[3])?,
            )
        } else {
            None
        };
        let mut next = Frame {
            layers: Vec::with_capacity(tiles.len()),
            band,
        };
        let mut incoming = HashMap::<String, Rc<Tile>>::new();
        let mut work = 0;
        let mut added = 0;
        for e in tiles {
            let key = e.get("id")?.as_str()?;
            if key.is_empty() || key.len() > 512 {
                return None;
            }
            let x = coordinate(e.get("x")?)?;
            let y = coordinate(e.get("y")?)?;
            let image = if let Some(img) = self.icons.get(key).or_else(|| incoming.get(key)) {
                Rc::clone(img)
            } else {
                let img = Rc::new(Tile::decode(e.get("url")?.as_str()?)?);
                added += img.pixels.len();
                incoming.insert(key.to_owned(), Rc::clone(&img));
                img
            };
            work += image.pixels.len();
            if work > MAX_PIXELS {
                return None;
            }
            next.layers.push(Placed {
                glass: key.starts_with("glass:"),
                bounds: Box2::bounds(x, y, image.width, image.height)?,
                image,
            });
        }
        // Do not keep a history of full-sized panel rasters. New frames
        // retain only the currently visible atlas plus reusable icon art.
        if self.icons.keys().any(|k| k.starts_with("glass:"))
            || self.pixels + added > MAX_PIXELS
            || self.icons.len() + incoming.len() > MAX_TILES
        {
            let visible = tiles
                .iter()
                .filter_map(|e| e["id"].as_str())
                .collect::<std::collections::HashSet<_>>();
            self.icons.retain(|k, _| visible.contains(k.as_str()));
            self.pixels = self.icons.values().map(|v| v.pixels.len()).sum();
        }
        self.icons.extend(incoming);
        self.pixels += added;
        Some(next)
    }
}
impl Frame {
    pub fn glass_count(&self) -> isize {
        self.layers.iter().filter(|l| l.glass).count() as isize
    }
    pub fn count(&self, screen: Box2) -> isize {
        self.layers
            .iter()
            .filter(|layer| !layer.glass && layer.bounds.clip(screen).is_some())
            .count() as isize
    }
    pub fn damage(&self, new: &Self, screen: Box2) -> Option<Box2> {
        let mut dirty: Option<Box2> = None;
        let mut add = |r: Box2| {
            if let Some(visible) = r.clip(screen) {
                dirty = Some(dirty.map_or(visible, |prev| prev.union(visible)));
            }
        };
        if self.band != new.band {
            if let Some(b) = self.band {
                add(b)
            }
            if let Some(b) = new.band {
                add(b)
            }
        }
        for i in 0..self.layers.len().max(new.layers.len()) {
            let old = self.layers.get(i);
            let fresh = new.layers.get(i);
            if let (Some(a), Some(b)) = (old, fresh)
                && a.bounds == b.bounds
                && Rc::ptr_eq(&a.image, &b.image)
            {
                continue;
            }
            if let Some(tile) = old {
                add(tile.bounds)
            }
            if let Some(tile) = fresh {
                add(tile.bounds)
            }
        }
        dirty
    }
    pub fn render(&self, dst: &mut [u32], width: i32, dirty: Box2) {
        let stride = width as usize;
        for y in dirty.top..dirty.bottom {
            let start = y as usize * stride;
            dst[start + dirty.left as usize..start + dirty.right as usize].fill(CLEAR);
        }
        for layer in &self.layers {
            let Some(r) = layer.bounds.clip(dirty) else {
                continue;
            };
            let len = (r.right - r.left) as usize;
            let dx = (r.left - layer.bounds.left) as usize;
            for y in r.top..r.bottom {
                let offset = y as usize * stride + r.left as usize;
                let src = (y - layer.bounds.top) as usize * layer.image.width as usize + dx;
                for (dest, fg) in dst[offset..offset + len]
                    .iter_mut()
                    .zip(&layer.image.pixels[src..src + len])
                {
                    *dest = over(*fg, *dest);
                }
            }
        }
        if let Some(b) = self.band
            && let Some(r) = b.clip(dirty)
        {
            let fill = premultiply(64, 174, 235, 49);
            let edge = premultiply(117, 221, 255, 223);
            for y in r.top..r.bottom {
                let horizontal = y == b.top || y + 1 == b.bottom;
                for x in r.left..r.right {
                    let p = &mut dst[y as usize * stride + x as usize];
                    *p = over(
                        if horizontal || x == b.left || x + 1 == b.right {
                            edge
                        } else {
                            fill
                        },
                        *p,
                    );
                }
            }
        }
    }
}
