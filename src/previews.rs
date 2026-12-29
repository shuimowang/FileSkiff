mod native;
pub(crate) use native::shortcut_target;
pub(crate) fn linked_directory(path: &std::path::Path) -> Option<String> {
    let link = native::shortcut(path).ok()?;
    let props = link["properties"].as_array()?;
    if props.iter().any(|p| p["kind"] == "arguments") {
        return None;
    }
    let target = props
        .iter()
        .find(|p| p["kind"] == "target" && p["canLocate"] == true)?["text"]
        .as_str()?;
    let target = native::target_path(target)?;
    std::path::Path::new(&target).is_dir().then_some(target)
}
pub(crate) mod export;
mod office;
mod ooxml;
mod pdf_find;
mod picture;
mod sheet;
mod slides;
mod text;
mod word;

pub(crate) mod worker;
pub(crate) use picture::encode as encode_rgba_png;
pub use text::{copy_text, save_text};

use crate::i18n::t;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
mod icon_cache;
use std::ffi::{OsStr, c_void};
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path};
use std::sync::{Mutex, OnceLock};

const IMAGE_CAP: u64 = 96 * 1024 * 1024;
const PDF_CAP: u64 = 64 * 1024 * 1024;
const TEXT_CAP: u64 = 160 * 1024;
const FULL_TEXT_CAP: u64 = 1024 * 1024;
const ARCHIVE_ENTRY_CAP: u64 = 32 * 1024 * 1024;

pub fn read(
    path: &str,
    folder: bool,
    page: u32,
    expanded: bool,
    show_hidden: bool,
    show_protected: bool,
) -> Result<Value, String> {
    let path = Path::new(path);
    if folder {
        return read_folder(path, expanded, show_hidden, show_protected);
    }
    let ext = extension(path);
    // Route by type before touching the filesystem. In particular, an APK
    // is not a ZIP preview request, even if it has a ZIP signature.
    let open = || File::open(path).map_err(|e| e.to_string());
    if image_mime(&ext).is_some() {
        let bytes = get_bytes(open()?, IMAGE_CAP, t("图片", "Image"))?;
        let mut result = image(&ext, &bytes, expanded, page)?;
        if result["width"].is_u64() && result["height"].is_u64() {
            let (w, h) = (
                result["width"].as_u64().unwrap(),
                result["height"].as_u64().unwrap(),
            );
            if w * h <= picture::MAX_PIXELS && w.max(h) <= picture::MAX_SIDE as u64 {
                result["pictureStamp"] = picture::fingerprint(&bytes).into();
            }
        }
        return Ok(result);
    }
    match ext.as_str() {
        "pdf" => local_pdf_page(path, page, native::PdfView::Preview { expanded }, None),
        "pptx" | "pptm" => {
            let bytes = get_bytes(open()?, office::LIMIT, t("Office 文档", "Office document"))?;
            slides::read(&bytes, page)
        }
        "xlsx" | "xlsm" | "docx" | "docm" => office::local(path, None),
        "lnk" => native::shortcut(path),
        "zip" => text::zip_listing(open()?),
        _ if ARCHIVE_EXTS.contains(&ext.as_str()) => Ok(json!({"kind":"archive"})),
        _ if is_text(path, &ext) => {
            let cap = if expanded { FULL_TEXT_CAP } else { TEXT_CAP };
            let file = open()?;
            let bytes = read_prefix(&file, cap)?;
            let source = expanded.then_some((path, &file));
            Ok(text::preview(&ext, &bytes, cap, source))
        }
        _ => Ok(external(t(
            "此格式可用默认程序打开。",
            "Open this file in its default app.",
        ))),
    }
}

fn check_pdf_request(path: &Path, stamp: &str) -> Result<(), String> {
    if !path.is_absolute()
        || extension(path) != "pdf"
        || stamp.len() != 64
        || !stamp
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(worker::failed());
    }
    Ok(())
}

