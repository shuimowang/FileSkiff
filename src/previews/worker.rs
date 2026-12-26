//! One short-lived, read-only decoder per request. Slow filesystem calls,
//! shell extensions and codecs can outlive a cancelled Future. The host owns
//! a Windows job and closes it on cancellation, deadline, crash or shutdown.
use super::{compatibility, extension, media_mime};
use crate::i18n::{self, t};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    ptr::null,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

const REQUEST_LIMIT: usize = 1024 * 1024;
const RESPONSE_LIMIT: usize = 36 * 1024 * 1024;
const PICTURE_LIMIT: usize = 64 * 1024 * 1024;
const BINARY_LIMIT: usize = 24 * 1024 * 1024;
const MAX_DECODE: Duration = Duration::from_millis(7500);
const MAX_TRANSCODE: Duration = Duration::from_secs(25);

#[derive(Serialize, Deserialize)]
enum Work {
    ShortcutLocation {
        path: String,
        expected: String,
        working: bool,
    },
    Sheet {
        // Archive members travel in the bounded payload, never in a temporary file.
        path: Option<String>,
        request: super::office::SheetRequest,
    },
    PdfPage {
        path: String,
        stamp: String,
        page: u32,
        edge: u32,
    },
    PdfFind {
        path: String,
        stamp: String,
        query: String,
    },
    PdfText {
        path: String,
        stamp: String,
        page: u32,
    },
    Picture {
        path: String,
        stamp: String,
        page: u32,
        turns: u8,
        flip: bool,
        #[serde(default)]
        edit: super::picture::Edit,
        #[serde(default)]
        raw_pixels: bool,
        // The decoder never receives the destination or writes any files.
        #[serde(skip)]
        destination: Option<String>,
    },
    Stream {
        path: String,
    },
    File {
        path: String,
        folder: bool,
        page: u32,
        expanded: bool,
        hidden: bool,
        protected: bool,
    },
    Assets {
        path: String,
        refs: Vec<String>,
    },
    Member {
        name: String,
        page: u32,
    },
    Transcode {
        path: String,
        start: u64,
    },
    Player {
        path: String,
        owner: isize,
    },
}

pub(super) fn failed() -> String {
    t(
        "预览未能完成，请重试或用默认程序打开。",
        "Preview failed. Retry or open the file in its default app.",
    )
    .into()
}
pub(crate) fn timed_out() -> String {
    t(
        "预览超时，可重试或用默认程序打开。",
        "Preview timed out. Retry or open the file in its default app.",
    )
    .into()
}
fn cancelled() -> String {
    t("请求已更新。", "The request was superseded.").into()
}

pub(crate) fn read_block(input: &mut impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let len = u32::from_le_bytes(size) as usize;
    if len > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut block = vec![0; len];
    input.read_exact(&mut block)?;
    Ok(block)
}

pub(crate) fn write_block(out: &mut impl Write, block: &[u8], limit: usize) -> io::Result<()> {
    if block.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    out.write_all(&(block.len() as u32).to_le_bytes())?;
    out.write_all(block)
}

// There is deliberately no generic dispatch here. This entry point handles
// one typed read request from a pipe; it cannot perform file operations.
pub(crate) fn serve() -> io::Result<()> {
    require_pipes()?;
    serve_request()
}

pub(crate) fn require_pipes() -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    unsafe {
        if GetFileType(GetStdHandle(STD_INPUT_HANDLE)) != FILE_TYPE_PIPE
            || GetFileType(GetStdHandle(STD_OUTPUT_HANDLE)) != FILE_TYPE_PIPE
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    Ok(())
}

