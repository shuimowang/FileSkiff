//! WIC runs in the bounded decoder process. Only the host publishes a new
//! copy, after checking the returned dimensions and the preview's source hash.
use crate::i18n::t;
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

pub(super) fn render(
    path: &str,
    stamp: &str,
    page: u32,
    turns: u8,
    flip: bool,
) -> Result<Vec<u8>, String> {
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
    let (pixels, w, h) = transform(pixels, w, h, &bytes, turns, flip);
    encode(&pixels, w, h)
}

pub(super) fn encode(pixels: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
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
    fn export_checks_stamp_and_never_replaces_existing_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("夏天.png");
        let original = encode(&pattern(), 3, 2).unwrap();
        std::fs::write(&path, &original).unwrap();
        let src = path.to_str().unwrap();
        let folder = root.path().to_str().unwrap();
        assert!(render(src, "changed", 0, 1, false).is_err());
        let rotated = render(src, &fingerprint(&original), 0, 1, false).unwrap();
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