// Both WinRT and the optional text filter see the exact bytes that were
// hashed. Never reopen the source between verification and decoding.
fn pdf_source(path: &Path, expected: Option<&str>) -> Result<(Vec<u8>, String), String> {
    if let Some(stamp) = expected {
        check_pdf_request(path, stamp)?;
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    let bytes = get_bytes(file, PDF_CAP, t("PDF 文件", "PDF"))?;
    let stamp = picture::fingerprint(&bytes);
    if expected.is_some_and(|s| s != stamp) {
        return Err(t(
            "PDF 已变化，请重新预览。",
            "The PDF changed. Reopen the preview.",
        )
        .into());
    }
    Ok((bytes, stamp))
}

fn local_pdf_page(
    path: &Path,
    page: u32,
    view: native::PdfView,
    expected: Option<&str>,
) -> Result<Value, String> {
    let (bytes, stamp) = pdf_source(path, expected)?;
    let mut result = native::pdf(&bytes, page, view)?;
    if result["kind"] == "pdf" {
        result["pdfStamp"] = stamp.into();
    }
    Ok(result)
}

fn pdf_text_source(path: &Path, expected: &str) -> Result<(Vec<u8>, u32), String> {
    let (bytes, _) = pdf_source(path, Some(expected))?;
    let count = native::pdf_count(&bytes)?;
    Ok((bytes, count))
}

fn search_pdf(path: &Path, expected: &str, query: &str) -> Result<Value, String> {
    pdf_find::validate_query(query)?;
    let (bytes, count) = pdf_text_source(path, expected)?;
    pdf_find::search(&bytes, query, count)
}

fn pdf_page_text(path: &Path, expected: &str, page: u32) -> Result<Value, String> {
    let (bytes, count) = pdf_text_source(path, expected)?;
    pdf_find::page_text(&bytes, page, count)
}

pub fn read_member(name: &str, data: Vec<u8>, page: u32) -> Result<Value, String> {
    if data.len() as u64 > ARCHIVE_ENTRY_CAP {
        return Err(t(
            "条目超过 32 MiB，请解压后打开。",
            "This entry exceeds 32 MiB. Extract it before opening.",
        )
        .into());
    }
    let path = Path::new(name);
    let ext = extension(path);
    if image_mime(&ext).is_some() {
        return image(&ext, &data, true, page);
    }
    match ext.as_str() {
        "pdf" => native::pdf(&data, page, native::PdfView::Member),
        "pptx" | "pptm" => slides::read(&data, page),
        "xlsx" | "xlsm" | "docx" | "docm" => office::read(&ext, &data, None),
        "zip" => text::zip_listing(Cursor::new(data)),
        _ if is_text(path, &ext) => {
            let cap = FULL_TEXT_CAP;
            let end = (cap as usize + 1).min(data.len());
            Ok(text::preview(&ext, &data[..end], cap, None))
        }
        _ => Ok(external(t(
            "此格式可解压后用默认程序打开。",
            "Extract this entry and open it in its default app.",
        ))),
    }
}

pub fn web_assets(path: &str, refs: &[String]) -> Result<Value, String> {
    let source = Path::new(path);
    if !source.is_absolute() || !matches!(extension(source).as_str(), "html" | "htm" | "svg") {
        return Err(t(
            "此格式没有网页预览资源。",
            "This format has no web preview assets.",
        )
        .into());
    }
    let source = fs::canonicalize(source).map_err(|e| e.to_string())?;
    // Match local preview scope. UNC references and junctions outside the document tree are skipped.
    if crate::clean_path(&source).starts_with(r"\\") {
        return Ok(json!({}));
    }
    let Some(root) = source.parent() else {
        return Ok(json!({}));
    };
    let mut output = serde_json::Map::new();
    let mut budget = 4 * 1024 * 1024;
    for name in refs.iter().take(48) {
        let relative = Path::new(name);
        if output.contains_key(name)
            || name.contains(':')
            || !relative
                .components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        {
            continue;
        }
        let Some(asset) = fs::canonicalize(root.join(relative))
            .ok()
            .filter(|path| path.starts_with(root) && path.is_file())
        else {
            continue;
        };
        let ext = extension(&asset);
        let mime = match ext.as_str() {
            "svg" => Some("image/svg+xml"),
            "woff" => Some("font/woff"),
            "woff2" => Some("font/woff2"),
            "ttf" => Some("font/ttf"),
            "otf" => Some("font/otf"),
            _ => image_mime(&ext).flatten(),
        };
        if ext != "css" && mime.is_none() {
            continue;
        }
        let cap = if ext == "css" {
            budget.min(256 * 1024)
        } else {
            budget.min(1024 * 1024)
        };
        let Ok(bytes) = File::open(asset)
            .map_err(|e| e.to_string())
            .and_then(|file| get_bytes(file, cap, t("网页资源", "Web resource")))
        else {
            continue;
        };
        budget -= bytes.len() as u64;
        let value = if let Some(mime) = mime {
            json!({"uri":data_uri(mime, &bytes)})
        } else {
            json!({"css":text::preview("css", &bytes, cap, None)["text"]})
        };
        output.insert(name.clone(), value);
    }
    Ok(Value::Object(output))
}

fn read_folder(
    path: &Path,
    expanded: bool,
    show_hidden: bool,
    show_protected: bool,
) -> Result<Value, String> {
    let limit = if expanded { 250 } else { 40 };
    let mut entries = Vec::new();
    for item in fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
    {
        let Ok(metadata) = item.metadata() else {
            continue;
        };
        let attrs = metadata.file_attributes();
        let folder = attrs & 0x10 != 0;
        let hidden = attrs & 0x2 != 0;
        let system = attrs & 0x4 != 0;
        if hidden && (!show_hidden || (system && !show_protected)) {
            continue;
        }
        entries.push((
            item.file_name().to_string_lossy().into_owned(),
            crate::clean_path(&item.path()),
            folder,
            if folder { 0 } else { metadata.len() },
        ));
        if entries.len() > limit {
            break;
        }
    }
    let more = entries.len() > limit;
    entries.truncate(limit);
    entries.sort_unstable_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    let items: Vec<Value> = entries
        .into_iter()
        .map(|(name, path, dir, size)| json!({"name":name,"path":path,"isDir":dir,"size":size}))
        .collect();
    Ok(json!({"kind":"folder","items":items,"more":more}))
}

const IMAGES: &[(&str, Option<&str>)] = &[
    ("jpg", Some("image/jpeg")),
    ("jpeg", Some("image/jpeg")),
    ("jfif", Some("image/jpeg")),
    ("png", Some("image/png")),
    ("gif", Some("image/gif")),
    ("webp", Some("image/webp")),
    ("bmp", Some("image/bmp")),
    ("dib", Some("image/bmp")),
    ("ico", Some("image/x-icon")),
    ("avif", Some("image/avif")),
    ("tif", None),
    ("tiff", None),
    ("heic", None),
    ("heif", None),
    ("wdp", None),
    ("jxr", None),
];

fn image_mime(ext: &str) -> Option<Option<&'static str>> {
    IMAGES
        .iter()
        .find_map(|(suffix, value)| (*suffix == ext).then_some(*value))
}

