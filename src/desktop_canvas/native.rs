//! Native desktop drawing in physical pixels. Rasterized layers stay in the
//! desktop process, from the first alpha compositing operation to presentation.
use super::{
    Buffer, Canvas, Frame,
    pixels::{Tile, over, premultiply},
    unavailable,
};
use std::{
    cell::RefCell,
    io::{self, Write},
    path::Path,
    rc::Rc,
};
use windows_sys::{
    Win32::{
        Foundation::{RECT, SIZE},
        Graphics::Gdi::*,
    },
    core::w,
};

const EDGE: i32 = 16_384;
const AREA: i64 = 16 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Bitmap(Rc<Tile>);
impl Bitmap {
    pub(crate) fn pixels(&self) -> &[u32] {
        &self.0.pixels
    }
    pub(crate) fn same_pixels(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn decode(url: &str) -> Option<Self> {
        Tile::decode(url).map(|t| Self(Rc::new(t)))
    }
    pub(crate) fn bytes(&self) -> usize {
        self.0.pixels.len() * 4
    }
}
#[derive(Clone)]
pub(crate) struct Layer {
    x: i32,
    y: i32,
    image: Bitmap,
    glass: bool,
}
impl Layer {
    pub(crate) fn new(x: i32, y: i32, bitmap: Bitmap, glass: bool) -> Self {
        Self {
            x,
            y,
            image: bitmap,
            glass,
        }
    }
    pub(super) fn parts(self) -> (i32, i32, Rc<Tile>, bool) {
        (self.x, self.y, self.image.0, self.glass)
    }
}

impl Canvas {
    pub(crate) fn hwnd(&self) -> isize {
        self.input as isize
    }
    pub(crate) fn paint_native(
        &self,
        layers: Vec<Layer>,
        board_items: usize,
        board_resolved: usize,
        desktop_resolved: usize,
        band: Option<[i32; 4]>,
    ) -> Result<(), String> {
        let next = Frame::native(layers, band).ok_or_else(unavailable)?;
        let mut drawing = self.drawing.try_borrow_mut().map_err(|_| unavailable())?;
        self.present_frame(
            &mut drawing,
            next,
            board_items,
            board_resolved,
            desktop_resolved,
        )
    }

    /// For an isolated QA host only. The returned pixels belong to the
    /// application's DIB, never the screen, wallpaper, or an underlying window.
    pub(crate) fn save_frame(&self, path: &Path) -> Result<(), String> {
        let state = self.drawing.try_borrow().map_err(|_| unavailable())?;
        let buffer = state.buffer.as_ref().ok_or_else(unavailable)?;
        let file = std::fs::File::create_new(path).map_err(|e| e.to_string())?;
        let (width, height) = (buffer.size.cx as usize, buffer.size.cy as usize);
        // Buffer allocates a bounded, top-down, 32-bit DIB. The RefCell
        // borrow prevents it being resized or repainted during this call.
        let pixels = unsafe { std::slice::from_raw_parts(buffer.ptr, width * height) };
        save_png(io::BufWriter::new(file), width, height, pixels).map_err(|e| e.to_string())
    }
}
fn save_png(
    output: impl Write,
    w: usize,
    h: usize,
    pixels: &[u32],
) -> Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(output, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    let mut row = vec![0; w * 4];
    for src in pixels.chunks_exact(w) {
        for (&p, dst) in src.iter().zip(row.as_chunks_mut::<4>().0) {
            let [a, r, g, b] = p.to_be_bytes();
            let restore = |v: u8| {
                if a == 0 {
                    0
                } else {
                    ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8
                }
            };
            dst.copy_from_slice(&[restore(r), restore(g), restore(b), a]);
        }
        stream.write_all(&row)?;
    }
    stream.finish()?;
    writer.finish()
}

#[derive(Clone, Copy)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}
impl Rect {
    fn full(w: i32, h: i32) -> Self {
        Self {
            l: 0,
            t: 0,
            r: w,
            b: h,
        }
    }
    fn clipped(self, x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            l: self.l.max(x),
            t: self.t.max(y),
            r: self.r.min(x.saturating_add(w)),
            b: self.b.min(y.saturating_add(h)),
        }
    }
    fn empty(self) -> bool {
        self.l >= self.r || self.t >= self.b
    }
}
fn paint(color: u32, coverage: u8) -> u32 {
    let [a, r, g, b] = color.to_be_bytes();
    premultiply(r, g, b, ((a as u16 * coverage as u16 + 127) / 255) as u8)
}
fn blend(dst: &mut [u32], color: u32) {
    // The first translucent strip of a new board covers transparent pixels.
    if color >> 24 == 255 || dst.iter().all(|&v| v == 0) {
        dst.fill(color);
    } else {
        for px in dst {
            *px = over(color, *px);
        }
    }
}

