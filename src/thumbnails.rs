mod icon_bounds;
use crate::i18n::t;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    mem::size_of,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, Prefix},
    sync::mpsc::{self, SyncSender},
    thread,
};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IBindCtx,
        },
        UI::Shell::{
            IShellItem, IShellItemImageFactory, IThumbnailCache, LocalThumbnailCache,
            SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
            WTS_FORCEEXTRACTION, WTS_SCALETOREQUESTEDSIZE,
        },
    },
    core::PCWSTR,
};

const MAX_BATCH: usize = 8;
const QUEUE_DEPTH: usize = 2;
// The Windows worker and GPUI agree on BGRA. Keep pixels in that layout
// until upload. A single, bounded decoded cache lives in native_picker::tiles.
pub(crate) struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

type Reply = Box<dyn FnOnce(Result<Vec<Option<Thumbnail>>, String>) + Send>;

struct Job {
    paths: Vec<(String, bool)>,
    side: i32,
    reply: Reply,
}

pub(crate) struct ThumbnailService {
    sender: Option<SyncSender<Job>>,
}

impl ThumbnailService {
    pub(crate) fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(QUEUE_DEPTH);
        let started = thread::Builder::new()
            .name("fileskiff-shell-thumbnails".into())
            .spawn(move || {
                let apartment = Apartment::new();
                let mut shell_cache = None;
                for job in receiver {
                    let result = if apartment.is_ok() {
                        Ok(job
                            .paths
                            .into_iter()
                            .map(|(path, refresh)| {
                                let source = Path::new(&path);
                                if !media_path(source) {
                                    return None;
                                }
                                let info = std::fs::metadata(source).ok()?;
                                if !info.is_file() || !resident(info.file_attributes()) {
                                    return None;
                                }
                                if refresh
                                    && let Some(image) =
                                        refresh_thumbnail(&mut shell_cache, source, job.side)
                                {
                                    return Some(image);
                                }
                                extract(source, job.side, SIIGBF_THUMBNAILONLY).ok()
                            })
                            .collect())
                    } else {
                        Err(t(
                            "Windows 缩略图服务无法初始化。",
                            "Could not start the Windows thumbnail service.",
                        )
                        .to_owned())
                    };
                    (job.reply)(result);
                }
            })
            .is_ok();
        Self {
            sender: started.then_some(sender),
        }
    }

    pub(crate) fn submit(
        &self,
        paths: Vec<(String, bool)>,
        side: u16,
        reply: impl FnOnce(Result<Vec<Option<Thumbnail>>, String>) + Send + 'static,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Err(t(
                "缺少缩略图项目。",
                "No items were specified for thumbnails.",
            )
            .into());
        }
        if paths.len() > MAX_BATCH {
            return Err(
                crate::i18n::fmt!("每批最多请求 {MAX_BATCH} 个缩略图。","Request up to {MAX_BATCH} thumbnails per batch."; MAX_BATCH),
            );
        }
        if !matches!(side, 96 | 192) {
            return Err(t("缩略图尺寸无效。", "Invalid thumbnail size.").into());
        }
        self.sender
            .as_ref()
            .ok_or(t(
                "Windows 缩略图服务不可用。",
                "The Windows thumbnail service is unavailable.",
            ))?
            .try_send(Job {
                paths,
                side: i32::from(side),
                reply: Box::new(reply),
            })
            .map_err(|_| {
                t(
                    "缩略图请求繁忙，请稍后重试。",
                    "The thumbnail service is busy. Try again in a moment.",
                )
                .to_owned()
            })
    }
}

pub(crate) fn resident(attributes: u32) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    };
    attributes
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        == 0
}

// The shell can reuse an old thumbnail for a replacement that preserves the
// size and time. Force a single source read only after an invalidation, never
// for a routine render or scroll. The shell retains its normal isolation.
fn refresh_thumbnail(
    cache: &mut Option<IThumbnailCache>,
    path: &Path,
    side: i32,
) -> Option<Thumbnail> {
    if cache.is_none() {
        *cache = unsafe { CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER) }.ok();
    }
    let cache = cache.as_ref()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>).ok()?;
        let mut shared = None;
        cache
            .GetThumbnail(
                &item,
                side as u32,
                WTS_FORCEEXTRACTION | WTS_SCALETOREQUESTEDSIZE,
                Some(&mut shared),
                None,
                None,
            )
            .ok()?;
        let owned = Bitmap(shared?.Detach().ok()?);
        read_pixels(owned, side, SIIGBF_THUMBNAILONLY).ok()
    }
}
fn media_path(path: &Path) -> bool {
    if path.as_os_str().len() > 32768
        || path.as_os_str().as_encoded_bytes().contains(&0)
        || !path.is_absolute()
        || !matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(
                    prefix.kind(),
                    Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)
                )
        )
    {
        return false;
    }
    supports_name(path)
}
pub(crate) fn supports_name(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "jpg"
            | "jpeg"
            | "jfif"
            | "png"
            | "gif"
            | "bmp"
            | "dib"
            | "webp"
            | "avif"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "jxr"
            | "wdp"
            | "svg"
            | "ico"
            | "dng"
            | "arw"
            | "cr2"
            | "cr3"
            | "nef"
            | "orf"
            | "raf"
            | "rw2"
            | "mp4"
            | "m4v"
            | "mov"
            | "webm"
            | "mkv"
            | "avi"
            | "wmv"
            | "asf"
            | "mpg"
            | "mpeg"
            | "mpe"
            | "3gp"
            | "3g2"
            | "mts"
            | "m2ts"
            | "ts"
            | "vob"
            | "flv"
            | "ogv"
    )
}

