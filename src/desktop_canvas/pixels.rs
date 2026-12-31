//! Immutable, premultiplied icon tiles. Positions are relative to the
//! virtual desktop in physical pixels. No wallpaper data is copied here.
use base64::{Engine as _, engine::general_purpose::STANDARD};
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use windows_sys::Win32::Foundation::RECT;

#[cfg(test)]
mod tests;

const MAX_TILES: usize = 4096;
const MAX_EDGE: u32 = 1024;
const MAX_PIXELS: usize = 32 * 1024 * 1024;
// Limits for the encoded-frame fixtures in the compatibility tests.
#[cfg(test)]
const MAX_SOURCE_BYTES: usize = 256 * 1024;
#[cfg(test)]
const MAX_SOURCE_KEY: usize = 64 * 1024;
// Alpha zero is a hole in a layered window's hit map. Preserve the ability
// to right-click or double-click the empty pixels even inside an icon tile.
pub(super) const CLEAR: u32 = 0x01000000;

pub(super) struct Tile {
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) pixels: Vec<u32>,
}

pub(super) fn premultiply(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let scale = |v: u8| (u32::from(v) * u32::from(a) + 127) / 255;
    (u32::from(a) << 24) | (scale(r) << 16) | (scale(g) << 8) | scale(b)
}

pub(super) fn over(top: u32, bottom: u32) -> u32 {
    match top >> 24 {
        0 => bottom,
        255 => top,
        // A clear destination has zero colour and alpha 1. Its contribution
        // rounds to one alpha unit below half opacity and zero otherwise.
        alpha if bottom == CLEAR => top + (u32::from(alpha < 128) << 24),
        alpha => {
            let inv = 255 - alpha;
            let channel = |shift: u32| ((((bottom >> shift) & 255) * inv + 127) / 255) << shift;
            top + (channel(24) | channel(16) | channel(8) | channel(0))
        }
    }
}

