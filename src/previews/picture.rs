//! WIC runs in the bounded decoder process. Only the host publishes a new
//! copy, after checking the returned dimensions and the preview's source hash.
use crate::i18n::t;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Write, path::Path};

pub(super) const MAX_PIXELS: u64 = 16_000_000;
pub(super) const MAX_SIDE: u32 = 16384;

pub(super) fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// EXIF's first TIFF directory contains a single SHORT orientation. Ignore
// unknown/malformed entries. Never follow pointers to auxiliary images.
fn tiff_orientation(bytes: &[u8]) -> Option<u16> {
    let little = match bytes.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |b: &[u8]| -> Option<u16> {
        let pair = b.get(..2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    };
    let long = |b: &[u8]| -> Option<u32> {
        let word = b.get(..4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(word)
        } else {
            u32::from_be_bytes(word)
        })
    };
    let offset = long(bytes.get(4..)?)? as usize;
    let dir = bytes.get(offset..)?;
    for field in dir.get(2..)?.chunks_exact(12).take(short(dir)? as usize) {
        if short(field) == Some(0x112)
            && short(&field[2..]) == Some(3)
            && long(&field[4..]) == Some(1)
        {
            return short(&field[8..]).filter(|v| (1..=8).contains(v));
        }
    }
    None
}
fn orientation(data: &[u8]) -> u16 {
    let Some(mut rest) = data.strip_prefix(&[255, 216]) else {
        return tiff_orientation(data).unwrap_or(1);
    };
    while rest.first() == Some(&255) {
        rest = &rest[1..];
        if rest.first() == Some(&255) {
            continue;
        }
        if rest.len() < 3 || matches!(rest[0], 0xda | 0xd9) {
            break;
        }
        let size = u16::from_be_bytes([rest[1], rest[2]]) as usize;
        if size < 2 || size >= rest.len() {
            break;
        }
        if rest[0] == 0xe1
            && let Some(tiff) = rest[3..1 + size].strip_prefix(b"Exif\0\0")
        {
            return tiff_orientation(tiff).unwrap_or(1);
        }
        rest = &rest[1 + size..];
    }
    1
}

pub(super) fn oriented_size(bytes: &[u8], w: u32, h: u32) -> (u32, u32) {
    if orientation(bytes) >= 5 {
        (h, w)
    } else {
        (w, h)
    }
}

