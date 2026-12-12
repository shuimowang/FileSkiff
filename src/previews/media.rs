use crate::i18n::t;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::VecDeque,
    ffi::c_void,
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom},
    sync::{Arc, Mutex, OnceLock},
};
use wry::http::{Method, Request, Response, StatusCode, header};

const PREFIX: &str = "/preview-media/";
const MAX_RANGE: u64 = 12 * 1024 * 1024;
const MAX_FULL_FILE: u64 = 96 * 1024 * 1024;
const MAX_RETAINED_BYTES: u64 = 64 * 1024 * 1024;

struct Item {
    handle: Mutex<Data>,
    length: u64,
    mime: &'static str,
    memory: u64,
}

enum Data {
    File(File),
    Memory(Cursor<Vec<u8>>),
}

impl Data {
    fn read_at(&mut self, start: u64, bytes: &mut [u8]) -> std::io::Result<()> {
        match self {
            Self::File(file) => {
                file.seek(SeekFrom::Start(start))?;
                file.read_exact(bytes)
            }
            Self::Memory(data) => {
                data.set_position(start);
                data.read_exact(bytes)
            }
        }
    }
}

type Registry = Mutex<VecDeque<(String, Arc<Item>)>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub fn register_file(
    file: File,
    length: u64,
    mime: &'static str,
    video: bool,
) -> Result<Value, String> {
    register(Data::File(file), length, mime, video, 0)
}

pub fn register_bytes(bytes: Vec<u8>, mime: &'static str, video: bool) -> Result<Value, String> {
    let length = bytes.len() as u64;
    register(
        Data::Memory(Cursor::new(bytes)),
        length,
        mime,
        video,
        length,
    )
}

fn register(
    data: Data,
    length: u64,
    mime: &'static str,
    video: bool,
    memory: u64,
) -> Result<Value, String> {
    if length == 0 {
        return Err(t("媒体文件为空。", "This media file is empty.").into());
    }
    let key = token()?;
    let mut entries = registry()
        .lock()
        .map_err(|_| t("媒体预览正忙。", "Media preview is busy."))?;
    let mut used: u64 = entries.iter().map(|(_, media)| media.memory).sum();
    while entries.len() >= 8 || used + memory > MAX_RETAINED_BYTES {
        let Some((_, oldest)) = entries.pop_front() else {
            break;
        };
        used -= oldest.memory;
    }
    entries.push_back((
        key.clone(),
        Arc::new(Item {
            handle: Mutex::new(data),
            length,
            mime,
            memory,
        }),
    ));
    Ok(json!({"kind":if video {"video"} else {"audio"},"uri":format!("{PREFIX}{key}"),"mime":mime}))
}

pub fn release_media(uri: &str) {
    let Some(key) = valid_token(uri) else { return };
    if let Ok(mut entries) = registry().lock() {
        entries.retain(|(name, _)| name != key);
    }
}

fn valid_token(path: &str) -> Option<&str> {
    path.strip_prefix(PREFIX)
        .filter(|token| token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn serve_media(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri();
    if !matches!(
        (uri.scheme_str(), uri.host()),
        (Some("qingyu"), Some("app")) | (Some("http" | "https"), Some("qingyu.app"))
    ) || uri.query().is_some()
    {
        return empty(StatusCode::NOT_FOUND);
    }
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return empty(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Some(key) = valid_token(uri.path()) else {
        return empty(StatusCode::NOT_FOUND);
    };
    let Some(item) = registry().lock().ok().and_then(|mut entries| {
        let offset = entries.iter().position(|(name, _)| name == key)?;
        let found = entries.remove(offset)?;
        let item = Arc::clone(&found.1);
        entries.push_back(found);
        Some(item)
    }) else {
        return empty(StatusCode::NOT_FOUND);
    };

    let range = request.headers().get(header::RANGE);
    let (start, end) = if let Some(value) = range {
        let Some(valid) = value
            .to_str()
            .ok()
            .and_then(|s| parse_range(s, item.length))
        else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{}", item.length))
                .body(Cow::Borrowed(&[][..]))
                .expect("valid response");
        };
        valid
    } else {
        if item.length > MAX_FULL_FILE && request.method() == Method::GET {
            return empty(StatusCode::PAYLOAD_TOO_LARGE);
        }
        (0, item.length - 1)
    };
    let mut result = Response::builder()
        .status(if range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, item.mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_LENGTH, end - start + 1);
    if range.is_some() {
        result = result.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", item.length),
        );
    }
    if request.method() == Method::HEAD {
        return result
            .body(Cow::Borrowed(&[][..]))
            .expect("valid header response");
    }
    let mut buffer = vec![0; (end - start + 1) as usize];
    let Ok(mut handle) = item.handle.lock() else {
        return empty(StatusCode::INTERNAL_SERVER_ERROR);
    };
    if handle.read_at(start, &mut buffer).is_err() {
        return empty(StatusCode::GONE);
    }
    result
        .body(Cow::Owned(buffer))
        .expect("valid media response")
}

fn parse_range(value: &str, length: u64) -> Option<(u64, u64)> {
    let (left, right) = value.strip_prefix("bytes=")?.split_once('-')?;
    let (start, end): (u64, u64) = if left.is_empty() {
        let trailing = right.parse::<u64>().ok()?.min(MAX_RANGE);
        if trailing == 0 {
            return None;
        }
        (length.saturating_sub(trailing), length - 1)
    } else {
        let start = left.parse::<u64>().ok()?;
        let end = if right.is_empty() {
            length - 1
        } else {
            right.parse().ok()?
        };
        (
            start,
            end.min(length - 1).min(start.saturating_add(MAX_RANGE - 1)),
        )
    };
    (start <= end && start < length).then_some((start, end))
}

fn empty(status: StatusCode) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .body(Cow::Borrowed(&[][..]))
        .expect("valid status")
}

fn token() -> Result<String, String> {
    let mut random = [0_u8; 16];
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, buffer: *mut u8, len: u32, flags: u32) -> i32;
    }
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), random.as_mut_ptr(), 16, 2) };
    if status < 0 {
        return Err(t(
            "无法生成媒体预览会话。",
            "Could not start a media preview session.",
        )
        .into());
    }
    Ok(random.iter().map(|v| format!("{v:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_only_issued_tokens_and_correct_ranges() {
        let uri = register_bytes(b"prefix::data".to_vec(), "audio/wav", false).unwrap();
        let uri = uri["uri"].as_str().unwrap();
        let request = Request::builder()
            .uri(format!("qingyu://app{uri}"))
            .header(header::RANGE, "bytes=8-")
            .body(vec![])
            .unwrap();
        let response = serve_media(&request);
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 8-11/12");
        assert_eq!(response.body().as_ref(), b"data");
        release_media(uri);
        assert_eq!(serve_media(&request).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn bounded_single_byte_ranges() {
        assert_eq!(parse_range("bytes=-2", 5), Some((3, 4)));
        assert_eq!(parse_range("bytes=0-100", 5), Some((0, 4)));
        assert_eq!(parse_range("bytes=1-2,4-5", 8), None);
        assert_eq!(parse_range("bytes=5-", 5), None);
    }
}