fn image(ext: &str, bytes: &[u8], expanded: bool, page: u32) -> Result<Value, String> {
    match native::image(bytes, if expanded { 2400 } else { 720 }, page) {
        Ok(data) => Ok(data),
        Err(error) => {
            // Chromium can decode WebP and AVIF on systems without the optional WIC codecs.
            if !matches!(ext, "webp" | "avif" | "gif") || bytes.len() > 8 * 1024 * 1024 {
                return Err(error);
            }
            let mime = image_mime(ext).flatten().ok_or(error)?;
            Ok(json!({"kind":"image", "uri":data_uri(mime,bytes)}))
        }
    }
}

const MEDIA: &[(&str, (&str, bool))] = &[
    ("mp3", ("audio/mpeg", false)),
    ("wav", ("audio/wav", false)),
    ("m4a", ("audio/mp4", false)),
    ("aac", ("audio/aac", false)),
    ("wma", ("audio/x-ms-wma", false)),
    ("ogg", ("audio/ogg", false)),
    ("oga", ("audio/ogg", false)),
    ("opus", ("audio/ogg", false)),
    ("flac", ("audio/flac", false)),
    ("mid", ("audio/midi", false)),
    ("midi", ("audio/midi", false)),
    ("mp4", ("video/mp4", true)),
    ("m4v", ("video/mp4", true)),
    ("mov", ("video/quicktime", true)),
    ("avi", ("video/x-msvideo", true)),
    ("wmv", ("video/x-ms-wmv", true)),
    ("mpg", ("video/mpeg", true)),
    ("mpeg", ("video/mpeg", true)),
    ("mkv", ("video/x-matroska", true)),
    ("webm", ("video/webm", true)),
];