// The mirror is horizontal in displayed coordinates, after rotation.
pub(super) fn transform(
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    bytes: &[u8],
    turns: u8,
    flip: bool,
) -> (Vec<u8>, u32, u32) {
    let (base, mirror) = match orientation(bytes) {
        2 => (0, true),
        3 => (2, false),
        4 => (2, true),
        5 => (1, true),
        6 => (1, false),
        7 => (3, true),
        8 => (3, false),
        _ => (0, false),
    };
    let angle = (base + if mirror { 4 - turns } else { turns }) % 4;
    let mirrored = mirror ^ flip;
    if angle == 0 && !mirrored {
        return (pixels, width, height);
    }
    let (w, h) = (width as usize, height as usize);
    let (ow, oh) = if angle % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; pixels.len()];
    for (y, row) in pixels.chunks_exact(4 * w).enumerate() {
        for (x, pixel) in row.chunks_exact(4).enumerate() {
            let (mut u, v) = match angle {
                1 => (h - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                3 => (y, w - 1 - x),
                _ => (x, y),
            };
            if mirrored {
                u = ow - 1 - u;
            }
            let i = (v * ow + u) * 4;
            out[i..i + 4].copy_from_slice(pixel);
        }
    }
    (out, ow as u32, oh as u32)
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Crop {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Size {
    width: u32,
    height: u32,
}

impl Size {
    fn valid(self) -> bool {
        (1..=MAX_SIDE).contains(&self.width)
            && (1..=MAX_SIDE).contains(&self.height)
            && u64::from(self.width) * u64::from(self.height) <= MAX_PIXELS
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Edit {
    crop: Option<Crop>,
    resize: Option<Size>,
}

fn bad_crop() -> String {
    t(
        "裁剪区域超出图片范围，请重新选择。",
        "The crop is outside the image. Select the area again.",
    )
    .into()
}

fn bad_size() -> String {
    t(
        "输出尺寸无效，请检查宽度和高度。",
        "Invalid output size. Check the width and height.",
    )
    .into()
}

impl Edit {
    pub(super) fn parse(args: &Value) -> Result<Self, String> {
        if args.get("crop").is_some_and(|v| !v.is_object()) {
            return Err(bad_crop());
        }
        if args.get("resize").is_some_and(|v| !v.is_object()) {
            return Err(bad_size());
        }
        let edit = Self {
            crop: args
                .get("crop")
                .map(|v| Crop::deserialize(v).map_err(|_| bad_crop()))
                .transpose()?,
            resize: args
                .get("resize")
                .map(|v| Size::deserialize(v).map_err(|_| bad_size()))
                .transpose()?,
        };
        // Reject malformed requests before spawning a decoder. The actual
        // frame dimensions are known only after EXIF and user transforms.
        edit.validate(MAX_SIDE, MAX_SIDE)?;
        Ok(edit)
    }

    fn validate(self, width: u32, height: u32) -> Result<(), String> {
        if let Some(crop) = self.crop {
            let area = Size {
                width: crop.width,
                height: crop.height,
            };
            if !area.valid()
                || crop.x.checked_add(area.width).is_none_or(|end| end > width)
                || crop
                    .y
                    .checked_add(area.height)
                    .is_none_or(|end| end > height)
            {
                return Err(bad_crop());
            }
        }
        if self.resize.is_some_and(|size| !size.valid()) {
            return Err(bad_size());
        }
        Ok(())
    }

    // Only inspect the header in the host. Pixel decoding stays in the worker.
    pub(super) fn verify_output(self, bytes: &[u8]) -> Result<(), String> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let info = decoder
            .read_header_info()
            .map_err(|_| super::worker::failed())?;
        let actual = Size {
            width: info.width,
            height: info.height,
        };
        let expected = self.resize.or_else(|| {
            self.crop.map(|c| Size {
                width: c.width,
                height: c.height,
            })
        });
        if !actual.valid() || expected.is_some_and(|size| size != actual) {
            return Err(super::worker::failed());
        }
        Ok(())
    }

    // Coordinates are zero-based and relative to the displayed full frame.
    // Compact rows in place. Pure crops never resample or round hidden RGB.
    fn apply(
        self,
        mut pixels: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<(Vec<u8>, u32, u32), String> {
        self.validate(width, height)?;
        let crop = self.crop.unwrap_or(Crop {
            x: 0,
            y: 0,
            width,
            height,
        });
        let input = Size {
            width: crop.width,
            height: crop.height,
        };
        let output = self.resize.unwrap_or(input);
        if crop.width != width || crop.y != 0 {
            let stride = (crop.width * 4) as usize;
            for y in 0..crop.height {
                let from = (((y + crop.y) * width + crop.x) * 4) as usize;
                pixels.copy_within(from..from + stride, y as usize * stride);
            }
        }
        pixels.truncate((crop.width * crop.height * 4) as usize);
        if input != output {
            pixels = resample(&pixels, input, output);
        }
        Ok((pixels, output.width, output.height))
    }
}

// Integer weights sum exactly to denominator(). A reduction integrates
// each source pixel's covered area. An enlargement interpolates between
// pixel centers, extending the boundary color to the edge of the image.
#[derive(Clone, Copy)]
struct Axis {
    src: usize,
    dst: usize,
}

impl Axis {
    fn denominator(self) -> u64 {
        if self.src >= self.dst {
            self.src as u64
        } else {
            (2 * self.dst) as u64
        }
    }

    fn samples(self, index: usize, mut visit: impl FnMut(usize, u32)) {
        if self.src >= self.dst {
            let start = index * self.src;
            let end = start + self.src;
            for i in start / self.dst..end.div_ceil(self.dst) {
                let overlap = end.min((i + 1) * self.dst) - start.max(i * self.dst);
                visit(i, overlap as u32);
            }
        } else {
            let unit = 2 * self.dst;
            let center = ((2 * index + 1) * self.src).saturating_sub(self.dst);
            let left = center / unit;
            let frac = center % unit;
            if frac == 0 || left + 1 == self.src {
                visit(left, unit as u32);
            } else {
                visit(left, (unit - frac) as u32);
                visit(left + 1, frac as u32);
            }
        }
    }
}

fn resample(pixels: &[u8], input: Size, output: Size) -> Vec<u8> {
    // Shrink first when the axes go in opposite directions. Transpose
    // strides, not the buffer, even for 1 x 16384 -> 16384 x 1.
    let vertical = output.width > input.width && output.height < input.height;
    let layout = |size: Size| {
        let (w, h) = (size.width as usize, size.height as usize);
        if vertical { (h, w, w, 1) } else { (w, h, 1, w) }
    };
    let (sw, sh, sx, sy) = layout(input);
    let (dw, dh, dx, dy) = layout(output);
    let columns = Axis { src: sw, dst: dw };
    let rows = Axis { src: sh, dst: dh };
    let divisor = columns.denominator() * rows.denominator();
    let mut out = vec![0; dw * dh * 4];

    // Two cached rows cover adjacent interpolated samples. At MAX_SIDE
    // the first pass sums at most 255 * 255 * 32768 per channel (u32).
    // Keep premultiplied RGB at full precision until both axes are done.
    let mut cached = [usize::MAX; 2];
    let mut lines = [vec![[0u32; 4]; dw], vec![[0u32; 4]; dw]];
    let mut accum = vec![[0u64; 4]; dw];
    for y in 0..dh {
        accum.fill([0; 4]);
        rows.samples(y, |row, weight| {
            let slot = row % 2;
            let line = &mut lines[slot];
            if cached[slot] != row {
                for (x, cell) in line.iter_mut().enumerate() {
                    *cell = [0; 4];
                    columns.samples(x, |col, coverage| {
                        let i = (row * sy + col * sx) * 4;
                        let alpha = u32::from(pixels[i + 3]) * coverage;
                        for channel in 0..3 {
                            cell[channel] += u32::from(pixels[i + channel]) * alpha;
                        }
                        cell[3] += alpha;
                    });
                }
                cached[slot] = row;
            }
            for (sum, cell) in accum.iter_mut().zip(line.iter()) {
                for channel in 0..4 {
                    sum[channel] += u64::from(cell[channel]) * u64::from(weight);
                }
            }
        });
        for (x, sum) in accum.iter().enumerate() {
            let i = (y * dy + x * dx) * 4;
            let alpha = sum[3];
            out[i + 3] = ((alpha + divisor / 2) / divisor) as u8;
            if out[i + 3] != 0 {
                for channel in 0..3 {
                    out[i + channel] = ((sum[channel] + alpha / 2) / alpha) as u8;
                }
            }
        }
    }
    out
}

pub(super) fn render(
    path: &str,
    stamp: &str,
    page: u32,
    turns: u8,
    flip: bool,
    edit: Edit,
) -> Result<Vec<u8>, String> {
    let (pixels, w, h) = oriented_pixels(path, stamp, page, turns, flip)?;
    let (pixels, w, h) = edit.apply(pixels, w, h)?;
    encode(&pixels, w, h)
}

pub(super) fn oriented_pixels(
    path: &str,
    stamp: &str,
    page: u32,
    turns: u8,
    flip: bool,
) -> Result<(Vec<u8>, u32, u32), String> {
    let src = Path::new(path);
    if turns > 3 || !src.is_absolute() || super::image_mime(&super::extension(src)).is_none() {
        return Err(super::worker::failed());
    }
    let bytes = super::get_bytes(
        File::open(src).map_err(|e| e.to_string())?,
        super::IMAGE_CAP,
        t("图片", "Image"),
    )?;
    if fingerprint(&bytes) != stamp {
        return Err(t(
            "图片已变化，请重新预览。",
            "The image changed. Reopen its preview.",
        )
        .into());
    }
    let (pixels, w, h, _, _, actual, _) = super::native::decode_image(&bytes, MAX_SIDE, page)?;
    if actual != page {
        return Err(super::worker::failed());
    }
    Ok(transform(pixels, w, h, &bytes, turns, flip))
}

// Only trusted, host-generated formats reach the clipboard. Never re-open or
// decode the source here. Reuse the worker's RGBA slab for a top-down BGRA DIB.
pub(super) fn clipboard_formats(
    mut rgba: Vec<u8>,
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    use windows_sys::Win32::Graphics::Gdi::{BI_BITFIELDS, BITMAPV5HEADER};
    if !(Size { width, height }).valid() || rgba.len() != (width * height * 4) as usize {
        return Err(bad_size());
    }
    let png = encode(&rgba, width, height)?;
    const HEADER: usize = size_of::<BITMAPV5HEADER>();
    let count = rgba.len();
    rgba.reserve_exact(HEADER);
    rgba.resize(count + HEADER, 0);
    rgba.copy_within(..count, HEADER);
    let (header, bgra) = rgba.split_at_mut(HEADER);
    header.fill(0);
    // BITMAPV5HEADER on Windows has the same 124-byte layout on x86 and x64.
    header[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&(-(height as i32)).to_le_bytes());
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&32u16.to_le_bytes());
    header[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
    header[20..24].copy_from_slice(&(count as u32).to_le_bytes());
    header[40..44].copy_from_slice(&0x00FF0000u32.to_le_bytes());
    header[44..48].copy_from_slice(&0x0000FF00u32.to_le_bytes());
    header[48..52].copy_from_slice(&0x000000FFu32.to_le_bytes());
    header[52..56].copy_from_slice(&0xFF000000u32.to_le_bytes());
    header[56..60].copy_from_slice(&0x73524742u32.to_le_bytes()); // LCS_sRGB
    header[108..112].copy_from_slice(&4u32.to_le_bytes()); // LCS_GM_IMAGES
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok((png, rgba))
}

pub(crate) fn encode(pixels: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        // png 0.18 changed Fast to try several filters on each row. Keep
        // the previous fixed Sub filter for lossless, low-latency previews.
        encoder.set_filter(png::Filter::Sub);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(pixels).map_err(|e| e.to_string())?;
    }
    Ok(encoded)
}

pub(super) fn publish(source: &str, folder: &str, bytes: &[u8]) -> Result<Value, String> {
    let dir = Path::new(folder);
    let stem = Path::new(source)
        .file_stem()
        .and_then(|x| x.to_str())
        .ok_or_else(super::worker::failed)?;
    if !dir.is_absolute() || !dir.is_dir() || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(super::worker::failed());
    }
    let name: String = stem.chars().take(90).collect();
    let mut staged = tempfile::Builder::new()
        .prefix(".fileskiff-image-")
        .suffix(".tmp")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    staged
        .write_all(bytes)
        .and_then(|_| staged.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    for n in 1..=9999 {
        let leaf = if n == 1 {
            format!("{name} - FileSkiff.png")
        } else {
            format!("{name} - FileSkiff ({n}).png")
        };
        let target = crate::files::child_path(dir, &leaf)?;
        match staged.persist_noclobber(&target) {
            Ok(_) => return Ok(serde_json::json!({"path":target})),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => staged = e.file,
            Err(e) => return Err(e.error.to_string()),
        }
    }
    Err(super::worker::failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pattern() -> Vec<u8> {
        (1u8..=6).flat_map(|n| [n, 0, 0, 0x80]).collect()
    }
    fn values(r: (Vec<u8>, u32, u32)) -> Vec<u8> {
        assert!(r.0.chunks_exact(4).all(|px| px[3] == 0x80));
        r.0.chunks_exact(4).map(|p| p[0]).collect()
    }
    #[test]
    fn all_turns_preserve_alpha_and_coordinates() {
        for (turns, expected) in [
            [1, 2, 3, 4, 5, 6],
            [4, 1, 5, 2, 6, 3],
            [6, 5, 4, 3, 2, 1],
            [3, 6, 2, 5, 1, 4],
        ]
        .into_iter()
        .enumerate()
        {
            let result = transform(pattern(), 3, 2, &[], turns as u8, false);
            assert_eq!(
                (result.1, result.2),
                if turns % 2 == 0 { (3, 2) } else { (2, 3) }
            );
            assert_eq!(values(result), expected);
        }
        assert_eq!(
            values(transform(pattern(), 3, 2, &[], 1, true)),
            [1, 4, 2, 5, 3, 6]
        );
    }
    #[test]
    fn exif_is_applied_once_before_user_turns() {
        let mut data=b"\xff\xd8\xff\xe1\0\x1eExif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0".to_vec();
        assert_eq!(orientation(&data), 6);
        assert_eq!(oriented_size(&data, 3, 2), (2, 3));
        assert_eq!(
            values(transform(pattern(), 3, 2, &data, 3, false)),
            [1, 2, 3, 4, 5, 6]
        );
        data[30] = 5;
        assert_eq!(
            values(transform(pattern(), 3, 2, &data, 1, false)),
            [3, 2, 1, 6, 5, 4]
        );
        for n in 0..data.len() {
            assert_eq!(orientation(&data[..n]), 1);
        }
    }
    #[test]
    fn crop_uses_oriented_coordinates_and_never_rounds_pixels() {
        use serde_json::json;
        // EXIF 6 first turns 3x2 into 2x3. A horizontal mirror gives
        // [1,4], [2,5], [3,6]. Include the right and bottom edges.
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0";
        let (pixels, w, h) = transform(pattern(), 3, 2, exif, 0, true);
        let edit = Edit::parse(&json!({"crop":{"x":1,"y":1,"width":1,"height":2}})).unwrap();
        let actual = edit.apply(pixels, w, h).unwrap();
        assert_eq!((actual.1, actual.2), (1, 2));
        assert_eq!(values(actual), [5, 6]);
        assert!(edit.apply(pattern(), 3, 2).is_err());

        let mut input = pattern();
        input[7] = 0; // Hidden RGB also survives an exact crop.
        let crop =
            json!({"crop":{"x":1,"y":0,"width":2,"height":2},"resize":{"width":2,"height":2}});
        let out = Edit::parse(&crop)
            .unwrap()
            .apply(input.clone(), 3, 2)
            .unwrap();
        assert_eq!(out.0, [&input[4..12], &input[16..]].concat());
        assert_eq!(Edit::default().apply(input.clone(), 3, 2).unwrap().0, input);
    }

    #[test]
    fn reject_invalid_sizes_overflow_and_mismatched_output() {
        use serde_json::json;
        for args in [
            json!({"crop":null}),
            json!({"crop":[0,0,1,1]}),
            json!({"crop":{"x":0,"y":-1,"width":1,"height":1}}),
            json!({"crop":{"x":u32::MAX,"y":0,"width":1,"height":1}}),
            json!({"crop":{"x":0,"y":0,"width":1,"height":0}}),
            json!({"resize":{"width":1.5,"height":1}}),
            json!({"resize":{"width":"2","height":2}}),
            json!({"resize":{"width":0,"height":1}}),
            json!({"resize":{"width":1}}),
            json!({"resize":{"width":1,"height":MAX_SIDE+1}}),
            json!({"resize":{"width":4000,"height":4001}}),
        ] {
            assert!(Edit::parse(&args).is_err(), "{args}");
        }
        let edit = Edit::parse(&json!({"resize":{"width":4000,"height":4000}})).unwrap();
        assert!(
            edit.verify_output(&encode(&pattern(), 3, 2).unwrap())
                .is_err()
        );
        assert!(Edit::default().verify_output(b"broken").is_err());
    }

    fn scaled(px: &[u8], w: u32, h: u32, width: u32, height: u32) -> Vec<u8> {
        let edit = Edit {
            crop: None,
            resize: Some(Size { width, height }),
        };
        edit.apply(px.to_vec(), w, h).unwrap().0
    }

    #[test]
    fn resizing_uses_coverage_then_unpremultiplies_once() {
        let rgb = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
        assert_eq!(scaled(&rgb, 3, 1, 2, 1), [170, 85, 0, 255, 0, 85, 170, 255]);
        let edge = [240, 68, 16, 255, 0, 0, 255, 0];
        assert_eq!(scaled(&edge, 2, 1, 1, 1), [240, 68, 16, 128]);
        assert_eq!(
            scaled(&edge, 2, 1, 3, 1),
            [240, 68, 16, 255, 240, 68, 16, 128, 0, 0, 0, 0]
        );
        // Two dimensions: do not round or divide after the first pass.
        let glass = [255, 0, 0, 1, 0, 0, 0, 0, 0, 255, 0, 2, 0, 0, 0, 0];
        assert_eq!(scaled(&glass, 2, 2, 1, 1), [85, 170, 0, 1]);
    }

    #[test]
    fn opposite_axes_shrink_first_even_at_maximum_side() {
        let pixels = [255u8; 4].repeat(MAX_SIDE as usize);
        for (w, h) in [(MAX_SIDE, 1), (1, MAX_SIDE)] {
            assert_eq!(scaled(&pixels, w, h, h, w), pixels);
        }
        let rows = [10, 0, 0, 255, 20, 0, 0, 255, 30, 0, 0, 255, 40, 0, 0, 255];
        assert_eq!(
            scaled(&rows, 2, 2, 3, 1),
            [20, 0, 0, 255, 25, 0, 0, 255, 30, 0, 0, 255]
        );
        assert_eq!(
            scaled(&rows, 2, 2, 1, 3),
            [15, 0, 0, 255, 25, 0, 0, 255, 35, 0, 0, 255]
        );
    }

    #[test]
    fn clipboard_pixels_match_rotated_and_flipped_source_without_writing_clipboard() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("two rows.png");
        let input = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [0, 0, 0, 0],
            [240, 160, 80, 128],
            [20, 40, 80, 255],
        ];
        let bytes = encode(&input.concat(), 3, 2).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let src = path.to_str().unwrap();
        let stamp = fingerprint(&bytes);
        let (rgba, w, h) = oriented_pixels(src, &stamp, 0, 1, true).unwrap();
        assert_eq!((w, h), (2, 3));
        let expected = [input[0], input[3], input[1], input[4], input[2], input[5]].concat();
        assert_eq!(rgba, expected);
        let (png, dib) = clipboard_formats(rgba, w, h).unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png.as_slice()))
            .read_info()
            .unwrap();
        let mut restored = vec![0; expected.len()];
        let frame = decoder.next_frame(&mut restored).unwrap();
        assert_eq!((frame.width, frame.height), (w, h));
        assert_eq!(restored, expected);
        assert_eq!(dib.len(), 124 + expected.len());
        let field = |offset: usize| u32::from_le_bytes(dib[offset..offset + 4].try_into().unwrap());
        assert_eq!((field(0), field(4), field(8) as i32), (124, w, -3));
        assert_eq!((field(12), field(16), field(20)), ((32 << 16) + 1, 3, 24));
        assert_eq!(field(52), 0xff000000);
        for (rgb, bgr) in expected.chunks_exact(4).zip(dib[124..].chunks_exact(4)) {
            assert_eq!(bgr, [rgb[2], rgb[1], rgb[0], rgb[3]]);
        }
        assert!(oriented_pixels(src, &stamp, 0, 4, false).is_err());
        assert!(oriented_pixels(src, &stamp, 1, 0, false).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::write(&path, encode(&[0; 4], 1, 1).unwrap()).unwrap();
        assert!(oriented_pixels(src, &stamp, 0, 0, false).is_err());
    }

    #[test]
    fn clipboard_rejects_invalid_worker_frames_before_encoding() {
        assert!(clipboard_formats(vec![], 0, 0).is_err());
        assert!(clipboard_formats(vec![0; 3], 1, 1).is_err());
        assert!(clipboard_formats(vec![0; 8], 1, 1).is_err());
        assert!(clipboard_formats(vec![], MAX_SIDE + 1, 1).is_err());
        assert!(clipboard_formats(vec![], u32::MAX, u32::MAX).is_err());
        assert!(clipboard_formats(vec![], 4096, 4096).is_err());
    }

    #[test]
    fn export_crops_after_rotation_and_blocks_a_stale_source() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("oriented.png");
        let rgba = [255, 0, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255, 0, 0, 0, 0];
        let original = encode(&rgba, 2, 2).unwrap();
        let stamp = fingerprint(&original);
        std::fs::write(&path, &original).unwrap();
        let src = path.to_str().unwrap();
        let edit = Edit::parse(&serde_json::json!({
            "crop":{"x":0,"y":1,"width":2,"height":1},
            "resize":{"width":1,"height":1}
        }))
        .unwrap();
        // Rotate clockwise then mirror -> transpose. Bottom row is blue and transparent.
        let bytes = render(src, &stamp, 0, 1, true, edit).unwrap();
        edit.verify_output(&bytes).unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()))
            .read_info()
            .unwrap();
        let mut pixel = [0; 4];
        decoder.next_frame(&mut pixel).unwrap();
        assert_eq!(pixel, [0, 0, 255, 128]);
        std::fs::write(&path, encode(&[0; 4], 1, 1).unwrap()).unwrap();
        assert!(render(src, &stamp, 0, 1, true, edit).is_err());
    }

    #[test]
    fn export_checks_stamp_and_never_replaces_existing_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("夏天.png");
        let original = encode(&pattern(), 3, 2).unwrap();
        std::fs::write(&path, &original).unwrap();
        let src = path.to_str().unwrap();
        let folder = root.path().to_str().unwrap();
        assert!(render(src, "changed", 0, 1, false, Edit::default()).is_err());
        let rotated = render(src, &fingerprint(&original), 0, 1, false, Edit::default()).unwrap();
        let a = publish(src, folder, &rotated).unwrap();
        let b = publish(src, folder, &rotated).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(src).unwrap(), original);
        assert_eq!(std::fs::read(a["path"].as_str().unwrap()).unwrap(), rotated);
        let image = png::Decoder::new(std::io::Cursor::new(rotated))
            .read_info()
            .unwrap();
        assert_eq!((image.info().width, image.info().height), (2, 3));
    }
}
