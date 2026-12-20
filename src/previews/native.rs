use super::{data_uri, external};
use crate::i18n::t;
use serde_json::{Value, json};
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Foundation::TimeSpan,
    Media::{
        MediaProperties::{AudioEncodingQuality, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::MediaTranscoder,
    },
    Storage::{
        StorageFile,
        Streams::{DataReader, DataWriter, InMemoryRandomAccessStream},
    },
    Win32::{
        Graphics::Imaging::{
            CLSID_WICImagingFactory, CLSID_WICPngEncoder, GUID_WICPixelFormat32bppRGBA,
            IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
            WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink},
    },
    core::{HSTRING, Interface, PCWSTR},
};

struct Apartment;

impl Apartment {
    fn open() -> windows::core::Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn pdf_error(e: windows::core::Error) -> String {
    crate::i18n::fmt!("无法预览 PDF：{e}", "Could not preview the PDF: {e}"; e)
}

pub fn transcode(path: &str, video: bool, start: u64) -> Result<(Vec<u8>, u64), String> {
    const TICKS_PER_SECOND: i64 = 10_000_000;
    let read = || -> windows::core::Result<_> {
        let _apartment = Apartment::open()?;
        let source = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let details = source.Properties()?;
        let (profile, duration) = if video {
            let properties = details.GetVideoPropertiesAsync()?.join()?;
            let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::Vga)?;
            let (width, height) = (properties.Width()?, properties.Height()?);
            if width > 0 && height > 0 {
                let ratio = (640.0 / width.max(height) as f64).min(1.0);
                let encoding = profile.Video()?;
                encoding.SetWidth(((width as f64 * ratio) as u32).max(2) & !1)?;
                encoding.SetHeight(((height as f64 * ratio) as u32).max(2) & !1)?;
                encoding.SetBitrate(1_200_000)?;
            }
            (profile, properties.Duration()?.Duration)
        } else {
            let properties = details.GetMusicPropertiesAsync()?.join()?;
            (
                MediaEncodingProfile::CreateM4a(AudioEncodingQuality::Medium)?,
                properties.Duration()?.Duration,
            )
        };
        let input = source.OpenReadAsync()?.join()?;
        let output = InMemoryRandomAccessStream::new()?;
        let convert = MediaTranscoder::new()?;
        let start_at = (start as i64).saturating_mul(TICKS_PER_SECOND);
        let end_at = start_at.saturating_add(super::MEDIA_SEGMENT as i64 * TICKS_PER_SECOND);
        if start > 0 {
            if start_at >= duration {
                return Ok(None);
            }
            convert.SetTrimStartTime(TimeSpan { Duration: start_at })?;
        }
        if duration == 0 || duration > end_at {
            convert.SetTrimStopTime(TimeSpan { Duration: end_at })?;
        }
        let ready = convert
            .PrepareStreamTranscodeAsync(&input, &output, &profile)?
            .join()?;
        if !ready.CanTranscode()? {
            return Ok(None);
        }
        ready.TranscodeAsync()?.join()?;
        let size = output.Size()?;
        if size == 0 || size > 24 * 1024 * 1024 {
            return Ok(None);
        }
        let reader = DataReader::CreateDataReader(&output.GetInputStreamAt(0)?)?;
        let actual = reader.LoadAsync(size as u32)?.join()?;
        let mut bytes = vec![0; actual as usize];
        reader.ReadBytes(&mut bytes)?;
        let duration_sec = duration.saturating_add(TICKS_PER_SECOND - 1) / TICKS_PER_SECOND;
        Ok(Some((bytes, duration_sec.max(0) as u64)))
    };
    read().ok().flatten().ok_or_else(|| {
        t(
            "Windows 没有可用于此媒体的预览解码器，请用默认程序打开。",
            "Windows has no suitable codec for this preview. Open the file in its default app.",
        )
        .into()
    })
}

#[derive(Clone, Copy)]
pub(super) enum PdfView {
    Member,
    Preview { expanded: bool },
    Page { edge: u32 },
}

pub(super) fn pdf_edge(edge: u32) -> bool {
    matches!(edge, 760 | 1200 | 1750 | 2400)
}

// Keep the apartment and backing stream alive through the requested operation.
// In particular, a count for text search never opens or rasterizes a page.
fn with_document<T>(
    bytes: &[u8],
    read: impl FnOnce(&PdfDocument, u32) -> Result<T, String>,
) -> Result<T, String> {
    let _apartment = Apartment::open().map_err(pdf_error)?;
    let source = InMemoryRandomAccessStream::new().map_err(pdf_error)?;
    let load = || -> windows::core::Result<_> {
        let writer = DataWriter::CreateDataWriter(&source.GetOutputStreamAt(0)?)?;
        writer.WriteBytes(bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        source.Seek(0)?;
        let document = PdfDocument::LoadFromStreamAsync(&source)?.join()?;
        let count = document.PageCount()?;
        Ok((document, count))
    };
    let (document, count) = load().map_err(pdf_error)?;
    read(&document, count)
}

fn no_pages() -> &'static str {
    t(
        "PDF 文件没有可显示的页面。",
        "This PDF has no pages to display.",
    )
}

