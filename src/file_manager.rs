//! Optional, one-shot file-manager v1 transport. No provider discovery,
//! settings reads, WebView creation, or clipboard fallback in the client.
use crate::{i18n::t, window_context};
use serde::{Deserialize, Deserializer, de};
use serde_json::{Map, Value, json};
use std::{
    env, fmt, fs,
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
};

const LIMIT: usize = 256 * 1024;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy)]
enum Error {
    Invalid,
    Version,
    Unsupported,
    Missing,
    Denied,
    NotReady,
    OtherExecutable,
    Privilege,
    NoWindowAccess,
    TooLarge,
    Gone,
    NotRunning,
    Internal,
}

impl Error {
    fn body(self) -> Value {
        let (code, message) = match self {
            Self::Invalid => ("invalidArgument", "Invalid file manager request."),
            Self::Version => (
                "unsupportedVersion",
                "Only protocol version 1 is supported.",
            ),
            Self::Unsupported => ("unsupported", "Operation or path type not supported."),
            Self::Missing => ("pathNotFound", "The item could not be found."),
            Self::Denied => (
                "accessDenied",
                t(
                    "无法访问该路径，请检查文件或目录权限。",
                    "Check access to the requested file or folder.",
                ),
            ),
            Self::NotReady => (
                "accessDenied",
                t(
                    "青屿窗口正在初始化或已关闭，请切回已加载的文件列表再试。",
                    "The FileSkiff window is starting up or has closed. Switch to a loaded file list and try again.",
                ),
            ),
            Self::OtherExecutable => (
                "accessDenied",
                t(
                    "所选程序与目标窗口不匹配。请核对青屿「设置 → 清理与卸载」中的程序路径，在 Quicker 中重新检测。",
                    "The selected program does not match this window. Check the executable in FileSkiff Settings → Cleanup & uninstall, then detect it again in Quicker.",
                ),
            ),
            Self::Privilege => (
                "accessDenied",
                t(
                    "无法确认普通用户权限。请使用普通权限运行协议客户端和青屿窗口。",
                    "Run the protocol client and the FileSkiff window without administrator privileges.",
                ),
            ),
            Self::NoWindowAccess => (
                "accessDenied",
                t(
                    "无法读取目标窗口。请确认两个程序在同一 Windows 用户会话中运行。",
                    "Cannot read this window. Check that both programs run in the same Windows user session.",
                ),
            ),
            Self::TooLarge => (
                "tooLarge",
                "The request or complete response exceeds 256 KiB.",
            ),
            Self::Gone => ("targetGone", "The window no longer matches this process."),
            Self::NotRunning => ("notRunning", "The specified process is no longer running."),
            Self::Internal => ("internalError", "FileSkiff could not complete the request."),
        };
        json!({"code":code,"message":message})
    }
}

fn describe() -> io::Result<Value> {
    let exe = env::current_exe()?;
    Ok(json!({
        "protocol":"quicker.fileManager","versions":[1],
        "id":"io.github.shuimowang.fileskiff","name":"FileSkiff",
        "windowExecutables":[exe.to_str().ok_or(io::ErrorKind::InvalidData)?],
        "v1":{"operations":["openFolder","reveal","context"]}
    }))
}

// Extract a unique request ID separately so errors elsewhere in the envelope
// can be reported without accepting duplicate IDs or guessing the caller.
#[derive(Deserialize)]
struct Address {
    #[serde(rename = "requestId")]
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u64,
    #[serde(rename = "requestId")]
    _id: de::IgnoredAny,
    op: String,
    args: Fields,
    #[serde(default)]
    target: Fields,
}

// All supported argument values are scalars or arrays of strings. Reject
// duplicate field names before a JSON map can silently replace the first.
#[derive(Default)]
struct Fields(Option<Value>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Object;
        impl<'de> de::Visitor<'de> for Object {
            type Value = Fields;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object with unique fields")
            }
            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut input: A,
            ) -> std::result::Result<Fields, A::Error> {
                let mut map = Map::new();
                while let Some((key, value)) = input.next_entry::<String, Value>()? {
                    if map.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate field"));
                    }
                }
                Ok(Fields(Some(Value::Object(map))))
            }
        }
        deserializer.deserialize_map(Object)
    }
}

