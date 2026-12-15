//! Translate supported Explorer-style arguments into filesystem navigation.
//! Nothing passed on the command line is executed as a program or shell verb.
use crate::{clean_path, files, i18n::t};
use serde::Serialize;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

const MAX_TABS: usize = 24;

#[derive(Default, Debug, Serialize)]
pub(crate) struct Target {
    pub folder: String,
    pub selection: Vec<String>,
    pub hidden: Vec<String>,
    pub preview: bool,
}

#[derive(Default, Debug)]
pub(crate) struct Launch {
    pub tabs: Vec<Target>,
    pub roots: Vec<String>,
    pub maximized: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Browse,
    Select,
    Preview,
}

fn unsupported(arg: &str) -> String {
    crate::i18n::fmt!(
        "不支持的启动参数或虚拟目录：{arg}\n请使用 --open 或 --select 和文件系统路径。",
        "Unsupported argument or virtual folder: {arg}\nUse --open or --select with a filesystem path."; arg
    )
}

fn missing() -> String {
    t(
        "请在启动参数后指定路径。",
        "A path is required after the launch option.",
    )
    .into()
}

fn resolve(raw: &str) -> Result<PathBuf, String> {
    let mut input = raw.trim().to_owned();
    if input.is_empty() {
        return Err(missing());
    }
    // The Win32 argv rules turn a quoted trailing backslash into a final quote.
    // A literal quote is never a valid component of a Windows file path.
    if input.ends_with('"') && input.matches('"').count() == 1 {
        input.pop();
        input.push('\\');
        if !Path::new(&input).is_absolute() {
            return Err(unsupported(raw));
        }
    }
    if input.contains(['"', '\0']) || input.starts_with("::") {
        return Err(unsupported(raw));
    }
    if input
        .get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("shell:"))
    {
        let kind = match input[6..].to_ascii_lowercase().as_str() {
            "desktop" => "desktop",
            "downloads" => "downloads",
            "personal" | "documents" | "my documents" => "documents",
            "my pictures" | "pictures" => "pictures",
            "profile" => "home",
            _ => return Err(unsupported(raw)),
        };
        input = files::locations()
            .into_iter()
            .find(|place| place.kind == kind)
            .ok_or_else(|| unsupported(raw))?
            .path;
    }
    let path = std::path::absolute(&input).map_err(|e| e.to_string())?;
    if !matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(..) |
            Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)))
    {
        return Err(unsupported(raw));
    }
    // Preserve directory junctions and symbolic links as paths in their own right.
    // Canonicalizing a selected link would reveal the link's target instead.
    let path: PathBuf = Path::new(&clean_path(&path)).components().collect();
    if path.components().any(|part| {
        matches!(part, Component::Normal(name)
        if name.to_string_lossy().contains([':', '*', '?']))
    }) {
        return Err(unsupported(raw));
    }
    Ok(path)
}

// Find the directory entry's actual spelling (including 8.3 aliases) without
// resolving the link to its destination. A directory snapshot uses that name.
fn entry_path(path: &Path) -> PathBuf {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW},
    };
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_DATAW::default();
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle != INVALID_HANDLE_VALUE {
        unsafe { FindClose(handle) };
        let count = data
            .cFileName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.cFileName.len());
        if let Ok(actual) = String::from_utf16(&data.cFileName[..count]) {
            return path.with_file_name(actual);
        }
    }
    path.to_owned()
}

impl Launch {
    fn add(&mut self, raw: &str, mode: Mode) -> Result<(), String> {
        let path = resolve(raw)?;
        let meta = fs::symlink_metadata(&path).map_err(|err| {
            crate::i18n::fmt!("无法访问“{raw}”：{err}", "Cannot access “{raw}”: {err}"; raw, err)
        })?;
        let folder = meta.file_attributes() & 0x10 != 0;
        let select = mode != Mode::Browse || !folder;
        let parent = if select {
            path.parent().unwrap_or(&path)
        } else {
            &path
        };
        let directory = clean_path(parent);
        let slot = match self.tabs.iter_mut().find(|tab| tab.folder == directory) {
            Some(tab) => tab,
            None => {
                if self.tabs.len() >= MAX_TABS {
                    return Err(t(
                        "一次最多打开 24 个目录。",
                        "Open at most 24 folders at a time.",
                    )
                    .into());
                }
                self.tabs.push(Target {
                    folder: directory,
                    ..Default::default()
                });
                self.tabs.last_mut().unwrap()
            }
        };
        if select && path.parent().is_some() {
            let full = clean_path(&entry_path(&path));
            if !slot.selection.contains(&full) {
                if meta.file_attributes() & 0x02 != 0 {
                    slot.hidden.push(full.clone());
                }
                slot.selection.push(full);
            }
        }
        slot.preview |= mode == Mode::Preview;
        Ok(())
    }
}