pub(super) fn pdf_count(bytes: &[u8]) -> Result<u32, String> {
    with_document(bytes, |_, count| {
        (count != 0)
            .then_some(count)
            .ok_or_else(|| no_pages().into())
    })
}

pub(super) fn pdf(bytes: &[u8], page: u32, view: PdfView) -> Result<Value, String> {
    let edge = match view {
        PdfView::Member | PdfView::Preview { expanded: true } => 1750,
        PdfView::Preview { expanded: false } => 760,
        PdfView::Page { edge } if pdf_edge(edge) => edge,
        PdfView::Page { .. } => return Err(super::worker::failed()),
    };
    with_document(bytes, |document, count| {
        let exact = matches!(view, PdfView::Page { .. });
        if count == 0 {
            return if exact {
                Err(no_pages().into())
            } else {
                Ok(external(no_pages()))
            };
        }
        if exact && page >= count {
            return Err(t("PDF 页码超出范围。", "PDF page out of range.").into());
        }
        let page = page.min(count - 1);
        let sheet = document.GetPage(page).map_err(pdf_error)?;
        let rendered = render_pdf(&sheet, edge, !matches!(view, PdfView::Member));
        let closed = sheet.Close();
        let mut result = rendered.map_err(pdf_error)?;
        closed.map_err(pdf_error)?;
        if result["kind"] != "pdf" {
            if exact {
                return Err(result["note"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(super::worker::failed));
            }
            return Ok(result);
        }
        result["page"] = page.into();
        result["pageCount"] = count.into();
        Ok(result)
    })
}

fn render_pdf(sheet: &PdfPage, edge: u32, local: bool) -> windows::core::Result<Value> {
    let size = sheet.Size()?;
    if !size.Width.is_finite()
        || !size.Height.is_finite()
        || size.Width <= 0.0
        || size.Height <= 0.0
    {
        return Ok(external(t("PDF 页面尺寸无效。", "Invalid PDF page size.")));
    }
    // Compute in f64 even for subnormal but positive page dimensions.
    let scale = f64::from(edge) / f64::from(size.Width.max(size.Height));
    let width = (f64::from(size.Width) * scale).round().max(1.0) as u32;
    let height = (f64::from(size.Height) * scale).round().max(1.0) as u32;
    let output = InMemoryRandomAccessStream::new()?;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    options.SetDestinationHeight(height)?;
    options.SetBitmapEncoderId(CLSID_WICPngEncoder)?;
    sheet
        .RenderWithOptionsToStreamAsync(&output, &options)?
        .join()?;
    let len = output.Size()?;
    if len == 0 || len > 16 * 1024 * 1024 {
        return Ok(external(t(
            "PDF 页面超出预览范围。",
            "This PDF page is too large to preview.",
        )));
    }
    let reader = DataReader::CreateDataReader(&output.GetInputStreamAt(0)?)?;
    let actual = reader.LoadAsync(len as u32)?.join()?;
    if u64::from(actual) != len {
        return Ok(external(&super::worker::failed()));
    }
    let mut image = vec![0; actual as usize];
    reader.ReadBytes(&mut image)?;
    let mut result = json!({"kind":"pdf"});
    if local {
        // Report actual pixels separately from DIPs, without decoding the bitmap again.
        let mut decoder = png::Decoder::new(std::io::Cursor::new(image.as_slice()));
        let Ok(info) = decoder.read_header_info() else {
            return Ok(external(&super::worker::failed()));
        };
        result["width"] = info.width.into();
        result["height"] = info.height.into();
        result["pageWidth"] = size.Width.into();
        result["pageHeight"] = size.Height.into();
    }
    result["uri"] = data_uri("image/png", &image).into();
    Ok(result)
}

pub fn image(bytes: &[u8], edge: u32, page: u32) -> Result<Value, String> {
    let (pixels, width, height, source_width, source_height, page, pages) = decode_image(
        bytes, edge, page,
    )
    .map_err(|e| crate::i18n::fmt!("无法解码此图片：{e}", "Could not decode this image: {e}"; e))?;
    let (pixels, width, height) = super::picture::transform(pixels, width, height, bytes, 0, false);
    let (source_width, source_height) =
        super::picture::oriented_size(bytes, source_width, source_height);
    let png = super::picture::encode(&pixels, width, height)?;
    Ok(json!({
        "kind":"image","uri":data_uri("image/png",&png),
        "width":source_width,"height":source_height,"page":page,"pageCount":pages
    }))
}

type DecodedImage = (Vec<u8>, u32, u32, u32, u32, u32, u32);

pub(super) fn decode_image(bytes: &[u8], edge: u32, page: u32) -> Result<DecodedImage, String> {
    let _apartment = Apartment::open().map_err(|e| e.to_string())?;
    // WIC holds the borrowed byte buffer only while the decoder and its child interfaces live.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
        let stream = factory.CreateStream().map_err(|e| e.to_string())?;
        stream
            .InitializeFromMemory(bytes)
            .map_err(|e| e.to_string())?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| e.to_string())?;
        let pages = decoder.GetFrameCount().map_err(|e| e.to_string())?;
        if pages == 0 {
            return Err(t(
                "没有可显示的图像帧。",
                "This image has no frames to display.",
            )
            .into());
        }
        let page = page.min(pages - 1);
        let frame = decoder.GetFrame(page).map_err(|e| e.to_string())?;
        let (mut source_width, mut source_height) = (0, 0);
        frame
            .GetSize(&mut source_width, &mut source_height)
            .map_err(|e| e.to_string())?;
        if (edge == super::picture::MAX_SIDE
            && (source_width.max(source_height) > edge
                || source_width as u64 * source_height as u64 > super::picture::MAX_PIXELS))
            || source_width == 0
            || source_height == 0
            || source_width as u64 * source_height as u64 > 180_000_000
        {
            return Err(t(
                "图片分辨率超出预览范围。",
                "The image resolution exceeds the preview limit.",
            )
            .into());
        }
        let largest = source_width.max(source_height);
        let scale = (edge as f64 / largest as f64).min(1.0);
        let width = (source_width as f64 * scale).round().max(1.0) as u32;
        let height = (source_height as f64 * scale).round().max(1.0) as u32;
        let scaler = factory.CreateBitmapScaler().map_err(|e| e.to_string())?;
        scaler
            .Initialize(&frame, width, height, WICBitmapInterpolationModeFant)
            .map_err(|e| e.to_string())?;
        let converter = factory.CreateFormatConverter().map_err(|e| e.to_string())?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| e.to_string())?;
        let mut pixels = vec![0; (width * height * 4) as usize];
        converter
            .CopyPixels(std::ptr::null(), width * 4, &mut pixels)
            .map_err(|e| e.to_string())?;
        Ok((
            pixels,
            width,
            height,
            source_width,
            source_height,
            page,
            pages,
        ))
    }
}