fn parse(raw: &[u8]) -> Result<Request> {
    if raw.len() > LIMIT {
        return Err(Error::TooLarge);
    }
    // Future versions can have completely different fields.
    #[derive(Deserialize)]
    struct Version {
        version: u64,
    }
    if serde_json::from_slice::<Version>(raw)
        .map_err(|_| Error::Invalid)?
        .version
        != 1
    {
        return Err(Error::Version);
    }
    let req: Request = serde_json::from_slice(raw).map_err(|_| Error::Invalid)?;
    debug_assert_eq!(req.version, 1);
    Ok(req)
}

fn single<'a>(args: &'a Value, key: &str) -> Result<&'a Value> {
    if args.as_object().is_none_or(|x| x.len() != 1) {
        return Err(Error::Invalid);
    }
    args.get(key).ok_or(Error::Invalid)
}

fn local_path(raw: &str) -> Result<&str> {
    if raw.starts_with(r"\\") || raw.starts_with("//") || raw.encode_utf16().count() >= 260 {
        return Err(Error::Unsupported);
    }
    let [drive, b':', b'\\', ..] = raw.as_bytes() else {
        return Err(Error::Invalid);
    };
    if !drive.is_ascii_alphabetic() {
        return Err(Error::Invalid);
    }
    if raw.len() == 3 {
        return Ok(raw);
    }
    let path = raw.trim_end_matches('\\');
    if path.len() < 4
        || path[3..]
            .split('\\')
            .any(|name| crate::files::child_path(Path::new(""), name).is_err())
    {
        return Err(Error::Invalid);
    }
    Ok(path)
}

// Rust's null stdio still permits Windows to inherit OTHER inheritable
// handles, including the original pipes supplied by some hosts. Disable
// handle inheritance for the GUI entirely, including unused pipe copies.
fn start_window(exe: &Path, select: bool, path: &str) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CreateProcessW, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
        },
    };
    let name: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mode = if select { "--select" } else { "--open" };
    // The executable path comes from Windows. local_path forbids embedded
    // quotes and strips trailing backslashes except for a drive root.
    let suffix = if path.ends_with('\\') { r"\" } else { "" };
    let mut line: Vec<u16> = format!(r#""{}" {mode} "{path}{suffix}""#, exe.display())
        .encode_utf16()
        .chain([0])
        .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();
    // SAFETY: both terminated buffers outlive this call. The application
    // name is fixed, and on success both returned handles belong to us.
    unsafe {
        if CreateProcessW(
            name.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            null(),
            &startup,
            &mut child,
        ) == 0
        {
            return Err(Error::Internal);
        }
        CloseHandle(child.hThread);
        CloseHandle(child.hProcess);
    }
    Ok(())
}

fn dispatch(select: bool, input: &str, relay: bool) -> Result<()> {
    let path = local_path(input)?;
    if select && Path::new(path).parent().is_none() {
        return Err(Error::Invalid);
    }
    if !crate::files::identity::local(Path::new(path)) {
        return Err(Error::Unsupported);
    }
    let meta = fs::symlink_metadata(path).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied => Error::Denied,
        io::ErrorKind::NotFound => Error::Missing,
        _ => Error::Invalid,
    })?;
    if !select && meta.file_attributes() & 0x10 == 0 {
        return Err(Error::Invalid);
    }
    // A short-lived relay hands off the GUI before the response is written.
    let exe = env::current_exe().map_err(|_| Error::Internal)?;
    if relay {
        return start_window(&exe, select, path);
    }
    let mut child = Command::new(exe)
        .arg("--fm-launch")
        .arg(if select { "--select" } else { "--open" })
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::Internal)?;
    if !child.wait().is_ok_and(|status| status.success()) {
        return Err(Error::Internal);
    }
    Ok(())
}

