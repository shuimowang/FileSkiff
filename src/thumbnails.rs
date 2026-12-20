mod icon_bounds;
use crate::i18n::t;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value};
use std::{
    collections::VecDeque,
    fs,
    mem::size_of,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, Prefix},
    sync::mpsc::{self, SyncSender},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx},
        UI::Shell::{
            IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY,
            SIIGBF_THUMBNAILONLY,
        },
    },
    core::PCWSTR,
};

const MAX_BATCH: usize = 8;
const QUEUE_DEPTH: usize = 2;
const CACHE_ITEMS: usize = 256;
const CACHE_BYTES: usize = 24 * 1024 * 1024;
const MISS_TTL: Duration = Duration::from_secs(3);

type Reply = Box<dyn FnOnce(Result<Value, String>) + Send>;

struct Job {
    paths: Vec<String>,
    side: i32,
    reply: Reply,
}

pub struct ThumbnailService {
    sender: Option<SyncSender<Job>>,
}

impl ThumbnailService {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(QUEUE_DEPTH);
        let started = thread::Builder::new()
            .name("qingyu-shell-thumbnails".to_owned())
            .spawn(move || {
                let apartment = Apartment::new();
                let mut cache = Cache::default();
                for job in receiver {
                    let result = if apartment.is_ok() {
                        Ok(cache.batch(job.paths, job.side))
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

    pub fn submit(
        &self,
        args: Value,
        reply: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) -> Result<(), String> {
        let entries = args["entries"].as_array().ok_or(t(
            "缺少缩略图项目。",
            "No items were specified for thumbnails.",
        ))?;
        if entries.len() > MAX_BATCH {
            return Err(crate::i18n::fmt!(
                "每批最多请求 {MAX_BATCH} 个缩略图。",
                "Request up to {MAX_BATCH} thumbnails per batch."; MAX_BATCH
            ));
        }
        let side = match args["size"].as_u64() {
            Some(96) => 96,
            Some(192) => 192,
            _ => return Err(t("缩略图尺寸无效。", "Invalid thumbnail size.").to_owned()),
        };
        let paths = entries
            .iter()
            .filter_map(|entry| entry["path"].as_str())
            .filter(|path| {
                path.len() <= 32_768 && !path.contains('\0') && media_path(Path::new(path))
            })
            .map(str::to_owned)
            .collect();
        let sender = self.sender.as_ref().ok_or(t(
            "Windows 缩略图服务不可用。",
            "The Windows thumbnail service is unavailable.",
        ))?;
        sender
            .try_send(Job {
                paths,
                side,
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

fn media_path(path: &Path) -> bool {
    if !path.is_absolute()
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

#[derive(PartialEq, Eq)]
struct CacheKey {
    path: String,
    side: i32,
    updated: u64,
    size: u64,
}

struct CacheEntry {
    key: CacheKey,
    uri: Option<String>,
    expires: Option<Instant>,
}

impl CacheEntry {
    fn bytes(&self) -> usize {
        self.key.path.len() + self.uri.as_ref().map_or(0, String::len)
    }
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<CacheEntry>,
    bytes: usize,
}

impl Cache {
    fn batch(&mut self, paths: Vec<String>, side: i32) -> Value {
        let mut result = Map::new();
        for path in paths {
            let Some(metadata) = fs::metadata(&path).ok().filter(|data| data.is_file()) else {
                continue;
            };
            let key = CacheKey {
                path,
                side,
                updated: metadata.last_write_time(),
                size: metadata.len(),
            };
            if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
                let entry = self.entries.remove(index).expect("cache index exists");
                if entry.expires.is_none_or(|expires| expires > Instant::now()) {
                    if let Some(uri) = &entry.uri {
                        result.insert(key.path, Value::String(uri.clone()));
                    }
                    self.entries.push_back(entry);
                    continue;
                }
                self.bytes -= entry.bytes();
            }
            let uri = extract(Path::new(&key.path), side, SIIGBF_THUMBNAILONLY).ok();
            if let Some(uri) = &uri {
                result.insert(key.path.clone(), Value::String(uri.clone()));
            }
            let entry = CacheEntry {
                key,
                expires: uri.is_none().then(|| Instant::now() + MISS_TTL),
                uri,
            };
            self.bytes += entry.bytes();
            self.entries.push_back(entry);
            while self.bytes > CACHE_BYTES || self.entries.len() > CACHE_ITEMS {
                let Some(oldest) = self.entries.pop_front() else {
                    break;
                };
                self.bytes -= oldest.bytes();
            }
        }
        Value::Object(result)
    }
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
        extract(path, 128, SIIGBF_ICONONLY).ok()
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

fn extract(path: &Path, side: i32, flags: SIIGBF) -> Result<String, String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let item: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }
            .map_err(|error| format!("Shell item: {error}"))?;
    let bounds = SIZE { cx: side, cy: side };
    let bitmap = Bitmap(
        unsafe { item.GetImage(bounds, flags) }
            .map_err(|error| format!("Shell thumbnail: {error}"))?,
    );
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
    let alpha = info.bmBitsPixel == 32 && pixels.chunks_exact(4).any(|pixel| pixel[3] != 0);
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        if !alpha {
            pixel[3] = 255;
        } else if pixel[3] > 0 && pixel[3] < 255 {
            let opacity = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u16::from(*channel) * 255 / opacity).min(255) as u8;
            }
        }
    }
    // Do this once, on the Shell worker, before both desktop renderers
    // cache the result. User images and video frames retain their framing.
    let (width, height) = if alpha && flags == SIIGBF_ICONONLY {
        icon_bounds::fit(&mut pixels, width, height)
    } else {
        (width, height)
    };
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
        writer
            .write_image_data(&pixels)
            .map_err(|error| error.to_string())?;
    }
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}