pub(crate) fn media_mime(ext: &str) -> Option<(&'static str, bool)> {
    MEDIA
        .iter()
        .find_map(|(suffix, value)| (*suffix == ext).then_some(*value))
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase()
}

const TEXT: &str = "txt md markdown log rst csv tsv json jsonl jsonc yaml yml toml ini cfg conf config xml xaml xshd html htm svg py rs js ts jsx tsx css scss less c h cc cpp hpp cs csproj fs fsproj vb vbproj go java sh ps1 cmd bat sql reg diff patch lua tex srt vtt asm java kt gradle swift vue dart properties env gitignore gitmodules editorconfig gitattributes props targets sln slnx rb php";

const TEXT_NAMES: &[&str] = &[
    ".editorconfig",
    ".gitignore",
    ".gitattributes",
    ".env",
    "dockerfile",
    "makefile",
    "license",
    "notice",
];
const ARCHIVE_EXTS: &[&str] = &[
    "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst", "cab", "iso",
];
const DOCUMENTS: &[&str] = &["pdf", "docx", "docm", "xlsx", "xlsm", "pptx", "pptm", "zip"];

fn is_text(path: &Path, ext: &str) -> bool {
    ext.is_empty()
        || TEXT.split_ascii_whitespace().any(|item| item == ext)
        || path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| TEXT_NAMES.iter().any(|s| name.eq_ignore_ascii_case(s)))
}

fn common_extensions() -> impl Iterator<Item = &'static str> {
    TEXT.split_ascii_whitespace()
        .chain(IMAGES.iter().map(|(suffix, _)| *suffix))
        .chain(MEDIA.iter().map(|(suffix, _)| *suffix))
        .chain(DOCUMENTS.iter().copied())
}

/// Send only supported names to the UI. Unknown binaries never need to be
/// opened just to find out whether Quick Look can display them.
pub(crate) fn formats() -> Value {
    json!({"common":common_extensions().collect::<Vec<_>>(),
        "local":ARCHIVE_EXTS.iter().copied().chain(["lnk"]).collect::<Vec<_>>(),
        "names":TEXT_NAMES})
}

pub(crate) fn supports_member(name: &str) -> bool {
    let path = Path::new(name);
    let ext = extension(path);
    is_text(path, &ext) || common_extensions().any(|s| s == ext)
}

fn check_size(size: u64, cap: u64, label: &str) -> Result<(), String> {
    if size > cap {
        let limit = cap / (1024 * 1024);
        return Err(crate::i18n::fmt!(
            "{label}超过 {limit} MiB，请用默认程序打开。",
            "{label} exceeds {limit} MiB. Open it in its default app."; label, limit
        ));
    }
    Ok(())
}

fn read_prefix(reader: impl Read, cap: u64) -> Result<Vec<u8>, String> {
    let mut buffer = Vec::new();
    reader
        .take(cap + 1)
        .read_to_end(&mut buffer)
        .map_err(|e| e.to_string())?;
    Ok(buffer)
}

fn get_bytes(reader: File, cap: u64, label: &str) -> Result<Vec<u8>, String> {
    check_size(
        reader.metadata().map_err(|e| e.to_string())?.len(),
        cap,
        label,
    )?;
    let bytes = read_prefix(reader, cap)?;
    // The source may grow while it is being read.
    check_size(bytes.len() as u64, cap, label)?;
    Ok(bytes)
}

fn data_uri(mime: &str, data: &[u8]) -> String {
    format!("data:{mime};base64,{}", STANDARD.encode(data))
}

fn external(note: &str) -> Value {
    json!({"kind":"external","note":note})
}

static ICONS: OnceLock<Mutex<icon_cache::Icons>> = OnceLock::new();

pub(crate) fn invalidate_icons(changed: &impl Fn(&str) -> bool, all_types: bool) {
    if let Some(cache) = ICONS.get()
        && let Ok(mut state) = cache.lock()
    {
        state.invalidate(changed, all_types);
    }
}