pub(crate) struct Painter {
    tile: Tile,
    clip: Rect,
}
impl Painter {
    pub(crate) fn new(width: i32, height: i32) -> Option<Self> {
        let count = i64::from(width) * i64::from(height);
        if !(1..=EDGE).contains(&width) || !(1..=EDGE).contains(&height) || count > AREA {
            return None;
        }
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count as usize).ok()?;
        pixels.resize(count as usize, 0);
        Some(Self {
            tile: Tile {
                width,
                height,
                pixels,
            },
            clip: Rect::full(width, height),
        })
    }
    pub(crate) fn finish(self) -> Bitmap {
        Bitmap(Rc::new(self.tile))
    }
    pub(crate) fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.clip = Rect::full(self.tile.width, self.tile.height).clipped(x, y, w, h);
    }
    pub(crate) fn reset_clip(&mut self) {
        self.clip = Rect::full(self.tile.width, self.tile.height);
    }
    pub(crate) fn round(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32) {
        self.shape(x, y, w, h, r, color, false);
    }
    pub(crate) fn outline(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32) {
        self.shape(x, y, w, h, r, color, true);
    }
    #[allow(clippy::too_many_arguments)]
    fn shape(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, color: u32, outline: bool) {
        let rect = self.clip.clipped(x, y, w, h);
        if color >> 24 == 0 || rect.empty() {
            return;
        }
        let c = paint(color, 255);
        let r = r.max(0).min(w / 2).min(h / 2);
        let pitch = self.tile.width as usize;
        let far = x.saturating_add(w);
        for j in rect.t..rect.b {
            let edge = (j - y).min(h - 1 - (j - y));
            let row = &mut self.tile.pixels[j as usize * pitch..(j as usize + 1) * pitch];
            let span = if edge < r { r } else { 1 };
            // The middle of a rounded rectangle needs no distance evaluation.
            let left = rect.l.max(x + span);
            let right = rect.r.min(far - span);
            if left < right && (!outline || edge == 0) {
                blend(&mut row[left as usize..right as usize], c);
            }
            let ends = [
                rect.l..left.min(rect.r),
                right.max(rect.l).max(left)..rect.r,
            ];
            for i in ends.into_iter().flatten() {
                let col = (i - x).min(w - 1 - (i - x));
                let fg = if edge < r && col < r {
                    // Signed distance to the arc at the pixel centre.
                    let dx = (r - col) as f32 - 0.5;
                    let dy = (r - edge) as f32 - 0.5;
                    let d = r as f32 - (dx * dx + dy * dy).sqrt();
                    let coverage = if outline {
                        (1.0 - (d - 0.5).abs()).max(0.)
                    } else {
                        (d + 0.5).clamp(0., 1.)
                    };
                    paint(color, (coverage * 255. + 0.5) as u8)
                } else {
                    c
                };
                let px = &mut row[i as usize];
                *px = over(fg, *px);
            }
        }
    }

    pub(crate) fn image(&mut self, x: i32, y: i32, edge: i32, image: &Bitmap) {
        if !(1..=EDGE).contains(&edge) {
            return;
        }
        let src = &*image.0;
        let side = src.width.max(src.height);
        let fit = |n: i32| ((n * edge + side / 2) / side).max(1);
        let (w, h) = (fit(src.width), fit(src.height));
        let x = x.saturating_add((edge - w) / 2);
        let y = y.saturating_add((edge - h) / 2);
        let rect = self.clip.clipped(x, y, w, h);
        if rect.empty() {
            return;
        }
        let stride = self.tile.width as usize;
        let cols = (rect.l..rect.r)
            .map(|i| Axis::new(i - x, src.width, w))
            .collect::<Vec<_>>();
        for j in rect.t..rect.b {
            let vertical = Axis::new(j - y, src.height, h);
            let line = j as usize * stride;
            let dst = &mut self.tile.pixels[line + rect.l as usize..line + rect.r as usize];
            for (d, &horizontal) in dst.iter_mut().zip(&cols) {
                let fg = sample(src, horizontal, vertical);
                *d = over(fg, *d);
            }
        }
    }
}