fn context(target: &Value, args: &Value) -> Result<Value> {
    if target.as_object().is_none_or(|x| x.len() != 2) {
        return Err(Error::Invalid);
    }
    let hwnd = target["hwnd"]
        .as_str()
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<isize>().ok())
        .filter(|n| *n > 0)
        .ok_or(Error::Invalid)?;
    let pid = target["pid"]
        .as_u64()
        .and_then(|x| u32::try_from(x).ok())
        .filter(|p| *p > 0)
        .ok_or(Error::Invalid)?;
    let fields = single(args, "fields")?
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or(Error::Invalid)?;
    let (mut location, mut selection) = (false, false);
    for field in fields {
        match field.as_str() {
            Some("location") if !location => location = true,
            Some("selection") if !selection => selection = true,
            _ => return Err(Error::Invalid),
        }
    }
    // Never fall back to the foreground window or a different instance.
    match window_context::window_pid(hwnd) {
        Ok(actual) if actual != pid => return Err(Error::Gone),
        Err(_) if !window_context::process_exists(pid) => return Err(Error::NotRunning),
        Err(_) => return Err(Error::Gone),
        _ => {}
    }
    let snapshot = window_context::protocol_snapshot(hwnd, pid).map_err(|e| match e {
        window_context::ReadError::NotReady => Error::NotReady,
        window_context::ReadError::OtherExecutable => Error::OtherExecutable,
        window_context::ReadError::Privilege => Error::Privilege,
        window_context::ReadError::Denied(_) => Error::NoWindowAccess,
        window_context::ReadError::Failed => Error::Internal,
    });
    if window_context::window_pid(hwnd) != Ok(pid) {
        return Err(Error::Gone);
    }
    let mut result = json!({"hwnd":hwnd.to_string(),"pid":pid});
    project(&snapshot?, &mut result, location, selection)?;
    Ok(result)
}

fn project(snapshot: &Value, result: &mut Value, location: bool, selection: bool) -> Result<()> {
    if location {
        result["location"] = match snapshot["view"].as_str() {
            Some("search") => json!({"kind":"virtual","label":"Search"}),
            Some("recycleBin") => json!({"kind":"virtual","label":"Recycle Bin"}),
            Some("recent") => json!({"kind":"virtual","label":"Recent"}),
            Some("directory") => {
                let path = snapshot["path"].as_str().ok_or(Error::Unsupported)?;
                json!({"kind":"fileSystem","path":local_path(path)?})
            }
            _ => return Err(Error::Unsupported),
        }
    }
    if selection {
        let items = snapshot["selection"].as_array().ok_or(Error::Unsupported)?;
        if snapshot["truncated"] != false
            || snapshot["selectionCount"].as_u64() != Some(items.len() as u64)
        {
            return Err(Error::TooLarge);
        }
        let paths = items
            .iter()
            .map(|item| {
                let path = local_path(item.as_str().ok_or(Error::Unsupported)?)?;
                Ok(Value::String(path.to_owned()))
            })
            .collect::<Result<Vec<_>>>()?;
        result["selection"] = Value::Array(paths);
    }
    Ok(())
}

fn execute(request: Request) -> Result<Value> {
    if !window_context::ordinary_client() {
        return Err(Error::Privilege);
    }
    let args = request.args.0.ok_or(Error::Invalid)?;
    match request.op.as_str() {
        "context" => context(&request.target.0.ok_or(Error::Invalid)?, &args),
        "openFolder" | "reveal" => {
            if request.target.0.is_some() {
                return Err(Error::Invalid);
            }
            let select = request.op == "reveal";
            let input = if select {
                let paths = single(&args, "paths")?.as_array().ok_or(Error::Invalid)?;
                if paths.len() > 1 {
                    return Err(Error::Unsupported);
                }
                paths.first().ok_or(Error::Invalid)?
            } else {
                single(&args, "path")?
            };
            dispatch(select, input.as_str().ok_or(Error::Invalid)?, false)?;
            Ok(json!({"effect":"requested"}))
        }
        _ => Err(Error::Unsupported),
    }
}