pub fn shortcut(path: &Path) -> Result<Value, String> {
    read_shortcut(path).map_err(
        |e| crate::i18n::fmt!("无法读取快捷方式：{e}", "Could not read the shortcut: {e}"; e),
    )
}

fn read_shortcut(path: &Path) -> windows::core::Result<Value> {
    let _apartment = Apartment::open()?;
    // Load and read metadata without resolving, opening or running the target.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let persist: IPersistFile = link.cast()?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        persist.Load(PCWSTR(wide.as_ptr()), STGM_READ)?;
        let mut buffer = vec![0; 32768];
        let mut properties = Vec::new();
        if link
            .GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .is_ok()
        {
            add_property(&mut properties, "target", t("目标", "Target"), &buffer);
        }
        buffer.fill(0);
        if link.GetArguments(&mut buffer).is_ok() {
            add_property(
                &mut properties,
                "arguments",
                t("参数", "Arguments"),
                &buffer,
            );
        }
        buffer.fill(0);
        if link.GetWorkingDirectory(&mut buffer).is_ok() {
            add_property(
                &mut properties,
                "working",
                t("起始位置", "Start in"),
                &buffer,
            );
        }
        buffer.fill(0);
        if link.GetDescription(&mut buffer).is_ok() {
            add_property(
                &mut properties,
                "description",
                t("说明", "Description"),
                &buffer,
            );
        }
        Ok(json!({"kind":"shortcut","properties":properties}))
    }
}

fn add_property(fields: &mut Vec<Value>, kind: &str, key: &str, data: &[u16]) {
    let size = data.iter().position(|c| *c == 0).unwrap_or(data.len());
    if size > 0 {
        let text = String::from_utf16_lossy(&data[..size]);
        let can_locate = matches!(kind, "target" | "working") && target_path(&text).is_some();
        fields.push(json!({"kind":kind,"label":key,"text":text,"canLocate":can_locate}));
    }
}