// For minification integrate all covered source texels. For magnification
// interpolate between neighbouring pixel centres. Sampling *premultiplied*
// channels throughout prevents bright RGB fringes around PNG transparency.
#[derive(Copy, Clone)]
struct Axis {
    first: i32,
    last: i32,
    lo: i32,
    hi: i32,
    middle: i32,
    sum: i32,
}
impl Axis {
    fn new(pos: i32, src: i32, dst: i32) -> Self {
        if src >= dst {
            let start = pos * src;
            let end = start + src;
            let first = start / dst;
            let last = (end - 1) / dst;
            Self {
                first,
                last,
                lo: (first + 1) * dst - start,
                hi: end - last * dst,
                middle: dst,
                sum: src,
            }
        } else {
            let sum = 2 * dst;
            let mid = ((2 * pos + 1) * src - dst).clamp(0, (src - 1) * sum);
            let first = mid / sum;
            let last = (first + 1).min(src - 1);
            let hi = mid % sum;
            Self {
                first,
                last,
                lo: sum - hi,
                hi,
                middle: 0,
                sum,
            }
        }
    }
    fn taps(self) -> impl Iterator<Item = (usize, u64)> {
        (self.first..=self.last).map(move |p| {
            let w = if self.first == self.last {
                self.sum
            } else if p == self.first {
                self.lo
            } else if p == self.last {
                self.hi
            } else {
                self.middle
            };
            (p as usize, w as u64)
        })
    }
}
fn sample(img: &Tile, x: Axis, y: Axis) -> u32 {
    if x.first == x.last && y.first == y.last {
        return img.pixels[y.first as usize * img.width as usize + x.first as usize];
    }
    let mut accum = [0u64; 4];
    for (j, wy) in y.taps() {
        for (i, wx) in x.taps() {
            let p = img.pixels[j * img.width as usize + i];
            let weight = wx * wy;
            for (a, v) in accum.iter_mut().zip(p.to_le_bytes()) {
                *a += v as u64 * weight;
            }
        }
    }
    let sum = x.sum as u64 * y.sum as u64;
    u32::from_le_bytes(accum.map(|n| ((n + sum / 2) / sum) as u8))
}

// GDI is used only as a grayscale glyph rasterizer. ClearType subpixel masks
// depend on the backdrop and produce coloured edges on transparent windows.
// Keep the scratch DIB local to its drawing thread, never one DC per icon.
thread_local! {
    static GLYPHS:RefCell<Glyphs>=RefCell::new(Glyphs::default());
}
#[derive(Clone, Copy, PartialEq)]
struct Face {
    size: i32,
    bold: bool,
    symbol: bool,
    cjk: bool,
}
impl Face {
    fn label(text: &str, size: i32, bold: bool) -> Self {
        Self {
            size,
            bold,
            symbol: false,
            cjk: text
                .chars()
                .any(|c| matches!(c,'\u{3400}'..='\u{9fff}'|'\u{3000}'..='\u{30ff}')),
        }
    }
    fn font(self) -> Option<Font> {
        if !(1..=384).contains(&self.size) {
            return None;
        }
        let face = if self.symbol {
            w!("Segoe Fluent Icons")
        } else if self.cjk {
            w!("Microsoft YaHei UI")
        } else {
            w!("Segoe UI")
        };
        let weight = if self.bold { FW_SEMIBOLD } else { FW_NORMAL } as i32;
        let handle = unsafe {
            CreateFontW(
                -self.size,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_TT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32,
                face,
            )
        };
        if handle.is_null() {
            return None;
        }
        Some(Font { face: self, handle })
    }
}
struct Font {
    face: Face,
    handle: HFONT,
}
impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.handle);
        }
    }
}
#[derive(Default)]
struct Glyphs {
    scratch: Option<Buffer>,
    fonts: Vec<Font>,
    text: Vec<u16>,
    coverage: Vec<u8>,
    last: Option<(Face, i32, i32, bool, String)>,
}

