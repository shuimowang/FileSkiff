use crate::i18n::t;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::VecDeque,
    ffi::c_void,
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex, OnceLock, TryLockError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use wry::{
    RequestAsyncResponder,
    http::{Method, Request, Response, StatusCode, header},
};

const PREFIX: &str = "/preview-media/";
const MAX_RANGE: u64 = 2 * 1024 * 1024;
const MAX_FULL_FILE: u64 = 96 * 1024 * 1024;
const MAX_RETAINED_BYTES: u64 = 64 * 1024 * 1024;
const READERS: usize = 2;
const MAX_REQUESTS: usize = 12;
// Allow an existing non-range client and one range per reader. For range-only
// clients the request limit already caps queued response bodies at 24 MiB.
const MAX_BUFFERED: usize = (MAX_FULL_FILE + READERS as u64 * MAX_RANGE) as usize;

type MediaResponse = Response<Cow<'static, [u8]>>;
type Reply = Box<dyn FnOnce(MediaResponse) + Send>;

#[derive(Default)]
struct Budget {
    requests: AtomicUsize,
    bytes: AtomicUsize,
}

struct Permit {
    budget: Arc<Budget>,
    bytes: usize,
}

impl Budget {
    fn admit(self: &Arc<Self>) -> Option<Permit> {
        self.requests
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < MAX_REQUESTS).then_some(n + 1)
            })
            .ok()?;
        Some(Permit {
            budget: self.clone(),
            bytes: 0,
        })
    }
}

impl Permit {
    fn reserve(&mut self, bytes: usize) -> bool {
        if self
            .budget
            .bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|n| *n <= MAX_BUFFERED)
            })
            .is_err()
        {
            return false;
        }
        self.bytes += bytes;
        true
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.budget.bytes.fetch_sub(self.bytes, Ordering::Relaxed);
        self.budget.requests.fetch_sub(1, Ordering::Relaxed);
    }
}

// Keep only bounded metadata in the queue. A queued request must neither pin
// an open file nor keep its WebView request body alive.
struct MediaRequest {
    key: String,
    head: bool,
    range: Option<String>,
    wait_until: Instant,
}

impl MediaRequest {
    fn parse(request: &Request<Vec<u8>>) -> Result<Self, StatusCode> {
        let uri = request.uri();
        if !matches!(
            (uri.scheme_str(), uri.host()),
            (Some("qingyu"), Some("app")) | (Some("http" | "https"), Some("qingyu.app"))
        ) || uri.query().is_some()
        {
            return Err(StatusCode::NOT_FOUND);
        }
        if request.method() != Method::GET && request.method() != Method::HEAD {
            return Err(StatusCode::METHOD_NOT_ALLOWED);
        }
        if !request.body().is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let key = valid_token(uri.path()).ok_or(StatusCode::NOT_FOUND)?;
        let mut ranges = request.headers().get_all(header::RANGE).iter();
        let range = ranges.next().map(|value| {
            // A single byte range with two u64 offsets needs at most 47 bytes.
            // Preserve the normal 416 reply (including length) for bad ranges.
            if value.len() > 80 || ranges.next().is_some() {
                String::new()
            } else {
                value.to_str().unwrap_or_default().to_owned()
            }
        });
        Ok(Self {
            key: key.to_owned(),
            head: request.method() == Method::HEAD,
            range,
            // A blocked file must not make every queued seek wait another
            // eight seconds when it finally reaches the front of the queue.
            wait_until: Instant::now() + Duration::from_secs(8),
        })
    }
}

struct Job {
    request: MediaRequest,
    reply: Reply,
    permit: Permit,
}

pub struct MediaService {
    sender: SyncSender<Job>,
    budget: Arc<Budget>,
    closing: Arc<AtomicBool>,
}