pub(crate) fn parse(input: impl IntoIterator<Item = String>) -> Result<Launch, String> {
    let mut args = input.into_iter();
    let mut result = Launch::default();
    let mut mode = Mode::Browse;
    let mut expecting = false;
    let mut literal = false;
    while let Some(value) = args.next() {
        let mut token = value.as_str();
        if !literal {
            if token == "--" {
                literal = true;
                continue;
            }
            if token.eq_ignore_ascii_case("--maximized") {
                result.maximized = true;
                continue;
            }
            if token == "--index-root" {
                let root = args.next().ok_or_else(missing)?;
                let path = fs::canonicalize(&root).map_err(|e| {
                    crate::i18n::fmt!("索引范围不可用：{e}", "Index folder unavailable: {e}"; e)
                })?;
                if !path.is_dir() {
                    return Err(t("索引范围需要文件夹。", "Select a folder to index.").into());
                }
                result.roots.push(clean_path(&path));
                continue;
            }
            // Only split the Explorer switch prefix. Commas in a filename are data.
            while token.starts_with('/') && !token.starts_with("//") {
                let (head, tail) = token.split_once(',').unwrap_or((token, ""));
                match head.trim_end().to_ascii_lowercase().as_str() {
                    "/n" | "/e" => {}
                    "/select" | "/open" => {
                        if expecting {
                            return Err(missing());
                        }
                        mode = if head.trim().eq_ignore_ascii_case("/select") {
                            Mode::Select
                        } else {
                            Mode::Browse
                        };
                        expecting = true;
                    }
                    _ => return Err(unsupported(token)),
                }
                token = tail.trim_start();
            }
            if token.is_empty() && value.starts_with('/') {
                continue;
            }
            if token.starts_with("--") {
                let (option, inline) = token
                    .split_once('=')
                    .map_or((token, None), |(a, b)| (a, Some(b)));
                if expecting {
                    return Err(missing());
                }
                mode = match option {
                    "--open" => Mode::Browse,
                    "--select" | "--locate" => Mode::Select,
                    "--preview" => Mode::Preview,
                    "--new-window" if inline.is_none() => continue,
                    _ => return Err(unsupported(token)),
                };
                expecting = true;
                let Some(path) = inline else { continue };
                token = path;
            }
        }
        result.add(token, mode)?;
        expecting = false;
    }
    if expecting {
        return Err(missing());
    }
    if result.tabs.is_empty()
        && let Some(folder) = result.roots.first()
    {
        result.tabs.push(Target {
            folder: folder.clone(),
            ..Default::default()
        });
    }
    if result.tabs.iter().any(|tab| tab.preview)
        && (result.tabs.len() != 1 || result.tabs[0].selection.len() != 1)
    {
        return Err(t(
            "快速预览需要一个文件或文件夹。",
            "Quick Look requires one file or folder.",
        )
        .into());
    }
    Ok(result)
}

pub(crate) fn integration(
    args: &serde_json::Value,
    hwnd: isize,
) -> Result<serde_json::Value, String> {
    use crate::shell_menu;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let action = crate::text(args, "action")?;
    let mut value = match action {
        "status" | "path" => {
            shell_menu::status().unwrap_or_else(|e| serde_json::json!({"menuError":e}))
        }
        "set" => shell_menu::set(
            args["enabled"]
                .as_bool()
                .ok_or(t("未指定右键菜单状态。", "Missing menu state."))?,
        )?,
        _ => return Err(t("未知的系统集成操作。", "Unknown integration action.").into()),
    };
    let path_change = if action == "path" {
        Some(
            args["enabled"]
                .as_bool()
                .ok_or(t("未指定 PATH 状态。", "Missing PATH state."))?,
        )
    } else {
        None
    };
    value["pathEntry"] = match crate::path_entry::request(&exe, path_change) {
        Err(e) if path_change.is_none() => serde_json::json!({"error":e}),
        other => other?,
    };
    command_examples(&mut value, &exe, hwnd);
    Ok(value)
}