// Average one grayscale channel. RGB subpixel masks cannot safely be drawn
// on wallpaper or scaled monitors. The DIB stride can exceed the label width.
fn sample_mask<const N: usize>(out: &mut [u8], width: usize, dib: &[u32], stride: usize) {
    let area = (N * N) as u32;
    for (y, row) in out.chunks_exact_mut(width).enumerate() {
        for (x, dst) in row.iter_mut().enumerate() {
            let mut sum = 0u32;
            for v in 0..N {
                let start = (y * N + v) * stride + x * N;
                for pixel in &dib[start..start + N] {
                    sum += (pixel >> 8) & 255;
                }
            }
            let a = (sum + area / 2) / area;
            // Preserve fine strokes in light-on-dark text after reduction.
            *dst = if N == 1 {
                a
            } else {
                a + (a * (255 - a) + 512) / 1024
            } as u8;
        }
    }
}
impl Glyphs {
    fn prepare(
        &mut self,
        width: i32,
        height: i32,
        text: &str,
        face: Face,
    ) -> Option<(&mut Buffer, HFONT, &[u16])> {
        if self
            .scratch
            .as_ref()
            .is_none_or(|d| d.size.cx < width || d.size.cy < height)
        {
            let mut size = SIZE {
                cx: width.max(128),
                cy: height.max(48),
            };
            if let Some(d) = &self.scratch {
                size.cx = size.cx.max(d.size.cx);
                size.cy = size.cy.max(d.size.cy);
            }
            if i64::from(size.cx) * i64::from(size.cy) > 2 * 1024 * 1024 {
                size = SIZE {
                    cx: width,
                    cy: height,
                };
            }
            let buf = Buffer::allocate(size).ok()?;
            unsafe {
                // The sampled slice includes padding after short labels.
                // Initialize that area once when growing the scratch DIB.
                buf.ptr.write_bytes(0, size.cx as usize * size.cy as usize);
                SetTextColor(buf.dc, 0x00ffffff);
                SetBkColor(buf.dc, 0);
                SetBkMode(buf.dc, TRANSPARENT as i32);
            }
            self.last = None;
            self.scratch = Some(buf);
        }
        let font = match self.fonts.iter().find(|f| f.face == face) {
            Some(f) => f.handle,
            None => {
                let font = face.font()?;
                let handle = font.handle;
                if self.fonts.len() >= 24 {
                    self.fonts.remove(0);
                }
                self.fonts.push(font);
                handle
            }
        };
        self.text.clear();
        self.text.extend(text.encode_utf16().take(32767));
        if matches!(self.text.last().copied(), Some(0xd800..=0xdbff)) {
            self.text.pop();
        }
        if self.text.is_empty() {
            return None;
        }
        Some((self.scratch.as_mut()?, font, &self.text))
    }
    fn measure(&mut self, text: &str, face: Face) -> i32 {
        let Some((buffer, font, utf16)) = self.prepare(1, 1, text, face) else {
            return 0;
        };
        let mut size = SIZE::default();
        unsafe {
            let old = SelectObject(buffer.dc, font);
            if old.is_null() || old as isize == -1 {
                return 0;
            }
            let ok =
                GetTextExtentPoint32W(buffer.dc, utf16.as_ptr(), utf16.len() as i32, &mut size);
            SelectObject(buffer.dc, old);
            if ok == 0 { 0 } else { size.cx }
        }
    }
    fn draw(&mut self, w: i32, h: i32, face: Face, text: &str, center: bool) -> Option<&[u8]> {
        // A label and all of its shadows use the same coverage mask. Their
        // destination, tint and opacity are applied later, in the compositor.
        if self
            .last
            .as_ref()
            .is_some_and(|(f, width, height, c, label)| {
                *f == face && *width == w && *height == h && *c == center && label == text
            })
        {
            return Some(&self.coverage);
        }
        self.last = None;
        // GDI's smallest glyphs may have just 16 coverage levels. Sample the
        // mask more densely, retaining the original layout and symbol metrics.
        let mut scale = match (face.symbol, face.size, w) {
            (false, ..=22, ..=2048) => 3,
            (false, ..=32, ..=4096) => 2,
            _ => 1,
        };
        let mut scaled = Face {
            size: face.size * scale,
            ..face
        };
        // Integer font hinting changes advance widths. Do not truncate a
        // label which fit its measured rectangle at the original font size.
        if scale > 1 && self.measure(text, scaled) > w * scale && self.measure(text, face) <= w {
            scale = 1;
            scaled = face;
        }
        let mut coverage = std::mem::take(&mut self.coverage);
        coverage.resize(w as usize * h as usize, 0);
        let (mw, mh) = (w * scale, h * scale);
        let (buffer, font, utf16) = self.prepare(mw, mh, text, scaled)?;
        let stride = buffer.size.cx as usize;
        // GDI commands are flushed before returning this DIB to the caller.
        // Only the requested region is used as a text coverage mask.
        unsafe {
            for y in 0..mh as usize {
                buffer.ptr.add(y * stride).write_bytes(0, mw as usize);
            }
            let old = SelectObject(buffer.dc, font);
            if old.is_null() || old as isize == -1 {
                return None;
            }
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: mw,
                bottom: mh,
            };
            let mut flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
            if center {
                flags |= DT_CENTER;
            }
            if !face.symbol {
                flags |= DT_END_ELLIPSIS;
            }
            let ok = DrawTextW(
                buffer.dc,
                utf16.as_ptr(),
                utf16.len() as i32,
                &mut rect,
                flags,
            );
            SelectObject(buffer.dc, old);
            GdiFlush();
            if ok == 0 {
                return None;
            }
        }
        // The top-down scratch DIB is owned by this thread, with mh rows
        // available, and is no longer being written after GdiFlush.
        let dib = unsafe { std::slice::from_raw_parts(buffer.ptr, stride * mh as usize) };
        match scale {
            3 => sample_mask::<3>(&mut coverage, w as usize, dib, stride),
            2 => sample_mask::<2>(&mut coverage, w as usize, dib, stride),
            _ => sample_mask::<1>(&mut coverage, w as usize, dib, stride),
        }
        self.coverage = coverage;
        if text.len() <= 768 {
            self.last = Some((face, w, h, center, text.to_owned()));
        }
        Some(&self.coverage)
    }
}