pub(crate) struct Apartment;
impl Apartment {
    pub(crate) fn new() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }

    // This runs on the calling icon worker, not on the media thumbnail queue.
    pub(crate) fn tile_icon(&self, path: &Path) -> Option<String> {
        if !path.is_absolute() {
            return None;
        }
        let Thumbnail {
            width,
            height,
            mut bgra,
        } = extract(path, 128, SIIGBF_ICONONLY).ok()?;
        for p in bgra.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        let png = crate::previews::encode_rgba_png(&bgra, width, height).ok()?;
        Some(format!("data:image/png;base64,{}", STANDARD.encode(png)))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

struct Dc(HDC);
impl Drop for Dc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

fn extract(path: &Path, side: i32, flags: SIIGBF) -> Result<Thumbnail, String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let item: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }
            .map_err(|error| format!("Shell item: {error}"))?;
    let bounds = SIZE { cx: side, cy: side };
    let bitmap = Bitmap(
        unsafe { item.GetImage(bounds, flags) }
            .map_err(|error| format!("Shell thumbnail: {error}"))?,
    );
    read_pixels(bitmap, side, flags)
}
fn read_pixels(bitmap: Bitmap, side: i32, flags: SIIGBF) -> Result<Thumbnail, String> {
    let mut info = BITMAP::default();
    let object_size = size_of::<BITMAP>() as i32;
    let got = unsafe {
        GetObjectW(
            bitmap.0.into(),
            object_size,
            Some((&mut info as *mut BITMAP).cast()),
        )
    };
    let (width, height) = (info.bmWidth, info.bmHeight);
    if got != object_size || !(1..=side).contains(&width) || !(1..=side).contains(&height) {
        return Err(t(
            "Windows 返回的缩略图尺寸无效。",
            "Windows returned invalid thumbnail dimensions.",
        )
        .into());
    }
    let dc = Dc(unsafe { CreateCompatibleDC(None) });
    if dc.0.is_invalid() {
        return Err(t(
            "无法创建缩略图读取上下文。",
            "Could not initialize the thumbnail reader.",
        )
        .into());
    }
    let mut dib = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let rows = unsafe {
        GetDIBits(
            dc.0,
            bitmap.0,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut dib,
            DIB_RGB_COLORS,
        )
    };
    if rows != height {
        return Err(t(
            "无法读取 Windows 缩略图。",
            "Could not read the Windows thumbnail.",
        )
        .into());
    }
    // 24-bit providers and opaque DDBs may leave the alpha channel unused.
    let alpha = normalize_bgra(&mut pixels, info.bmBitsPixel == 32);
    let (width, height) = if alpha && flags == SIIGBF_ICONONLY {
        icon_bounds::fit(&mut pixels, width, height)
    } else {
        (width, height)
    };
    Ok(Thumbnail {
        width: width as u32,
        height: height as u32,
        bgra: pixels,
    })
}
fn normalize_bgra(pixels: &mut [u8], has_alpha: bool) -> bool {
    let alpha = has_alpha && pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if !alpha {
            pixel[3] = 255;
        } else if pixel[3] > 0 && pixel[3] < 255 {
            let opacity = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u16::from(*channel) * 255 / opacity).min(255) as u8;
            }
        }
    }
    alpha
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_forced_download_of_online_only_files() {
        assert!(resident(0x20));
        assert!(!resident(0x1000));
        assert!(!resident(0x40000));
        assert!(!resident(0x400000));
    }
    #[test]
    fn raw_bgra_matches_the_previous_png_round_trip() {
        let mut surface = [0, 0, 255, 255, 255, 0, 0, 255, 32, 0, 64, 128, 0, 0, 0, 0];
        assert!(normalize_bgra(&mut surface, true));
        assert_eq!(
            surface,
            [0, 0, 255, 255, 255, 0, 0, 255, 63, 0, 127, 128, 0, 0, 0, 0]
        );
        let mut opaque = [12, 34, 56, 0];
        assert!(!normalize_bgra(&mut opaque, true));
        assert_eq!(opaque, [12, 34, 56, 255]);
    }
    #[test]
    fn worker_rejects_non_media_and_relative_paths() {
        assert!(media_path(Path::new(r"D:\images\Photo.PNG")));
        assert!(!media_path(Path::new("a.png")));
        assert!(!media_path(Path::new(r"D:\image.png.exe")));
        assert!(!media_path(Path::new("D:\\a\0.png")));
    }
}