pub fn icons(args: &Value) -> Result<Value, String> {
    let entries = args["entries"]
        .as_array()
        .ok_or(t("缺少图标项目。", "Missing icon entries."))?;
    let cache = ICONS.get_or_init(|| Mutex::new(icon_cache::Icons::default()));
    let tile = args["tile"].as_bool().unwrap_or(false);
    let apartment = crate::thumbnails::Apartment::new().ok();
    let mut values = serde_json::Map::new();
    for entry in entries.iter().take(48) {
        let Some(path) = entry["path"].as_str().filter(|v| !v.contains('\0')) else {
            continue;
        };
        let folder = entry["isDir"].as_bool().unwrap_or(false);
        let extension = Path::new(path)
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let exact = (tile && folder)
            || matches!(extension.as_str(), "exe" | "lnk" | "ico" | "url")
            || Path::new(path).parent().is_none()
            || entry["exact"].as_bool().unwrap_or(false);
        let key = if exact {
            path.to_string()
        } else if folder {
            "directory".into()
        } else {
            format!("ext:{extension}")
        };
        let key = if tile { format!("tile:{key}") } else { key };
        let version = entry["iconStamp"]
            .as_str()
            .filter(|v| v.len() <= 96)
            .unwrap_or_default();
        let fresh = args["fresh"] == true || entry["fresh"] == true;
        let (stamp, cached) = cache
            .lock()
            .ok()
            .map(|mut state| {
                let value = if fresh {
                    None
                } else {
                    state.get(&key, version)
                };
                (state.revision, value)
            })
            .unwrap_or_default();
        let image = cached.or_else(|| {
            if tile && args["preload"] == true && !icon_cache::local_drive(Path::new(path)) {
                return None;
            }
            let generic = format!("item.{extension}");
            let source = if exact {
                path
            } else if folder {
                "folder"
            } else {
                &generic
            };
            let image = (!folder && extension == "ico")
                .then(|| read_icon_file(Path::new(path), tile))
                .flatten()
                .or_else(|| {
                    apartment
                        .as_ref()
                        .filter(|_| tile)
                        .and_then(|com| com.tile_icon(Path::new(path)))
                })
                .or_else(|| render_icon(source, folder, exact))?;
            if let Ok(mut guard) = cache.lock()
                && guard.revision == stamp
            {
                guard.put(key, version, &image);
            }
            Some(image)
        });
        if let Some(image) = image {
            values.insert(path.into(), Value::String(image));
        }
    }
    Ok(Value::Object(values))
}

#[repr(C)]
struct ShellFileInfo {
    icon: isize,
    icon_index: i32,
    attributes: u32,
    display_name: [u16; 260],
    type_name: [u16; 80],
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    size_image: u32,
    x: i32,
    y: i32,
    used: u32,
    important: u32,
    colors: u32,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFileInfoW(
        path: *const u16,
        attributes: u32,
        info: *mut ShellFileInfo,
        len: u32,
        flags: u32,
    ) -> usize;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(h: isize) -> isize;
    fn CreateDIBSection(
        h: isize,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: isize,
        offset: u32,
    ) -> isize;
    fn SelectObject(h: isize, object: isize) -> isize;
    fn DeleteObject(h: isize) -> i32;
    fn DeleteDC(h: isize) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn DestroyIcon(h: isize) -> i32;
    fn DrawIconEx(
        h: isize,
        x: i32,
        y: i32,
        icon: isize,
        width: i32,
        height: i32,
        step: u32,
        brush: isize,
        flags: u32,
    ) -> i32;
}
// SHGetFileInfo can keep returning the old system-image-list entry for a
// rewritten .ico, even after a manual refresh. Ask Windows for a private,
// size-specific frame only for small resident files on fixed drives.
fn read_icon_file(path: &Path, tile: bool) -> Option<String> {
    use windows_sys::Win32::{
        Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
        UI::WindowsAndMessaging::{IMAGE_ICON, LR_LOADFROMFILE, LoadImageW},
    };
    if !icon_cache::local_drive(path) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file()
        || !(22..=4 * 1024 * 1024).contains(&meta.len())
        || !crate::thumbnails::resident(meta.file_attributes())
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return None;
    }
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let side = if tile { 128 } else { 24 };
    // Without LR_SHARED the returned HICON belongs to render_owned_icon.
    let icon = unsafe {
        LoadImageW(
            std::ptr::null_mut(),
            wide.as_ptr(),
            IMAGE_ICON,
            side,
            side,
            LR_LOADFROMFILE,
        )
    };
    if icon.is_null() {
        return None;
    }
    if tile {
        render_owned_icon::<128>(icon as isize)
    } else {
        render_owned_icon::<24>(icon as isize)
    }
}