impl Painter {
    pub(crate) fn measure(&self, text: &str, size: i32, bold: bool) -> i32 {
        if text.is_empty() {
            return 0;
        }
        GLYPHS.with(|g| g.borrow_mut().measure(text, Face::label(text, size, bold)))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn text(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: i32,
        color: u32,
        text: &str,
        bold: bool,
        center: bool,
    ) {
        self.draw_text(
            x,
            y,
            w,
            h,
            Face::label(text, size, bold),
            color,
            text,
            center,
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn symbol(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: i32,
        color: u32,
        text: &str,
    ) {
        self.draw_text(
            x,
            y,
            w,
            h,
            Face {
                size,
                bold: false,
                symbol: true,
                cjk: false,
            },
            color,
            text,
            true,
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        face: Face,
        color: u32,
        text: &str,
        center: bool,
    ) {
        if color >> 24 == 0
            || text.is_empty()
            || !(1..=EDGE).contains(&w)
            || !(1..=384).contains(&face.size)
            || h <= 0
        {
            return;
        }
        let mask_height = h.min(2 * face.size + 8);
        let top = y.saturating_add((h - mask_height) / 2);
        let rect = self.clip.clipped(x, top, w, mask_height);
        if rect.empty() {
            return;
        }
        GLYPHS.with(|g| {
            let mut g = g.borrow_mut();
            let Some(mask) = g.draw(w, mask_height, face, text, center) else {
                return;
            };
            let stride = w as usize;
            let n = (rect.r - rect.l) as usize;
            let mut ramp = [0u32; 256];
            for (i, shade) in ramp.iter_mut().enumerate() {
                *shade = paint(color, i as u8);
            }
            for row in rect.t..rect.b {
                let offset = (row - top) as usize * stride + (rect.l - x) as usize;
                let source = &mask[offset..offset + n];
                let start = row as usize * self.tile.width as usize + rect.l as usize;
                let dest = &mut self.tile.pixels[start..start + n];
                for (&shade, pixel) in source.iter().zip(dest) {
                    let density = shade as usize;
                    if density != 0 {
                        *pixel = over(ramp[density], *pixel);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Axis, Bitmap, Frame, Layer, Painter, over, paint, sample_mask, save_png};
    use crate::desktop_canvas::pixels::{Box2, CLEAR};
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[test]
    fn fine_text_edges_are_neutral_over_clear_hit_map() {
        let mut mask = [0xff00ff00; 24];
        for row in mask.as_chunks_mut::<8>().0 {
            row[..3].fill(0);
        }
        mask[0] = 0xffffffff;
        let mut coverage = [0; 2];
        sample_mask::<3>(&mut coverage, 2, &mask, 8);
        assert!((28..40).contains(&coverage[0]));
        assert_eq!(coverage[1], 255);
        for shade in 0..=255u8 {
            let [a, r, g, b] = over(paint(0xffffffff, shade), CLEAR).to_be_bytes();
            assert_eq!([r, g, b], [shade; 3]);
            assert!(a >= shade && a - shade <= 1);
        }
    }
    #[test]
    fn invalid_extents_do_not_allocate_and_clipping_is_exact() {
        assert!(Painter::new(0, 1).is_none());
        assert!(Painter::new(i32::MAX, 10).is_none());
        assert!(Painter::new(8192, 8192).is_none());
        let mut p = Painter::new(6, 4).unwrap();
        p.round(i32::MIN, i32::MAX, 4, 4, 5, 0xffffffff);
        p.set_clip(1, 1, 4, 2);
        p.round(-3, -4, 20, 30, 1, 0x80ffffff);
        for (i, pixel) in p.tile.pixels.iter().enumerate() {
            let inside = (1..5).contains(&(i % 6)) && (1..3).contains(&(i / 6));
            assert_eq!(*pixel, if inside { 0x80808080 } else { 0 });
        }
        p.reset_clip();
        p.outline(0, 0, 6, 4, 0, 0xffff0000);
        assert_eq!(p.tile.pixels[0], 0xffff0000);
        assert_eq!(p.tile.pixels[7], 0x80808080);
    }
    #[test]
    fn weights_footprint_and_premultiplied_transparency() {
        for src in 1..33 {
            for dst in 1..33 {
                for pos in 0..dst {
                    let axis = Axis::new(pos, src, dst);
                    let mut total = 0;
                    for (index, weight) in axis.taps() {
                        assert!(index < src as usize);
                        total += weight;
                    }
                    assert_eq!(total, axis.sum as u64);
                }
            }
        }
        let mut source = Painter::new(2, 2).unwrap();
        source.round(0, 0, 1, 1, 0, 0xff00ff00);
        let mut out = Painter::new(1, 1).unwrap();
        out.image(0, 0, 1, &source.finish());
        let bmp = out.finish();
        assert_eq!(bmp.0.pixels[0], 0x40004000);
        assert_eq!(bmp.bytes(), 4);
    }
    #[test]
    fn overlay_decode_round_trip_and_direct_damage() {
        let pal = [0x80800000, CLEAR, 0xff00ff00, 0xff0000ff];
        let mut bytes = Vec::new();
        save_png(&mut bytes, 2, 2, &pal).unwrap();
        let image =
            Bitmap::decode(&format!("data:image/png;base64,{}", STANDARD.encode(bytes))).unwrap();
        assert_eq!(image.0.pixels, pal);
        let glass = Layer::new(-1, -1, image, true);
        let frame = Frame::native(vec![glass.clone()], None).unwrap();
        let same = Frame::native(vec![glass], None).unwrap();
        let screen = Box2::screen(3, 3);
        assert_eq!(frame.glass_count(), 1);
        assert!(frame.damage(&same, screen).is_none());
        let mut target = [0; 9];
        frame.render(&mut target, 3, screen);
        assert_eq!(target[0], 0xff0000ff);
        assert!(target[1..].iter().all(|&c| c == CLEAR));
    }
    #[test]
    fn windows_glyphs_composite_within_clip() {
        let mut p = Painter::new(220, 46).unwrap();
        assert!(p.measure("青屿 FileSkiff", 15, false) > 0);
        p.set_clip(10, 6, 190, 34);
        p.text(
            0,
            0,
            200,
            46,
            15,
            0xf0c08040,
            "青屿 FileSkiff & Windows （演示窗口）",
            false,
            false,
        );
        p.symbol(190, 5, 32, 32, 16, 0xff99ffff, "\u{e8b7}");
        let mut ink = 0;
        for (i, px) in p.tile.pixels.iter().copied().enumerate() {
            if px == 0 {
                continue;
            }
            assert!((10..200).contains(&(i % 220)) && (6..40).contains(&(i / 220)));
            let [a, r, g, b] = px.to_be_bytes();
            assert!(r <= a && g <= a && b <= a);
            ink += 1;
        }
        assert!(ink > 24);
    }
}