// Only advertise a short command when it will address this copy, including
// for --query. The GUI launcher for a pinned window is not a CLI client.
fn command_examples(value: &mut serde_json::Value, exe: &Path, hwnd: isize) {
    let entry = &value["pathEntry"];
    let current = entry["enabled"] == true
        && entry["available"] == true
        && entry["stale"] != true
        && entry["conflict"] != true;
    let stable = entry["directory"]
        .as_str()
        .filter(|s| current && !s.is_empty())
        .map(|dir| Path::new(dir).join("fileskiff.exe"));
    let short = stable.is_some() && entry["shadowed"] != true;
    let program = if short {
        "fileskiff".to_owned()
    } else {
        let name = exe.file_name().unwrap_or_default().to_string_lossy();
        if name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            format!(r".\{name}")
        } else {
            format!(r#"".\{name}""#)
        }
    };
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let folder = clean_path(&windows);
    let file = clean_path(&windows.join("notepad.exe"));
    value["shortCommands"] = short.into();
    value["programPath"] = clean_path(stable.as_deref().unwrap_or(exe)).into();
    value["openCommand"] = format!(r#"{program} --open "{folder}""#).into();
    value["selectCommand"] = format!(r#"{program} --select "{file}""#).into();
    value["queryCommand"] = format!("{program} --query {hwnd}").into();
    value["hwnd"] = hwnd.into();
    value["exe"] = clean_path(exe).into();
}

/// A query is a read-only command. It never opens a window or attaches to
/// the clipboard and always returns a single UTF-8 JSON object on stdout.
pub(crate) fn print_query(mut input: impl Iterator<Item = String>) {
    use std::io::Write;
    let hwnd = input
        .next()
        .and_then(
            |s| match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                Some(num) => isize::from_str_radix(num, 16).ok(),
                None => s.parse::<isize>().ok(),
            },
        )
        .filter(|h| *h > 0 && input.next().is_none());
    let reply = hwnd
        .ok_or_else(|| {
            t(
                "用法：FileSkiff.exe --query <窗口句柄>",
                "Usage: FileSkiff.exe --query <HWND>",
            )
            .to_owned()
        })
        .and_then(crate::window_context::query);
    let (output, code) = match reply {
        Ok(mut snapshot) => {
            snapshot["hwnd"] = serde_json::json!(hwnd);
            (snapshot, 0)
        }
        Err(error) => (serde_json::json!({"error":error}), 1),
    };
    let _ = writeln!(std::io::stdout().lock(), "{output}");
    std::process::exit(code);
}

pub(crate) fn print_usage(version_only: bool) {
    use std::io::Write;
    let mut message = format!("FileSkiff {}", env!("CARGO_PKG_VERSION"));
    if !version_only {
        message.push_str(t(
            "\n\n--open <目录>    打开目录\n--select <路径>...    定位文件或文件夹\n/select,<路径>    兼容资源管理器定位\n--preview <路径>    快速预览\n--maximized    最大化打开\n--query <窗口句柄>    读取本机会话中指定窗口的 JSON 信息\n\n路径含空格时请加双引号。直接传文件路径只定位，不会执行文件。",
            "\n\n--open <folder>    Open a folder\n--select <path>...    Reveal files or folders\n/select,<path>    Explorer-style selection\n--preview <path>    Quick Look\n--maximized    Maximize the window\n--query <HWND>    Read a window in this session as JSON\n\nQuote paths containing spaces. Passing a file path selects it without execution."
        ));
        message.push_str("\n\n--quicker-fm describe\n--quicker-fm call --request-file <JSON>");
        message.push_str("\n\n--uninstall    ");
        message.push_str(t("打开卸载向导", "Open uninstall wizard"));
    }
    // The release EXE is a Windows GUI application. Scripts may redirect the
    // standard output stream, while Win+R needs visible help.
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{GetStdHandle, STD_OUTPUT_HANDLE},
        UI::WindowsAndMessaging::{MB_ICONINFORMATION, MessageBoxW},
    };
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
        let _ = writeln!(std::io::stdout().lock(), "{message}");
    } else {
        let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("FileSkiff"),
                MB_ICONINFORMATION,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse_args(args: &[&str]) -> Result<Launch, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn integration_examples_follow_the_current_window_and_copy_the_stable_client() {
        let mut state = serde_json::json!({"pathEntry":{
            "enabled":true, "available":true, "directory":r"C:\Tools\Commands"
        }});
        let exe = Path::new(r"D:\Apps\My Files\FileSkiff.exe");
        command_examples(&mut state, exe, 1234);
        assert_eq!(state["programPath"], r"C:\Tools\Commands\fileskiff.exe");
        assert_eq!(state["queryCommand"], "fileskiff --query 1234");
        assert!(
            state["openCommand"]
                .as_str()
                .unwrap()
                .starts_with("fileskiff --open \"")
        );
        assert!(
            state["selectCommand"]
                .as_str()
                .unwrap()
                .starts_with("fileskiff --select \"")
        );
        assert!(!state.to_string().contains("%path%"));
        state["pathEntry"]["shadowed"] = true.into();
        command_examples(&mut state, exe, 1234);
        assert_eq!(state["queryCommand"], r".\FileSkiff.exe --query 1234");
        assert_eq!(state["programPath"], r"C:\Tools\Commands\fileskiff.exe");
    }

    #[test]
    fn integration_examples_never_use_an_unrelated_path_alias() {
        let exe = Path::new(r"C:\Users\Demo\AppData\Local\Quicker\action-data\id\My Files.exe");
        for entry in [
            serde_json::json!({"error":"unavailable"}),
            serde_json::json!({"enabled":false, "available":true,"directory":"D:\\Tools"}),
            serde_json::json!({"enabled":true, "available":true,"stale":true,"directory":"D:\\Tools"}),
            serde_json::json!({"enabled":true, "available":true,"conflict":true,"directory":"D:\\Tools"}),
        ] {
            let mut state = serde_json::json!({"pathEntry":entry});
            command_examples(&mut state, exe, 42);
            assert_eq!(state["shortCommands"], false);
            assert_eq!(state["programPath"], clean_path(exe));
            assert_eq!(state["queryCommand"], r#"".\My Files.exe" --query 42"#);
            for key in ["openCommand", "selectCommand", "queryCommand"] {
                assert!(!state[key].as_str().unwrap().contains("Quicker"));
            }
        }
    }

    #[test]
    fn explorer_arguments_keep_spaces_commas_and_directory_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let name = clean_path(&tmp.path().join("中 文, a & B"));
        fs::create_dir(&name).unwrap();
        for args in [
            vec![format!("/select,{name}")],
            vec![format!("/N,/e,/SELECT,{name}")],
            vec!["/select,".into(), name.clone()],
            vec!["/select".into(), name.clone()],
            vec!["--locate".into(), name.clone()],
            vec![format!("--select={name}")],
        ] {
            let result = parse(args).unwrap();
            assert_eq!(result.tabs[0].folder, clean_path(tmp.path()));
            assert_eq!(result.tabs[0].selection, [name.as_str()]);
        }
        let result = parse_args(&["--maximized", "--open", &format!(r"{name}\.")]).unwrap();
        assert_eq!(result.tabs[0].folder, name);
        assert!(result.tabs[0].selection.is_empty() && result.maximized);
        assert_eq!(
            parse_args(&[&format!("{name}\"")]).unwrap().tabs[0].folder,
            name
        );
    }

    #[test]
    fn multiple_files_group_into_tabs_and_never_execute() {
        let tmp = tempfile::tempdir().unwrap();
        let a = clean_path(&tmp.path().join("one.cmd"));
        let b = clean_path(&tmp.path().join("two.exe"));
        let c = clean_path(&tmp.path().join("sub"));
        fs::write(&a, []).unwrap();
        fs::write(&b, []).unwrap();
        fs::create_dir(&c).unwrap();
        let r = parse_args(&[&a, &b, &a, "--open", &c]).unwrap();
        assert_eq!(r.tabs.len(), 2);
        assert_eq!(r.tabs[0].selection, [a.as_str(), b.as_str()]);
        assert!(parse_args(&["--preview", &a]).unwrap().tabs[0].preview);
        assert!(parse_args(&["--preview", &a, &b]).is_err());
        assert!(parse_args(&["--select"]).is_err());
        assert!(parse_args(&["/root,", &c]).is_err());
        assert!(parse_args(&["shell:RecycleBinFolder"]).is_err());
        assert!(parse_args(&["--select", "--open", &c]).is_err());
        assert!(parse_args(&["--unknown"]).is_err());
        assert!(parse_args(&[&format!(r"{c}\missing")]).is_err());
        assert!(parse_args(&[]).unwrap().tabs.is_empty());
    }

    #[test]
    fn drive_root_and_scoped_launch() {
        let root = std::env::var("SystemDrive").unwrap() + "\\";
        for argument in [root.clone(), root.replace('\\', "\""), format!(r"{root}\.")] {
            assert_eq!(
                parse_args(&["--select", &argument]).unwrap().tabs[0].folder,
                root
            );
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = clean_path(tmp.path());
        assert_eq!(
            parse_args(&["--index-root", &path]).unwrap().tabs[0].folder,
            path
        );
    }
}