fn render_icon(path: &str, folder: bool, exact: bool) -> Option<String> {
    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    let mut info: ShellFileInfo = unsafe { std::mem::zeroed() };
    let flags = 0x100 | 0x1 | if exact { 0 } else { 0x10 };
    let found = unsafe {
        SHGetFileInfoW(
            wide.as_ptr(),
            if folder { 0x10 } else { 0x80 },
            &mut info,
            std::mem::size_of::<ShellFileInfo>() as u32,
            flags,
        )
    };
    if found == 0 || info.icon == 0 {
        return None;
    }
    render_owned_icon::<24>(info.icon)
}

// Shell namespace items do not necessarily implement IShellItemImageFactory.
// Use the actual stock icon resource at large size, falling back to HICON.
pub(crate) fn recycle_bin_icon(full: bool) -> Option<String> {
    use windows_sys::Win32::UI::Shell::*;
    let kind = if full {
        SIID_RECYCLERFULL
    } else {
        SIID_RECYCLER
    };
    let mut stock = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    let mut icon = std::ptr::null_mut();
    unsafe {
        if SHGetStockIconInfo(kind, SHGSI_ICONLOCATION, &mut stock) >= 0 && stock.szPath[0] != 0 {
            let _ = SHDefExtractIconW(
                stock.szPath.as_ptr(),
                stock.iIcon,
                0,
                &mut icon,
                std::ptr::null_mut(),
                128,
            );
        }
        if icon.is_null() && SHGetStockIconInfo(kind, SHGSI_ICON | SHGSI_LARGEICON, &mut stock) >= 0
        {
            icon = stock.hIcon;
        }
    }
    if icon.is_null() {
        return None;
    }
    render_owned_icon::<128>(icon as isize)
}