fn response(id: &str, outcome: Result<Value>) -> Vec<u8> {
    let value = match outcome {
        Ok(result) => json!({"version":1,"requestId":id,"status":"ok","result":result}),
        Err(err) => json!({"version":1,"requestId":id,"status":"error","error":err.body()}),
    };
    value.to_string().into_bytes()
}

fn reply(raw: &[u8]) -> Option<Vec<u8>> {
    std::str::from_utf8(raw).ok()?;
    if raw.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
        return None;
    }
    let Address { id } = serde_json::from_slice(raw).ok()?;
    if id.is_empty() {
        return None;
    }
    let overflow = response(&id, Err(Error::TooLarge));
    // Check that even an error is representable before dispatching any GUI.
    if overflow.len() > LIMIT {
        return None;
    }
    let bytes = response(&id, parse(raw).and_then(execute));
    Some(if bytes.len() > LIMIT { overflow } else { bytes })
}

fn request_bytes(name: &str) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let path = local_path(name).map_err(|_| io::ErrorKind::InvalidInput)?;
    // A local request must not redirect the reader to a network share or
    // a device. Check parents from the drive down, and the file by handle.
    let path = Path::new(path);
    if !crate::files::identity::local(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for parent in path
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if fs::symlink_metadata(parent)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > 2 * LIMIT as u64
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Allow a bounded over-read only to recover a unique ID for tooLarge.
    let mut raw = Vec::new();
    file.take((2 * LIMIT + 1) as u64).read_to_end(&mut raw)?;
    Ok(raw)
}