impl Tile {
    pub(super) fn decode(source: &str) -> Option<Self> {
        let url = source.strip_prefix("data:image/png;base64,")?;
        if url.len() > 4 << 20 {
            return None;
        }
        let bytes = STANDARD.decode(url).ok()?;
        let mut decoder = png::Decoder::new_with_limits(
            std::io::Cursor::new(bytes.as_slice()),
            png::Limits { bytes: 8 << 20 },
        );
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let info = decoder.read_header_info().ok()?;
        if !(1..=MAX_EDGE).contains(&info.width)
            || !(1..=MAX_EDGE).contains(&info.height)
            || info.animation_control.is_some()
        {
            return None;
        }
        let mut reader = decoder.read_info().ok()?;
        let n = reader.output_buffer_size()?;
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
impl Placed {
    fn unchanged(&self, other: &Self) -> bool {
        self.bounds == other.bounds && Rc::ptr_eq(&self.image, &other.image)
    }

    // Even a tiny hover effect can generate a new immutable board. Compare
    // equal placements and recompose only the changed area across all layers.
    fn changed_pixels(&self, other: &Self, screen: Box2) -> Option<Box2> {
        debug_assert_eq!(self.bounds, other.bounds);
        let view = self.bounds.clip(screen)?;
        let width = (view.right - view.left) as usize;
        let start = (view.left - self.bounds.left) as usize;
        let mut left = width;
        let mut right = 0;
        let mut top = view.bottom;
        let mut bottom = view.top;
        for y in view.top..view.bottom {
            let offset = (y - self.bounds.top) as usize * self.image.width as usize + start;
            let a = &self.image.pixels[offset..offset + width];
            let b = &other.image.pixels[offset..offset + width];
            if a == b {
                continue;
            }
            top = top.min(y);
            bottom = y + 1;
            if let Some(x) = a[..left].iter().zip(&b[..left]).position(|(a, b)| a != b) {
                left = x;
            }
            if let Some(x) = a[right..]
                .iter()
                .zip(&b[right..])
                .rposition(|(a, b)| a != b)
            {
                right += x + 1;
            }
        }
        (left < right).then_some(Box2 {
            left: view.left + left as i32,
            top,
            right: view.left + right as i32,
            bottom,
        })
    }
}
#[derive(Default)]
pub(super) struct Frame {
    layers: Vec<Placed>,
    band: Option<Box2>,
}
// Old encoded-frame test inputs still exercise the production compositor.
// The live desktop submits in-memory bitmaps through Frame::native.
#[cfg(test)]
#[derive(Default)]
struct Cache {
    icons: HashMap<String, Rc<Tile>>,
    pixels: usize,
    // Secondary index of live glass only. Every Rc here also belongs to the
    // current frame; its keys are bounded and never persist across restarts.
    glass: HashMap<String, Rc<Tile>>,
}
#[cfg(test)]
fn coordinate(n: &Value) -> Option<i32> {
    i32::try_from(n.as_i64()?).ok()
}
#[cfg(test)]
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
        let mut decoded = HashMap::<&str, Rc<Tile>>::new();
        let mut work = 0;
        let mut added = 0;
        for e in tiles {
            let key = e.get("id")?.as_str()?;
            if key.is_empty() || key.len() > 512 {
                return None;
            }
            let x = coordinate(e.get("x")?)?;
            let y = coordinate(e.get("y")?)?;
            let glass = key.starts_with("glass:");
            let image = if let Some(img) = self.icons.get(key).or_else(|| incoming.get(key)) {
                Rc::clone(img)
            } else {
                let url = e.get("url")?.as_str()?;
                // Fresh IDs are allocated per position, so several identical
                // board backgrounds can arrive in one message or across IDs.
                let img = if glass && url.len() <= MAX_SOURCE_KEY {
                    if let Some(hit) = self.glass.get(url).or_else(|| decoded.get(url)) {
                        Rc::clone(hit)
                    } else {
                        let tile = Rc::new(Tile::decode(url)?);
                        decoded.insert(url, Rc::clone(&tile));
                        tile
                    }
                } else {
                    Rc::new(Tile::decode(url)?)
                };
                added += img.pixels.len();
                incoming.insert(key.to_owned(), Rc::clone(&img));
                img
            };
            work += image.pixels.len();
            if work > MAX_PIXELS {
                return None;
            }
            next.layers.push(Placed {
                glass,
                bounds: Box2::bounds(x, y, image.width, image.height)?,
                image,
            });
        }
        if !self.glass.is_empty() {
            let live: HashSet<_> = next
                .layers
                .iter()
                .filter(|l| l.glass)
                .map(|l| Rc::as_ptr(&l.image))
                .collect();
            self.glass
                .retain(|_, image| live.contains(&Rc::as_ptr(image)));
        }
        if !decoded.is_empty() {
            let mut room = MAX_SOURCE_BYTES - self.glass.keys().map(String::len).sum::<usize>();
            for (source, image) in decoded {
                if source.len() <= room {
                    room -= source.len();
                    self.glass.insert(source.to_owned(), image);
                }
            }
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
    pub(super) fn native(tiles: Vec<super::native::Layer>, band: Option<[i32; 4]>) -> Option<Self> {
        if tiles.len() > MAX_TILES {
            return None;
        }
        let band = if let Some([l, t, r, b]) = band {
            let w = r.checked_sub(l)?;
            let h = b.checked_sub(t)?;
            Box2::bounds(l, t, w, h)
        } else {
            None
        };
        let mut work = 0usize;
        let mut layers = Vec::with_capacity(tiles.len());
        for layer in tiles {
            let (x, y, image, glass) = layer.parts();
            work = work.checked_add(image.pixels.len())?;
            if work > MAX_PIXELS {
                return None;
            }
            let bounds = Box2::bounds(x, y, image.width, image.height)?;
            layers.push(Placed {
                bounds,
                image,
                glass,
            });
        }
        Some(Self { layers, band })
    }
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
        // Desktop icons precede all boards. Inserting one icon would shift
        // every board's index, invalidating even a board on another monitor.
        let tail = if self.layers.len() != new.layers.len() {
            self.layers
                .iter()
                .rev()
                .zip(new.layers.iter().rev())
                .take_while(|(a, b)| a.unchanged(b))
                .count()
        } else {
            0
        };
        let before = &self.layers[..self.layers.len() - tail];
        let after = &new.layers[..new.layers.len() - tail];
        for i in 0..before.len().max(after.len()) {
            let old = before.get(i);
            let fresh = after.get(i);
            if let (Some(a), Some(b)) = (old, fresh)
                && a.bounds == b.bounds
            {
                if !Rc::ptr_eq(&a.image, &b.image)
                    && let Some(rect) = a.changed_pixels(b, screen)
                {
                    add(rect);
                }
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
        self.render_on(dst, width, dirty, CLEAR)
    }
    // The temporary window must pass *all* pixels outside the widget
    // through to the app below. Only the Explorer child needs alpha 1.
    pub(super) fn render_on(&self, dst: &mut [u32], width: i32, dirty: Box2, clear: u32) {
        self.compose(dst, width, dirty, clear, false)
    }
    pub(super) fn render_wallpaper(&self, dst: &mut [u32], width: i32, dirty: Box2) {
        self.compose(dst, width, dirty, 0, true)
    }
    fn compose(&self, dst: &mut [u32], width: i32, dirty: Box2, clear: u32, interactive: bool) {
        let stride = width as usize;
        for y in dirty.top..dirty.bottom {
            let start = y as usize * stride;
            dst[start + dirty.left as usize..start + dirty.right as usize].fill(clear);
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
                    // The entire rectangle of an icon or widget remains a
                    // hit target, even its transparent and rounded edges.
                    let base = if interactive && *dest == 0 {
                        CLEAR
                    } else {
                        *dest
                    };
                    *dest = over(*fg, base);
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