fn render_owned_icon<const SIDE: i32>(handle: isize) -> Option<String> {
    let mut raw = std::ptr::null_mut();
    let bitmap_info = BitmapInfo {
        size: 40,
        width: SIDE,
        height: -SIDE,
        planes: 1,
        bits: 32,
        compression: 0,
        size_image: 0,
        x: 0,
        y: 0,
        used: 0,
        important: 0,
        colors: 0,
    };
    let color = unsafe {
        let dc = CreateCompatibleDC(0);
        let dib = if dc != 0 {
            CreateDIBSection(dc, &bitmap_info, 0, &mut raw, 0, 0)
        } else {
            0
        };
        let result = if dib != 0 && !raw.is_null() {
            let previous = SelectObject(dc, dib);
            let buf = std::slice::from_raw_parts_mut(raw as *mut u8, (SIDE * SIDE * 4) as usize);
            buf.fill(0);
            let shown = DrawIconEx(dc, 0, 0, handle, SIDE, SIDE, 0, 0, 3) != 0;
            SelectObject(dc, previous);
            shown.then(|| buf.to_vec())
        } else {
            None
        };
        if dib != 0 {
            DeleteObject(dib);
        }
        if dc != 0 {
            DeleteDC(dc);
        }
        DestroyIcon(handle);
        result
    }?;
    let alpha = color.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    let rgba: Vec<u8> = color
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = if alpha {
                p[3]
            } else if p[..3].iter().any(|&c| c != 0) {
                255
            } else {
                0
            };
            let straight = |c: u8| {
                if a > 0 && alpha {
                    ((c as u32 * 255 / a as u32).min(255)) as u8
                } else {
                    c
                }
            };
            [straight(p[2]), straight(p[1]), straight(p[0]), a]
        })
        .collect();
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, SIDE as u32, SIDE as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
    }
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "qingyu-preview-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn assert_png(result: &Value) {
        let (_, payload) = result["uri"].as_str().unwrap().split_once(',').unwrap();
        let bytes = STANDARD.decode(payload).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    fn two_page_pdf() -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 180 120] /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 240] /Contents 5 0 R >>",
            "<< /Length 23 >>\nstream\n1 0 0 rg 2 2 60 15 re f\nendstream",
        ];
        let mut offset = vec![0];
        for (index, object) in objects.iter().enumerate() {
            offset.push(pdf.len());
            write!(pdf, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
        }
        let xref = pdf.len();
        write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", offset.len()).unwrap();
        for pos in offset.iter().skip(1) {
            writeln!(pdf, "{pos:010} 00000 n ").unwrap();
        }
        write!(
            pdf,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offset.len()
        )
        .unwrap();
        pdf
    }

    #[test]
    fn pdf_pages_render_to_png_using_windows() {
        let result = read_member("旅行手册.pdf", two_page_pdf(), 1).unwrap();
        assert_eq!(result["kind"], "pdf");
        assert_eq!(result["page"], 1);
        assert_eq!(result["pageCount"], 2);
        assert!(result.get("pdfStamp").is_none());
        assert!(result.get("pageWidth").is_none());
        assert_png(&result);
    }

    #[test]
    fn local_pdf_pages_report_their_own_dips_pixels_and_source_stamp() {
        let fixture = Fixture::new();
        let path = fixture.0.join("尺寸不同的页面.PDF");
        let pdf = two_page_pdf();
        fs::write(&path, &pdf).unwrap();
        let stamp = picture::fingerprint(&pdf);
        assert_eq!(native::pdf_count(&pdf).unwrap(), 2);
        let mut previews = [0u32; 2];
        for (page, edge, expanded) in [
            (0, 760, Some(false)),
            (1, 1750, Some(true)),
            (0, 1200, None),
            (1, 2400, None),
        ] {
            let result = match expanded {
                Some(expand) => read(path.to_str().unwrap(), false, page, expand, false, false),
                None => local_pdf_page(&path, page, native::PdfView::Page { edge }, Some(&stamp)),
            }
            .unwrap();
            assert_eq!(result["kind"], "pdf");
            assert_eq!(result["pdfStamp"], stamp);
            assert_eq!(result["page"], page);
            assert_eq!(result["pageCount"], 2);
            let (w, h) = if page == 0 {
                (240.0, 160.0)
            } else {
                (160.0, 320.0)
            };
            assert!((result["pageWidth"].as_f64().unwrap() - w).abs() < 0.5);
            assert!((result["pageHeight"].as_f64().unwrap() - h).abs() < 0.5);
            let payload = result["uri"]
                .as_str()
                .unwrap()
                .strip_prefix("data:image/png;base64,")
                .unwrap();
            let bytes = STANDARD.decode(payload).unwrap();
            let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()));
            let info = decoder.read_header_info().unwrap();
            assert_eq!(result["width"], info.width);
            assert_eq!(result["height"], info.height);
            // WinRT's destination edge is measured in DIPs. At 125% display
            // scaling a 760-DIP request can produce a 950-pixel PNG.
            let side = info.width.max(info.height);
            let preview = &mut previews[page as usize];
            if expanded.is_some() {
                *preview = side;
            } else {
                assert!(side > *preview && *preview > 0);
            }
            assert!((f64::from(info.width) / f64::from(info.height) - w / h).abs() < 0.01);
        }
        assert!(
            local_pdf_page(&path, 2, native::PdfView::Page { edge: 760 }, Some(&stamp)).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), pdf);
    }

    #[test]
    fn page_and_find_reject_an_equal_size_replacement_before_decoding() {
        let fixture = Fixture::new();
        let file = fixture.0.join("verified.pdf");
        let mut bytes = two_page_pdf();
        fs::write(&file, &bytes).unwrap();
        let stamp = picture::fingerprint(&bytes);
        let i = bytes.windows(8).position(|s| s == b"1 0 0 rg").unwrap();
        bytes[i] = b'0';
        fs::write(&file, &bytes).unwrap();
        let expected = t(
            "PDF 已变化，请重新预览。",
            "The PDF changed. Reopen the preview.",
        );
        let error = local_pdf_page(&file, 0, native::PdfView::Page { edge: 760 }, Some(&stamp))
            .unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(search_pdf(&file, &stamp, "sample").unwrap_err(), expected);
        assert_eq!(pdf_page_text(&file, &stamp, 0).unwrap_err(), expected);
        assert_eq!(fs::read(file).unwrap(), bytes);
    }

    #[test]
    fn wic_decodes_local_and_archive_images() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 4, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[0x80; 24]).unwrap();
        }
        let sample = Fixture::new();
        let file = sample.0.join("脚本旁的图片.png");
        fs::write(&file, &bytes).unwrap();
        for result in [
            read(file.to_str().unwrap(), false, 0, false, false, false).unwrap(),
            read_member("旅行/照片.png", bytes, 0).unwrap(),
        ] {
            assert_eq!(result["width"], 4);
            assert_eq!(result["height"], 2);
            assert_png(&result);
        }
    }

    #[test]
    fn word_and_nested_zip_are_previewed_without_extraction() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            writer
                .start_file(
                    "word/document.xml",
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            writer
                .write_all(
                    "<w:document xmlns:w='word'><w:p><w:t>青屿周计划</w:t></w:p></w:document>"
                        .as_bytes(),
                )
                .unwrap();
            writer.finish().unwrap();
        }
        let bytes = cursor.into_inner();
        assert_eq!(
            read_member("周计划.docx", bytes.clone(), 0).unwrap()["entries"][0]["runs"][0]["text"],
            "青屿周计划"
        );
        assert_eq!(
            read_member("nested.zip", bytes, 0).unwrap()["items"][0],
            "word/document.xml"
        );
    }

    #[test]
    fn html_assets_are_confined_and_text_saves_preserve_bom_and_newlines() {
        let sample = Fixture::new();
        let directory = sample.0.join("site");
        fs::create_dir(&directory).unwrap();
        let html = directory.join("index.html");
        fs::write(&html, "<p>本地预览</p>").unwrap();
        fs::write(directory.join("theme.css"), "body{color:green}").unwrap();
        fs::write(sample.0.join("private.css"), "do not expose").unwrap();
        let data = web_assets(
            html.to_str().unwrap(),
            &["theme.css".into(), "../private.css".into()],
        )
        .unwrap();
        assert_eq!(data["theme.css"]["css"], "body{color:green}");
        assert!(data.get("../private.css").is_none());
        let text = directory.join("日记.txt");
        fs::write(&text, b"\xef\xbb\xbfFirst\r\nSecond\r\n").unwrap();
        let path = text.to_str().unwrap();
        let original = read(path, false, 0, true, false, false).unwrap();
        let token = original["editToken"].as_str().unwrap();
        save_text(path, token, "First\nThird\n").unwrap();
        assert_eq!(fs::read(&text).unwrap(), b"\xef\xbb\xbfFirst\r\nThird\r\n");
        assert!(save_text(path, token, "overwrite").is_err());
    }
}