pub(crate) fn run(command: &str, args: Vec<String>) -> std::result::Result<(), ()> {
    let bytes = match args.as_slice() {
        [mode, path]
            if command == "--fm-launch" && matches!(mode.as_str(), "--open" | "--select") =>
        {
            if !window_context::ordinary_client() {
                return Err(());
            }
            return dispatch(mode == "--select", path, true).map_err(|_| ());
        }
        [op] if command == "--quicker-fm" && op == "describe" => {
            describe().map_err(|_| ())?.to_string().into_bytes()
        }
        [op, flag, name]
            if command == "--quicker-fm" && op == "call" && flag == "--request-file" =>
        {
            reply(&request_bytes(name).map_err(|_| ())?).ok_or(())?
        }
        _ => return Err(()),
    };
    let mut output = io::stdout().lock();
    output
        .write_all(&bytes)
        .and_then(|_| output.flush())
        .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(raw: impl AsRef<[u8]>) -> Value {
        let bytes = reply(raw.as_ref()).expect("expected an unambiguous ID");
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(result["status"], "error");
        assert_eq!(result["version"], 1);
        assert_eq!(result["requestId"], "a");
        assert!(result.get("result").is_none());
        result["error"]["code"].clone()
    }

    #[test]
    fn access_errors_keep_the_protocol_code_with_distinct_hints() {
        let mut messages = std::collections::HashSet::new();
        for error in [
            Error::NotReady,
            Error::OtherExecutable,
            Error::Privilege,
            Error::NoWindowAccess,
            Error::Denied,
        ] {
            let body = error.body();
            assert_eq!(body["code"], "accessDenied");
            assert!(messages.insert(body["message"].as_str().unwrap().to_owned()));
        }
    }

    #[test]
    fn advertises_only_open_reveal_and_read() {
        let value = describe().unwrap();
        assert_eq!(value["versions"], json!([1]));
        assert_eq!(
            value["windowExecutables"],
            json!([env::current_exe().unwrap()])
        );
        assert_eq!(
            value["v1"],
            json!({"operations":["openFolder","reveal","context"]})
        );
        for name in ["setSelection", "navigate", "views", "recent", "OpenFolder"] {
            let msg = json!({"version":1,"requestId":"a","op":name,"args":{}});
            assert_eq!(error(msg.to_string()), "unsupported");
        }
        assert_eq!(
            error(r#"{"requestId":"a","version":9,"newField":true}"#),
            "unsupportedVersion"
        );
    }

    #[test]
    fn malformed_messages_never_become_gui_commands() {
        for raw in [
            "",
            "{}",
            "[]",
            "[\"a\"]",
            r#"{"requestId":""}"#,
            r#"{"requestId":2}"#,
            r#"{"requestId":"a","request\u0049d":"b"}"#,
            r#"{"requestId":"a"}{}"#,
            "\u{feff}{\"requestId\":\"a\"}",
        ] {
            assert!(reply(raw.as_bytes()).is_none());
        }
        for raw in [
            r#"{"version":1,"requestId":"a","op":"context","op":"reveal","args":{}}"#,
            r#"{"version":1,"requestId":"a","op":"reveal","args":{"paths":["x"],"p\u0061ths":["y"]}}"#,
            r#"{"version":1,"requestId":"a","op":"context","target":{"hwnd":"1","pid":1,"pid":1},"args":{"fields":["location"]}}"#,
            r#"{"version":1,"requestId":"a","op":"openFolder","args":{"path":"D:\\"},"target":null}"#,
            r#"{"version":1,"requestId":"a","op":"openFolder","args":{"path":"D:\\","other":1}}"#,
            r#"{"version":1,"requestId":"a","op":"reveal","args":{"paths":["C:\\"]}}"#,
            r#"{"version":1,"requestId":"a","op":"context","unknown":true,"args":{}}"#,
        ] {
            assert_eq!(error(raw), "invalidArgument");
        }
    }

    #[test]
    fn literal_local_names_preserve_case_and_reject_aliases() {
        assert_eq!(local_path(r"D:\").unwrap(), r"D:\");
        assert_eq!(
            local_path(r"D:\合同 & %TEMP%\a B\").unwrap(),
            r"D:\合同 & %TEMP%\a B"
        );
        for bad in [
            r"\\server\folder",
            r"\\.\pipe\name",
            r"\\?\C:\Windows",
            r"C:a",
            r"C:\dir\..",
            r"C:\AUX.txt",
            r"C:\file:other",
            r"C:\LPT¹",
            r"C:\*.txt",
            r"C:\a.",
            r"C:\a ",
            r"shell:home",
        ] {
            assert!(local_path(bad).is_err(), "{bad}");
        }
        let name = tempfile::NamedTempFile::new().unwrap();
        let file = name.path().to_str().unwrap();
        let msg = json!({"version":1,"requestId":"a","op":"openFolder","args":{"path":file}});
        assert_eq!(error(msg.to_string()), "invalidArgument");
        drop(name);
        assert_eq!(error(msg.to_string()), "pathNotFound");
    }

    #[test]
    fn context_never_leaks_unrequested_fields_or_partial_selections() {
        let mut snapshot = json!({"view":"search","path":r"D:\Private","tabs":["private"],"selection":[r"C:\Work\A",r"D:\B\"],"selectionCount":2,"truncated":false});
        let mut result = json!({});
        project(&snapshot, &mut result, true, false).unwrap();
        assert_eq!(
            result,
            json!({"location":{"kind":"virtual","label":"Search"}})
        );
        result = json!({});
        project(&snapshot, &mut result, false, true).unwrap();
        assert_eq!(result, json!({"selection":[r"C:\Work\A",r"D:\B"]}));
        snapshot["truncated"] = true.into();
        assert!(matches!(
            project(&snapshot, &mut result, false, true),
            Err(Error::TooLarge)
        ));
        snapshot["truncated"] = false.into();
        snapshot["selectionCount"] = 9.into();
        assert!(matches!(
            project(&snapshot, &mut result, true, true),
            Err(Error::TooLarge)
        ));
    }

    #[test]
    fn caller_owns_the_request_and_size_limit_is_in_bytes() {
        let mut msg = r#"{"version":1,"requestId":"a","op":"recent","args":{}}"#.to_owned();
        msg.push_str(&" ".repeat(LIMIT - msg.len()));
        assert_eq!(error(&msg), "unsupported");
        msg.push(' ');
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("本地请求 %TEMP% & 1.json");
        fs::write(&path, &msg).unwrap();
        let raw = request_bytes(path.to_str().unwrap()).unwrap();
        assert_eq!(raw, fs::read(&path).unwrap());
        assert_eq!(error(raw), "tooLarge");
        assert!(request_bytes("request.json").is_err());
    }
}