// The Shell's raw path may use an environment variable for the drive.
// Don't expand percent signs in literal filenames or treat arguments as paths.
fn target_path(raw: &str) -> Option<String> {
    let path = if let Some(variable) = raw.strip_prefix('%') {
        let (key, tail) = variable.split_once('%')?;
        if key.is_empty() || !tail.is_empty() && !tail.starts_with(['\\', '/']) {
            return None;
        }
        format!("{}{tail}", std::env::var(key).ok()?)
    } else {
        raw.to_owned()
    };
    let path = crate::clean_path(Path::new(&path));
    (Path::new(&path).is_absolute() && !path.starts_with(r"\\.\") && !path.contains(['"', '\0']))
        .then_some(path)
}

// Performed only on click, in the bounded preview process. A link can change
// between drawing the preview and the user choosing to follow the displayed path.
pub(super) fn shortcut_location(
    link: &Path,
    expected: &str,
    working: bool,
) -> Result<Value, String> {
    let changed = || {
        t(
            "快捷方式的目标已变化，请刷新预览后重试。",
            "The shortcut target changed. Refresh the preview and try again.",
        )
        .to_owned()
    };
    if !link
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        return Err(changed());
    }
    let kind = if working { "working" } else { "target" };
    let info = shortcut(link)?;
    let target = info["properties"]
        .as_array()
        .and_then(|fields| {
            fields
                .iter()
                .find(|f| f["kind"] == kind && f["canLocate"] == true)
        })
        .and_then(|f| f["text"].as_str())
        .filter(|text| *text == expected)
        .and_then(target_path)
        .ok_or_else(changed)?;
    let mode = if working { "--open" } else { "--select" };
    let resolved = crate::launch::parse([mode.to_owned(), target]).map_err(|_| {
        t(
            "无法定位此路径，目标可能已移动、删除或暂时无法访问。",
            "The target may have moved, been deleted, or become inaccessible.",
        )
        .to_owned()
    })?;
    let location = resolved.tabs.first().ok_or_else(changed)?;
    if working && !location.selection.is_empty() {
        return Err(changed());
    }
    Ok(json!({"folder":location.folder,"target":location.selection.first()}))
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn only_filesystem_targets_and_start_folders_offer_navigation() {
        let mut fields = Vec::new();
        for kind in ["target", "arguments", "working", "description"] {
            add_property(
                &mut fields,
                kind,
                "localized",
                &r"D:\文件 100%\a.exe".encode_utf16().collect::<Vec<_>>(),
            );
        }
        assert_eq!(
            fields
                .iter()
                .filter(|f| f["canLocate"] == true)
                .map(|f| f["kind"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["target", "working"]
        );
        for value in [
            "",
            "relative.exe",
            "shell:AppsFolder",
            "https://example.org",
            r"\\.\pipe\demo",
        ] {
            assert!(target_path(value).is_none());
        }
        assert_eq!(
            target_path(r"C:\folder\%TEMP%\test.txt").as_deref(),
            Some(r"C:\folder\%TEMP%\test.txt")
        );
        assert!(target_path(r"%SystemRoot%\explorer.exe").is_some());
    }

    #[test]
    fn shortcut_does_not_follow_a_changed_target_or_its_arguments() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("目标 02.exe");
        let wd = tmp.path().join("工作目录");
        let link_path = tmp.path().join("入口.lnk");
        std::fs::write(&dest, b"not executable").unwrap();
        std::fs::create_dir(&wd).unwrap();
        {
            let _apt = Apartment::open().unwrap();
            unsafe {
                let shell: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                shell.SetPath(&HSTRING::from(dest.as_os_str())).unwrap();
                shell.SetArguments(&HSTRING::from("not-a-path")).unwrap();
                shell
                    .SetWorkingDirectory(&HSTRING::from(wd.as_os_str()))
                    .unwrap();
                shell
                    .cast::<IPersistFile>()
                    .unwrap()
                    .Save(&HSTRING::from(link_path.as_os_str()), true)
                    .unwrap();
            }
        }
        let path = dest.to_str().unwrap();
        let location = shortcut_location(&link_path, path, false).unwrap();
        assert_eq!(location["target"], path);
        assert_eq!(location["folder"], tmp.path().to_str().unwrap());
        let start = shortcut_location(&link_path, wd.to_str().unwrap(), true).unwrap();
        assert!(start["target"].is_null());
        assert_eq!(start["folder"], wd.to_str().unwrap());
        assert!(shortcut_location(&link_path, "not-a-path", false).is_err());
        assert!(shortcut_location(&link_path, wd.to_str().unwrap(), false).is_err());
        std::fs::remove_file(dest.clone()).unwrap();
        assert!(shortcut_location(&link_path, path, false).is_err());
    }
}