#[cfg(test)]
mod preview_policy_tests {
    use super::*;

    #[test]
    fn unsupported_files_need_neither_metadata_nor_content() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "sample.apk",
            "MULTI.APK",
            "a.zip.apks",
            "a.XAPK",
            "program.exe",
            "bin.dll",
            "random.xyz",
        ] {
            let p = root.path().join(name);
            assert!(!p.exists());
            assert_eq!(
                read(p.to_str().unwrap(), false, 0, true, false, false).unwrap()["kind"],
                "external"
            );
            assert!(!supports_member(name));
        }
        let folder = root.path().join("reports.apk");
        fs::create_dir(&folder).unwrap();
        assert_eq!(
            read(folder.to_str().unwrap(), true, 0, true, false, false).unwrap()["kind"],
            "folder"
        );
    }

    #[test]
    fn member_and_local_support_match_the_ui() {
        let types = formats();
        for suffix in types["common"].as_array().unwrap() {
            assert!(supports_member(&format!(
                "demo.{}",
                suffix.as_str().unwrap()
            )));
        }
        for name in [
            "sample.jpg",
            "DEMO.pdf",
            "中文.WEBP",
            "record.MP4",
            "sheet.csv",
            "readme",
            "document.docx",
            "工作簿.XLSX",
            "财务.xlsm",
            "备忘.docm",
            "方案.PPTX",
            "路演.pptm",
            "source.zip",
        ] {
            assert!(supports_member(name));
        }
        assert!(!supports_member("target.lnk"));
        assert!(!supports_member("nested.7z"));
        assert!(check_size(PDF_CAP, PDF_CAP, "PDF").is_ok());
        assert!(check_size(PDF_CAP + 1, PDF_CAP, "PDF").is_err());
    }
}