fn serve_request() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let (locale, work): (String, Work) =
        serde_json::from_slice(&read_block(&mut input, REQUEST_LIMIT)?)?;
    i18n::select(&locale);
    let member = read_block(&mut input, BINARY_LIMIT)?;
    let mut player = None;
    let mut stream = None;
    let mut bytes = Vec::new();
    let picture = matches!(work, Work::Picture { .. });
    let result = match work {
        Work::ShortcutLocation {
            path,
            expected,
            working,
        } => super::native::shortcut_location(Path::new(&path), &expected, working),
        Work::Sheet { path, request } => match path {
            Some(path) => super::office::local(Path::new(&path), Some(&request)),
            None => super::office::read("xlsx", &member, Some(&request)),
        },
        Work::PdfPage {
            path,
            stamp,
            page,
            edge,
        } => super::local_pdf_page(
            Path::new(&path),
            page,
            super::native::PdfView::Page { edge },
            Some(&stamp),
        ),
        Work::PdfFind { path, stamp, query } => super::search_pdf(Path::new(&path), &stamp, &query),
        Work::PdfText { path, stamp, page } => super::pdf_page_text(Path::new(&path), &stamp, page),
        Work::Picture {
            path,
            stamp,
            page,
            turns,
            flip,
            raw_pixels: true,
            ..
        } => super::picture::oriented_pixels(&path, &stamp, page, turns, flip).map(
            |(pixels, width, height)| {
                bytes = pixels;
                json!({"width":width,"height":height})
            },
        ),
        Work::Picture {
            path,
            stamp,
            page,
            turns,
            flip,
            edit,
            ..
        } => super::picture::render(&path, &stamp, page, turns, flip, edit).map(|png| {
            bytes = png;
            Value::Null
        }),
        Work::Stream { path } => {
            // Keep the read-only file alive until the host has acquired its
            // own reference. The potentially slow open happens only here.
            std::fs::File::open(&path)
                .and_then(|file| {
                    let meta = file.metadata()?;
                    if !meta.is_file() {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                    let result = json!({"file": file.as_raw_handle() as usize, "size": meta.len()});
                    stream = Some(file);
                    Ok(result)
                })
                .map_err(|e| e.to_string())
        }
        Work::File {
            path,
            folder,
            page,
            expanded,
            hidden,
            protected,
        } => super::read(&path, folder, page, expanded, hidden, protected),
        Work::Assets { path, refs } => super::web_assets(&path, &refs),
        Work::Member { name, page } => super::read_member(&name, member, page),
        Work::Player { path, owner } => compatibility::CompatPlayer::open(owner, &path).map(|p| {
            player = Some(p);
            Value::Null
        }),
        Work::Transcode { path, start } => {
            super::decode_clip(&path, start).map(|(video, clip, duration)| {
                bytes = clip;
                json!({"video":video,"duration":duration})
            })
        }
    };
    let mut out = io::stdout().lock();
    write_block(&mut out, &serde_json::to_vec(&result)?, RESPONSE_LIMIT)?;
    write_block(
        &mut out,
        &bytes,
        if picture { PICTURE_LIMIT } else { BINARY_LIMIT },
    )?;
    out.flush()?;
    if stream.is_some() {
        let _ = input.read(&mut [0u8; 1]);
        drop(stream);
    }
    if let Some(player) = player {
        player.run();
    }
    Ok(())
}

pub(crate) struct Process {
    // Drop the job first so that even a blocked decoder cannot be orphaned.
    _job: OwnedHandle,
    pub(crate) child: Child,
}

impl Process {
    fn take_stream(&self, value: &Value, path: &str) -> Result<Value, String> {
        use windows_sys::Win32::{
            Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle},
            Storage::FileSystem::{FILE_TYPE_DISK, GetFileType},
            System::Threading::GetCurrentProcess,
        };
        let raw = value["file"].as_u64().ok_or_else(failed)? as usize;
        let size = value["size"].as_u64().ok_or_else(failed)?;
        let mut output = std::ptr::null_mut();
        // Always use the Child we started, never a process ID or handle
        // supplied by the UI. Only the stream worker can send a file handle.
        let file = unsafe {
            if DuplicateHandle(
                self.child.as_raw_handle(),
                raw as _,
                GetCurrentProcess(),
                &mut output,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            ) == 0
            {
                return Err(failed());
            }
            let owned = OwnedHandle::from_raw_handle(output);
            if GetFileType(output) != FILE_TYPE_DISK {
                return Err(failed());
            }
            std::fs::File::from(owned)
        };
        super::register_stream(file, size, &extension(Path::new(path)))
    }

    fn start(exe: &Path) -> io::Result<Self> {
        Self::isolated(exe, "--preview-worker")
    }
    pub(crate) fn player() -> io::Result<Self> {
        Self::isolated(&std::env::current_exe()?, "--native-media-worker")
    }
    fn isolated(exe: &Path, task: &'static str) -> io::Result<Self> {
        let job = unsafe {
            let job = CreateJobObjectW(null(), null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(job)
        };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        info.ProcessMemoryLimit = 512 * 1024 * 1024;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut child = Command::new(exe)
            .arg(task)
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        // The child cannot begin decoding before we send the first block.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let err = io::Error::last_os_error();
            let _ = child.kill();
            return Err(err);
        }
        Ok(Self { _job: job, child })
    }
}