impl MediaService {
    pub fn new(closing: Arc<AtomicBool>) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(MAX_REQUESTS);
        let receiver = Arc::new(Mutex::new(receiver));
        for id in 0..READERS {
            let receiver = receiver.clone();
            let closing = closing.clone();
            // If no reader can start the disconnected sender returns 503.
            let _ = thread::Builder::new()
                .name(format!("fileskiff-media-{id}"))
                .spawn(move || {
                    loop {
                        let pending = receiver.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok(Job {
                            request,
                            reply,
                            mut permit,
                        }) = pending
                        else {
                            break;
                        };
                        let mut result = serve_media(request, &mut permit, &closing);
                        // Wry posts the entire response back to the WebView thread.
                        // Count it until that thread consumes the response, not just
                        // until the background reader calls respond().
                        result.extensions_mut().insert(Arc::new(permit));
                        reply(result);
                    }
                });
        }
        Self {
            sender,
            budget: Arc::new(Budget::default()),
            closing,
        }
    }

    pub fn submit(&self, request: Request<Vec<u8>>, responder: RequestAsyncResponder) {
        self.enqueue(
            request,
            Box::new(move |response| responder.respond(response)),
        );
    }

    fn enqueue(&self, request: Request<Vec<u8>>, reply: Reply) {
        if self.closing.load(Ordering::Acquire) {
            return reply(empty(StatusCode::GONE));
        }
        let request = match MediaRequest::parse(&request) {
            Ok(value) => value,
            Err(status) => return reply(empty(status)),
        };
        let Some(permit) = self.budget.admit() else {
            return reply(empty(StatusCode::SERVICE_UNAVAILABLE));
        };
        if let Err(mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) =
            self.sender.try_send(Job {
                request,
                reply,
                permit,
            })
        {
            (job.reply)(empty(StatusCode::SERVICE_UNAVAILABLE));
        }
    }
}

struct Item {
    handle: Mutex<Data>,
    length: u64,
    mime: &'static str,
    memory: u64,
    cancelled: AtomicBool,
}

enum Data {
    File(File),
    Memory(Cursor<Vec<u8>>),
}