static PLAYER: Mutex<Option<Process>> = Mutex::new(None);

pub(crate) fn stop_player() {
    let previous = PLAYER.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(previous);
}

fn execute(work: Work, payload: Vec<u8>, stop: &dyn Fn() -> bool) -> Result<Value, String> {
    execute_with_picture_sink(work, payload, stop, crate::files::copy_picture)
}

// Decoding and packaging belong to the worker boundary. Only the last step
// publishes formats to the Windows clipboard; tests can verify every byte in
// memory without taking ownership of the user's clipboard.
fn execute_with_picture_sink(
    work: Work,
    payload: Vec<u8>,
    stop: &dyn Fn() -> bool,
    publish: impl FnOnce(Vec<u8>, Vec<u8>, u32, &dyn Fn() -> bool) -> Result<(), String>,
) -> Result<Value, String> {
    let player = matches!(work, Work::Player { .. });
    let copy_sequence = matches!(
        work,
        Work::Picture {
            raw_pixels: true,
            ..
        }
    )
    .then(crate::files::clipboard_sequence);
    let transcode = matches!(work, Work::Transcode { .. });
    let picture = matches!(work, Work::Picture { .. });
    let timeout = if transcode { MAX_TRANSCODE } else { MAX_DECODE };
    let deadline = Instant::now() + timeout;
    if stop() {
        return Err(cancelled());
    }
    let request = serde_json::to_vec(&(i18n::tag(), &work)).map_err(|_| failed())?;
    let exe = std::env::current_exe().map_err(|_| failed())?;
    #[cfg(test)]
    let exe = std::env::var_os("FILESKIFF_COMMAND_TEST_EXE")
        .map(std::path::PathBuf::from)
        .unwrap_or(exe);
    let mut process = Process::start(&exe).map_err(|_| failed())?;
    let mut input = process.child.stdin.take().ok_or_else(failed)?;
    let mut output = process.child.stdout.take().ok_or_else(failed)?;
    let (tx, rx) = mpsc::sync_channel(1);
    // Pipe reads and writes can both block. Only preview workers enter this
    // path; the message loop and ordinary RPC pool never wait for the child.
    std::thread::Builder::new()
        .name("fileskiff-decoder-pipe".into())
        .spawn(move || {
            let exchange =
                || -> io::Result<(Result<Value, String>, Vec<u8>, std::process::ChildStdin)> {
                    write_block(&mut input, &request, REQUEST_LIMIT)?;
                    write_block(&mut input, &payload, BINARY_LIMIT)?;
                    let result = serde_json::from_slice(&read_block(&mut output, RESPONSE_LIMIT)?)?;
                    let bytes = read_block(
                        &mut output,
                        if picture {
                            PICTURE_LIMIT
                        } else if transcode {
                            BINARY_LIMIT
                        } else {
                            0
                        },
                    )?;
                    Ok((result, bytes, input))
                };
            let _ = tx.send(exchange());
        })
        .map_err(|_| failed())?;
    loop {
        if stop() {
            return Err(cancelled());
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(timed_out)?;
        match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(Ok((result, bytes, _keep_input))) => {
                let value = result?;
                if stop() {
                    return Err(cancelled());
                }
                if let Work::Picture {
                    path,
                    destination,
                    edit,
                    ..
                } = &work
                {
                    if let Some(sequence) = copy_sequence {
                        // The image decoder produced bounded pixels. Only this
                        // host may package and publish a clipboard result.
                        let dimension = |key: &str| {
                            value[key]
                                .as_u64()
                                .and_then(|n| u32::try_from(n).ok())
                                .ok_or_else(failed)
                        };
                        let (png, dib) = super::picture::clipboard_formats(
                            bytes,
                            dimension("width")?,
                            dimension("height")?,
                        )?;
                        if stop() {
                            return Err(cancelled());
                        }
                        publish(png, dib, sequence, stop)?;
                        return Ok(Value::Null);
                    }
                    edit.verify_output(&bytes)?;
                    return if let Some(folder) = destination {
                        super::picture::publish(path, folder, &bytes)
                    } else {
                        super::media::register_bytes(bytes, "image/png", false)
                    };
                }
                if let Work::Stream { path } = &work {
                    return process.take_stream(&value, path);
                }
                if player {
                    let mut handle = PLAYER.lock().unwrap_or_else(|e| e.into_inner());
                    if stop() {
                        return Err(cancelled());
                    }
                    *handle = Some(process);
                }
                if let Work::Transcode { start, .. } = work {
                    let video = value["video"].as_bool().ok_or_else(failed)?;
                    let duration = value["duration"].as_u64().ok_or_else(failed)?;
                    return super::register_clip(video, bytes, start, duration);
                }
                return Ok(value);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err(failed()),
        }
    }
}

// Do not accept a missing, negative or fractional page as a request for
// page zero. The host owns cancellation slots; they do not enter the worker.
fn pdf_work(cmd: &str, args: &Value) -> Result<Work, String> {
    let path = crate::text(args, "path")?;
    let stamp = crate::text(args, "stamp")?;
    super::check_pdf_request(Path::new(path), stamp)?;
    let number = |field: &str| {
        args[field]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(failed)
    };
    match cmd {
        "pdf_page" => {
            let edge = number("edge")?;
            if !super::native::pdf_edge(edge) {
                return Err(failed());
            }
            Ok(Work::PdfPage {
                path: path.into(),
                stamp: stamp.into(),
                page: number("page")?,
                edge,
            })
        }
        "pdf_text" => Ok(Work::PdfText {
            path: path.into(),
            stamp: stamp.into(),
            page: number("page")?,
        }),
        "pdf_find" => {
            let query = crate::text(args, "query")?.trim();
            super::pdf_find::validate_query(query)?;
            Ok(Work::PdfFind {
                path: path.into(),
                stamp: stamp.into(),
                query: query.into(),
            })
        }
        _ => Err(failed()),
    }
}

pub(crate) fn request(
    cmd: &str,
    args: &Value,
    owner: isize,
    stop: &dyn Fn() -> bool,
) -> Result<Value, String> {
    use crate::{flag, number, strings, text};
    let path = text(args, "path")?;
    let page = number(args, "page", 0).min(u32::MAX as u64) as u32;
    let work = match cmd {
        "shortcut_location" => Work::ShortcutLocation {
            path: path.into(),
            expected: text(args, "expected")?.into(),
            working: flag(args, "working"),
        },
        "pdf_page" | "pdf_find" | "pdf_text" => pdf_work(cmd, args)?,
        "sheet_page" | "sheet_find" => Work::Sheet {
            path: Some(path.into()),
            request: super::office::SheetRequest::parse(args, cmd == "sheet_find")?,
        },
        "picture_detail" | "picture_export" | "picture_copy" => {
            let export = cmd == "picture_export";
            let copy = cmd == "picture_copy";
            Work::Picture {
                path: path.into(),
                stamp: text(args, "stamp")?.into(),
                page,
                raw_pixels: copy,
                turns: if export || copy {
                    u8::try_from(number(args, "turns", 0)).map_err(|_| failed())?
                } else {
                    0
                },
                flip: (export || copy) && flag(args, "flip"),
                edit: if export {
                    super::picture::Edit::parse(args)?
                } else {
                    Default::default()
                },
                destination: if export {
                    Some(text(args, "destination")?.into())
                } else {
                    None
                },
            }
        }
        "preview" => {
            let folder = flag(args, "isDir");
            let expanded = flag(args, "expanded");
            let hidden = flag(args, "showHidden");
            let protected = flag(args, "showProtected");
            if !folder && media_mime(&extension(Path::new(path))).is_some() {
                return execute(Work::Stream { path: path.into() }, Vec::new(), stop);
            }
            Work::File {
                path: path.into(),
                folder,
                page,
                expanded,
                hidden,
                protected,
            }
        }
        "preview_assets" => Work::Assets {
            path: path.into(),
            refs: strings(args, "refs")?,
        },
        "preview_transcode" => Work::Transcode {
            path: path.into(),
            start: number(args, "start", 0),
        },
        "preview_compat" => Work::Player {
            path: path.into(),
            owner,
        },
        _ => return Err(failed()),
    };
    execute(work, Vec::new(), stop)
}

pub(crate) fn member(
    name: &str,
    bytes: Vec<u8>,
    page: u32,
    office: Option<&Value>,
    stop: &dyn Fn() -> bool,
) -> Result<Value, String> {
    if let Some(args) = office {
        if !matches!(extension(Path::new(name)).as_str(), "xlsx" | "xlsm") || stop() {
            return Err(failed());
        }
        let request = super::office::SheetRequest::parse(args, args.get("query").is_some())?;
        return execute(
            Work::Sheet {
                path: None,
                request,
            },
            bytes,
            stop,
        );
    }
    // Only the host owns streaming tokens. Native image/PDF decoders for
    // archived files are subject to the same isolation as ordinary files.
    if stop() {
        return Err(cancelled());
    }
    // A standalone unit test harness has no production command-line entry.
    #[cfg(test)]
    if std::env::var_os("FILESKIFF_COMMAND_TEST_EXE").is_none() {
        return super::read_member(name, bytes, page);
    }
    if media_mime(&extension(Path::new(name))).is_some() {
        return super::read_member(name, bytes, page);
    }
    execute(
        Work::Member {
            name: name.into(),
            page,
        },
        bytes,
        stop,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pdf_requests_validate_the_transport_without_touching_the_file() {
        let args = json!({"path":r"C:\QA\夏日.pdf", "page":0, "edge":760,
            "query":"  准备  ", "stamp":"ab".repeat(32), "slot":"may-cancel"});
        for cmd in ["pdf_page", "pdf_find", "pdf_text"] {
            let work = pdf_work(cmd, &args).unwrap();
            let encoded = serde_json::to_string(&work).unwrap();
            assert!(!encoded.contains("may-cancel"));
            let decoded = serde_json::from_str::<Work>(&encoded).unwrap();
            match decoded {
                Work::PdfPage { page, edge, .. } => assert_eq!((page, edge), (0, 760)),
                Work::PdfFind { query, .. } => assert_eq!(query, "准备"),
                Work::PdfText { page, .. } => assert_eq!(page, 0),
                _ => panic!("unexpected PDF operation"),
            }
            assert_eq!(request(cmd, &args, 0, &|| true).unwrap_err(), cancelled());
            for (key, rejected) in [
                ("path", json!("relative.pdf")),
                ("path", json!(r"C:\QA\other.txt")),
                ("stamp", json!("abcd")),
                ("stamp", json!("x".repeat(64))),
            ] {
                let mut invalid = args.clone();
                invalid[key] = rejected;
                assert!(pdf_work(cmd, &invalid).is_err());
            }
        }
        for edge in [760, 1200, 1750, 2400] {
            let mut valid = args.clone();
            valid["edge"] = json!(edge);
            assert!(pdf_work("pdf_page", &valid).is_ok());
        }
        for (key, rejected) in [
            ("edge", json!(0)),
            ("edge", json!(1201)),
            ("edge", json!(u64::MAX)),
            ("page", json!(null)),
            ("page", json!(1.5)),
            ("page", json!(-1)),
            ("page", json!(4294967296u64)),
            ("query", json!("  ")),
            ("query", json!("字".repeat(129))),
        ] {
            let mut invalid = args.clone();
            invalid[key] = rejected;
            let cmd = if key == "query" {
                "pdf_find"
            } else {
                "pdf_page"
            };
            assert!(pdf_work(cmd, &invalid).is_err());
            if key == "page" {
                assert!(pdf_work("pdf_text", &invalid).is_err());
            }
        }
    }

    #[test]
    #[ignore = "requires a compiled FileSkiff FILESKIFF_COMMAND_TEST_EXE"]
    fn real_image_worker_delivers_rotated_png_and_dib_to_memory_only() {
        let exe = std::env::var_os("FILESKIFF_COMMAND_TEST_EXE").unwrap();
        assert!(Path::new(&exe).is_file());
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("源文件 01.png");
        let rows = [
            [255u8, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [32, 64, 96, 128],
            [0, 0, 0, 0],
            [64, 32, 16, 255],
        ];
        let bytes = super::super::picture::encode(&rows.concat(), 3, 2).unwrap();
        std::fs::write(&source, &bytes).unwrap();
        let copy = || Work::Picture {
            path: source.to_str().unwrap().to_owned(),
            stamp: super::super::picture::fingerprint(&bytes),
            page: 0,
            turns: 1,
            flip: false,
            raw_pixels: true,
            edit: Default::default(),
            destination: None,
        };
        let mut got = None;
        execute_with_picture_sink(copy(), vec![], &|| false, |png, dib, _, stop| {
            assert!(!stop());
            got = Some((png, dib));
            Ok(())
        })
        .unwrap();
        let (png, dib) = got.unwrap();
        let expected = [rows[3], rows[0], rows[4], rows[1], rows[5], rows[2]].concat();
        let mut reader = png::Decoder::new(std::io::Cursor::new(&png))
            .read_info()
            .unwrap();
        let mut rgba = vec![0; expected.len()];
        let header = reader.next_frame(&mut rgba).unwrap();
        assert_eq!((header.width, header.height), (2, 3));
        assert_eq!(&rgba, &expected);
        assert_eq!(dib.len(), 124 + rgba.len());
        assert_eq!(&dib[4..8], &2i32.to_le_bytes());
        assert_eq!(&dib[8..12], &(-3i32).to_le_bytes());
        for ([r, g, b, a], bgra) in expected
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dib[124..].as_chunks::<4>().0)
        {
            assert_eq!(bgra, &[*b, *g, *r, *a]);
        }
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        std::fs::write(&source, b"changed").unwrap();
        assert!(
            execute_with_picture_sink(copy(), vec![], &|| false, |_, _, _, _| panic!(
                "stale image delivered"
            ))
            .is_err()
        );
    }

    #[test]
    fn edited_picture_request_keeps_destination_out_of_the_decoder() {
        let edit = super::super::picture::Edit::parse(&json!({
            "crop":{"x":3,"y":2,"width":20,"height":8},
            "resize":{"width":10,"height":4}
        }))
        .unwrap();
        let work = Work::Picture {
            path: "source.png".into(),
            stamp: "original".into(),
            page: 0,
            turns: 3,
            flip: true,
            edit,
            raw_pixels: false,
            destination: Some("private-destination".into()),
        };
        let wire = serde_json::to_string(&work).unwrap();
        assert!(!wire.contains("destination"));
        let Work::Picture {
            edit: roundtrip,
            destination,
            ..
        } = serde_json::from_str(&wire).unwrap()
        else {
            panic!()
        };
        assert!(destination.is_none());
        assert_eq!(
            serde_json::to_value(roundtrip).unwrap(),
            serde_json::to_value(edit).unwrap()
        );
    }

    #[test]
    fn frames_are_bounded_and_reject_truncation() {
        assert!(read_block(&mut &u32::MAX.to_le_bytes()[..], RESPONSE_LIMIT).is_err());
        assert!(read_block(&mut &[3, 0, 0, 0, 1, 2][..], 10).is_err());
        assert!(write_block(&mut Vec::new(), b"large", 2).is_err());
        let mut bytes = Vec::new();
        write_block(&mut bytes, b"ok", 2).unwrap();
        assert_eq!(read_block(&mut bytes.as_slice(), 2).unwrap(), b"ok");
    }
    #[test]
    fn cancelled_request_never_starts_a_decoder() {
        let result = execute(
            Work::File {
                path: "missing".into(),
                folder: false,
                page: 0,
                expanded: false,
                hidden: false,
                protected: false,
            },
            vec![],
            &|| true,
        );
        assert_eq!(result.unwrap_err(), cancelled());
    }
}