impl Item {
    fn read(
        &self,
        start: u64,
        size: usize,
        closing: &AtomicBool,
        wait_until: Instant,
    ) -> Result<Vec<u8>, StatusCode> {
        let cancelled =
            || self.cancelled.load(Ordering::Acquire) || closing.load(Ordering::Acquire);
        // A disconnected share may stall a read. Do not indefinitely strand the
        // second reader on the same file, or allocate its buffer while waiting.
        let mut handle = loop {
            if cancelled() {
                return Err(StatusCode::GONE);
            }
            if Instant::now() >= wait_until {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            match self.handle.try_lock() {
                Ok(handle) => break handle,
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(4)),
                Err(_) => return Err(StatusCode::SERVICE_UNAVAILABLE),
            }
        };
        let stream: &mut dyn Read = match &mut *handle {
            Data::File(file) => {
                file.seek(SeekFrom::Start(start))
                    .map_err(|_| StatusCode::GONE)?;
                file
            }
            Data::Memory(cursor) => {
                cursor.set_position(start);
                cursor
            }
        };
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        while bytes.len() < size {
            if cancelled() {
                return Err(StatusCode::GONE);
            }
            let offset = bytes.len();
            bytes.resize(size.min(offset + 128 * 1024), 0);
            stream
                .read_exact(&mut bytes[offset..])
                .map_err(|_| StatusCode::GONE)?;
        }
        if cancelled() {
            return Err(StatusCode::GONE);
        }
        Ok(bytes)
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
    if memory > MAX_RETAINED_BYTES {
        return Err(t("媒体预览正忙。", "Media preview is busy.").into());
    }
    let key = token()?;
    let mut retired = Vec::new();
    let mut entries = registry()
        .lock()
        .map_err(|_| t("媒体预览正忙。", "Media preview is busy."))?;
    let mut used: u64 = entries.iter().map(|(_, media)| media.memory).sum();
    while entries.len() >= 8 || used + memory > MAX_RETAINED_BYTES {
        let Some((_, oldest)) = entries.pop_front() else {
            break;
        };
        used -= oldest.memory;
        oldest.cancelled.store(true, Ordering::Release);
        retired.push(oldest);
    }
    entries.push_back((
        key.clone(),
        Arc::new(Item {
            handle: Mutex::new(data),
            cancelled: AtomicBool::new(false),
            length,
            mime,
            memory,
        }),
    ));
    drop(entries);
    drop(retired);
    Ok(json!({"kind":if video {"video"} else {"audio"},"uri":format!("{PREFIX}{key}"),"mime":mime}))
}

pub fn release_media(uri: &str) {
    let Some(key) = valid_token(uri) else { return };
    // Do not close a file or free a large archive member under the registry lock.
    let retired = registry().lock().ok().and_then(|mut entries| {
        let index = entries.iter().position(|(name, _)| name == key)?;
        let (_, item) = entries.remove(index)?;
        item.cancelled.store(true, Ordering::Release);
        Some(item)
    });
    drop(retired);
}

fn valid_token(path: &str) -> Option<&str> {
    path.strip_prefix(PREFIX)
        .filter(|token| token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn serve_media(request: MediaRequest, permit: &mut Permit, closing: &AtomicBool) -> MediaResponse {
    if closing.load(Ordering::Acquire) {
        return empty(StatusCode::GONE);
    }
    let Some(item) = registry().lock().ok().and_then(|mut entries| {
        let offset = entries.iter().position(|(name, _)| name == &request.key)?;
        let found = entries.remove(offset)?;
        let item = Arc::clone(&found.1);
        entries.push_back(found);
        Some(item)
    }) else {
        return empty(StatusCode::NOT_FOUND);
    };

    let range = request.range.as_deref();
    let (start, end) = if let Some(value) = range {
        let Some(valid) = parse_range(value, item.length) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{}", item.length))
                .body(Cow::Borrowed(&[][..]))
                .expect("valid response");
        };
        valid
    } else {
        if item.length > MAX_FULL_FILE && !request.head {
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
    if request.head {
        return result
            .body(Cow::Borrowed(&[][..]))
            .expect("valid header response");
    }
    let size = (end - start + 1) as usize;
    if !permit.reserve(size) {
        return empty(StatusCode::SERVICE_UNAVAILABLE);
    }
    match item.read(start, size, closing, request.wait_until) {
        Ok(bytes) => result
            .body(Cow::Owned(bytes))
            .expect("valid media response"),
        Err(status) => empty(status),
    }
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

    fn service() -> MediaService {
        MediaService::new(Arc::new(AtomicBool::new(false)))
    }

    fn get(uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .uri(format!("qingyu://app{uri}"))
            .body(vec![])
            .unwrap()
    }

    fn submit(service: &MediaService, request: Request<Vec<u8>>) -> mpsc::Receiver<MediaResponse> {
        let (tx, rx) = mpsc::channel();
        service.enqueue(
            request,
            Box::new(move |response| {
                let _ = tx.send(response);
            }),
        );
        rx
    }

    fn fetch(service: &MediaService, request: Request<Vec<u8>>) -> MediaResponse {
        submit(service, request)
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
    }

    #[test]
    fn serves_only_issued_tokens_and_correct_ranges() {
        let service = service();
        let uri = register_bytes(b"prefix::data".to_vec(), "audio/wav", false).unwrap();
        let uri = uri["uri"].as_str().unwrap();
        let mut request = get(uri);
        request
            .headers_mut()
            .insert(header::RANGE, "bytes=8-".parse().unwrap());
        let response = fetch(&service, request);
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 8-11/12");
        assert_eq!(response.body().as_ref(), b"data");
        let mut invalid = get(uri);
        invalid
            .headers_mut()
            .append(header::RANGE, "bytes=0-1".parse().unwrap());
        invalid
            .headers_mut()
            .append(header::RANGE, "bytes=3-4".parse().unwrap());
        let invalid = fetch(&service, invalid);
        assert_eq!(invalid.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(invalid.headers()[header::CONTENT_RANGE], "bytes */12");
        let mut unexpected = get(uri);
        unexpected.body_mut().push(1);
        assert_eq!(
            fetch(&service, unexpected).status(),
            StatusCode::BAD_REQUEST
        );
        release_media(uri);
        assert_eq!(fetch(&service, get(uri)).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn outstanding_responses_apply_backpressure_until_consumed() {
        let service = service();
        let uri = register_bytes(vec![7; 128], "audio/wav", false).unwrap();
        let uri = uri["uri"].as_str().unwrap();
        let mut replies = Vec::new();
        for _ in 0..MAX_REQUESTS {
            let reply = fetch(&service, get(uri));
            assert_eq!(reply.status(), StatusCode::OK);
            replies.push(reply);
        }
        assert_eq!(
            service.budget.bytes.load(Ordering::Relaxed),
            128 * MAX_REQUESTS
        );
        assert_eq!(
            fetch(&service, get(uri)).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        replies.pop();
        assert_eq!(fetch(&service, get(uri)).status(), StatusCode::OK);
        drop(replies);
        assert_eq!(service.budget.bytes.load(Ordering::Relaxed), 0);
        assert_eq!(service.budget.requests.load(Ordering::Relaxed), 0);
        release_media(uri);
        let mut first = service.budget.admit().unwrap();
        let mut another = service.budget.admit().unwrap();
        assert!(first.reserve(MAX_BUFFERED));
        assert!(!another.reserve(1));
        drop(first);
        assert!(another.reserve(1));
    }

    #[test]
    fn released_sessions_do_not_read_waiting_or_queued_ranges() {
        let service = service();
        let uri = register_bytes(vec![7; 128], "audio/wav", false).unwrap();
        let uri = uri["uri"].as_str().unwrap();
        let item = registry()
            .lock()
            .unwrap()
            .iter()
            .find(|(name, _)| name == valid_token(uri).unwrap())
            .unwrap()
            .1
            .clone();
        let handle = item.handle.lock().unwrap();
        assert_eq!(
            item.read(0, 128, &service.closing, Instant::now()),
            Err(StatusCode::SERVICE_UNAVAILABLE)
        );
        let jobs: Vec<_> = (0..MAX_REQUESTS)
            .map(|_| submit(&service, get(uri)))
            .collect();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&item) < READERS + 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(4));
        }
        // Only the registry, this test and the two readers own the file.
        assert_eq!(Arc::strong_count(&item), READERS + 2);
        release_media(uri);
        for job in jobs {
            let response = job.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(matches!(
                response.status(),
                StatusCode::GONE | StatusCode::NOT_FOUND
            ));
            assert!(response.body().is_empty());
        }
        assert_eq!(Arc::strong_count(&item), 1);
        drop(handle);
        service.closing.store(true, Ordering::Release);
        assert_eq!(fetch(&service, get(uri)).status(), StatusCode::GONE);
    }

    #[test]
    fn file_headers_large_ranges_and_short_reads() {
        use std::io::Write;
        let service = service();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"media").unwrap();
        let uri = register_file(file, MAX_FULL_FILE + 1, "video/mp4", true).unwrap();
        let uri = uri["uri"].as_str().unwrap();
        let mut head = get(uri);
        *head.method_mut() = Method::HEAD;
        let metadata = fetch(&service, head);
        assert_eq!(metadata.status(), StatusCode::OK);
        assert_eq!(
            metadata.headers()[header::CONTENT_LENGTH],
            (MAX_FULL_FILE + 1).to_string()
        );
        assert!(metadata.body().is_empty());
        assert_eq!(
            fetch(&service, get(uri)).status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let mut range = get(uri);
        range
            .headers_mut()
            .insert(header::RANGE, "bytes=1-4".parse().unwrap());
        assert_eq!(fetch(&service, range).body().as_ref(), b"edia");
        let mut truncated = get(uri);
        truncated
            .headers_mut()
            .insert(header::RANGE, "bytes=5-10".parse().unwrap());
        assert_eq!(fetch(&service, truncated).status(), StatusCode::GONE);
        release_media(uri);
    }

    #[test]
    fn bounded_single_byte_ranges() {
        assert_eq!(parse_range("bytes=-2", 5), Some((3, 4)));
        assert_eq!(parse_range("bytes=0-100", 5), Some((0, 4)));
        assert_eq!(parse_range("bytes=1-2,4-5", 8), None);
        assert_eq!(parse_range("bytes=5-", 5), None);
        assert_eq!(
            parse_range("bytes=0-", MAX_FULL_FILE),
            Some((0, MAX_RANGE - 1))
        );
        assert_eq!(
            parse_range("bytes=-99999999", MAX_FULL_FILE),
            Some((MAX_FULL_FILE - MAX_RANGE, MAX_FULL_FILE - 1))
        );
    }
}
