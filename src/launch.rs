//! Translate supported Explorer-style arguments into filesystem navigation.
//! Nothing passed on the command line is executed as a program or shell verb.
use crate::{clean_path, files, i18n::t};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

mod probe;
const MAX_TABS: usize = 24;

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(crate) enum Missing {
    #[default]
    Fail,
    Skip,
    Parent,
}

#[derive(Debug, Default)]
pub(crate) struct Plan {
    pub launch: Launch,
    pub skipped: Vec<String>,
    pub fallback: Vec<serde_json::Value>,
}

// Release all planning scratch space before the client waits for a window.
#[derive(Default)]
struct Scratch {
    probe: probe::Probe,
    seen: std::collections::HashSet<(PathBuf, Mode)>,
    directories: std::collections::HashMap<PathBuf, String>,
    items: std::collections::HashSet<String>,
}

impl Plan {
    fn add(
        &mut self,
        raw: &str,
        mode: Mode,
        policy: Missing,
        scratch: &mut Scratch,
        remaining: usize,
    ) -> Result<(), crate::automation::Failure> {
        use crate::automation::Failure;
        let mut path = resolve(raw)?;
        if !scratch.seen.insert((path.clone(), mode)) {
            return Ok(());
        }
        let original = path.clone();
        // Probe only existing directory entries. A missing path never turns
        // into a ShellExecute call, even when its extension is executable.
        let listed = if mode == Mode::Select {
            scratch.probe.exact(&path, remaining)
        } else {
            None
        };
        let attributes = if let Some(attributes) = listed {
            attributes
        } else {
            loop {
                match fs::symlink_metadata(&path) {
                    Ok(meta) if path == original || meta.is_dir() => break meta.file_attributes(),
                    Ok(_) => {}
                    Err(e)
                        if e.kind() == std::io::ErrorKind::NotFound
                            || e.kind() == std::io::ErrorKind::NotADirectory =>
                    {
                        match policy {
                            Missing::Skip => {
                                self.skipped.push(clean_path(&original));
                                return Ok(());
                            }
                            Missing::Parent => {}
                            Missing::Fail => return Err(Failure::io(e, &path)),
                        }
                    }
                    Err(e) => return Err(Failure::io(e, &path)),
                }
                if !path.pop() {
                    return Err(Failure::new("not_found", "No existing parent directory."));
                }
            }
        };
        let fallback = original != path;
        if fallback {
            self.fallback.push(
                serde_json::json!({"requested":clean_path(&original),"path":clean_path(&path)}),
            );
        }
        let folder = attributes & 0x10 != 0;
        let select = !fallback && (mode != Mode::Browse || !folder);
        let parent = if select {
            path.parent().unwrap_or(&path)
        } else {
            &path
        };
        // Preserve junctions. Normalize path casing only when canonicalization
        // identifies the same spelling, not a redirected destination.
        let directory = scratch
            .directories
            .entry(parent.to_owned())
            .or_insert_with(|| {
                let original = clean_path(parent);
                fs::canonicalize(parent)
                    .ok()
                    .map(|p| clean_path(&p))
                    .filter(|actual| actual.eq_ignore_ascii_case(&original))
                    .unwrap_or(original)
            });
        let slot = match self
            .launch
            .tabs
            .iter_mut()
            .find(|tab| tab.folder == *directory)
        {
            Some(tab) => tab,
            None => {
                if self.launch.tabs.len() >= MAX_TABS {
                    return Err(Failure::new(
                        "tab_limit",
                        t(
                            "一次最多打开 24 个目录。",
                            "Open at most 24 folders at a time.",
                        ),
                    ));
                }
                self.launch.tabs.push(Target {
                    folder: directory.clone(),
                    ..Default::default()
                });
                self.launch.tabs.last_mut().unwrap()
            }
        };
        if select && path.parent().is_some() {
            let actual = if listed.is_some() {
                path
            } else {
                entry_path(&path)
            };
            let leaf = actual.file_name().ok_or_else(|| unsupported(raw))?;
            let full = clean_path(&Path::new(directory).join(leaf));
            if scratch.items.insert(full.clone()) {
                if scratch.items.len() > 20_000 {
                    return Err(crate::automation::Failure::new(
                        "too_large",
                        "At most 20000 selected paths.",
                    ));
                }
                if attributes & 0x02 != 0 {
                    slot.hidden.push(full.clone());
                }
                slot.selection.push(full);
            }
        }
        slot.preview |= !fallback && mode == Mode::Preview;
        Ok(())
    }
}

pub(crate) fn parse(input: impl IntoIterator<Item = String>) -> Result<Launch, String> {
    plan(input, Missing::Fail)
        .map(|p| p.launch)
        .map_err(|e| e.message)
}

pub(crate) fn plan(
    input: impl IntoIterator<Item = String>,
    policy: Missing,
) -> Result<Plan, crate::automation::Failure> {
    let mut args = input.into_iter();
    let mut result = Plan::default();
    let mut scratch = Scratch::default();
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
                result.launch.maximized = true;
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
                result.launch.roots.push(clean_path(&path));
                continue;
            }
            // Only split the Explorer switch prefix. Commas in a filename are data.
            while token.starts_with('/') && !token.starts_with("//") {
                let (head, tail) = token.split_once(',').unwrap_or((token, ""));
                match head.trim_end().to_ascii_lowercase().as_str() {
                    "/n" | "/e" => {}
                    "/select" | "/open" => {
                        if expecting {
                            return Err(missing().into());
                        }
                        mode = if head.trim().eq_ignore_ascii_case("/select") {
                            Mode::Select
                        } else {
                            Mode::Browse
                        };
                        expecting = true;
                    }
                    _ => return Err(unsupported(token).into()),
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
                    return Err(missing().into());
                }
                mode = match option {
                    "--open" => Mode::Browse,
                    "--select" | "--locate" => Mode::Select,
                    "--preview" => Mode::Preview,
                    "--new-window" if inline.is_none() => continue,
                    _ => return Err(unsupported(token).into()),
                };
                expecting = true;
                let Some(path) = inline else { continue };
                token = path;
            }
        }
        result.add(token, mode, policy, &mut scratch, args.size_hint().0)?;
        expecting = false;
    }
    if expecting {
        return Err(missing().into());
    }
    if result.launch.tabs.is_empty() && !result.skipped.is_empty() {
        return Err(
            crate::automation::Failure::new("not_found", "No requested paths exist.")
                .with_skipped(result.skipped),
        );
    }
    if result.launch.tabs.is_empty()
        && let Some(folder) = result.launch.roots.first()
    {
        result.launch.tabs.push(Target {
            folder: folder.clone(),
            ..Default::default()
        });
    }
    if result.launch.tabs.iter().any(|tab| tab.preview)
        && (result.launch.tabs.len() != 1 || result.launch.tabs[0].selection.len() != 1)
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
        "status" | "path" | "association" | "defaultApps" | "direct" | "adminFolders" => {
            shell_menu::status().unwrap_or_else(|e| serde_json::json!({"menuError":e}))
        }
        "set" => shell_menu::set(
            args["enabled"]
                .as_bool()
                .ok_or(t("未指定右键菜单状态。", "Missing menu state."))?,
            args.get("menuItems")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| e.to_string())?,
        )?,
        _ => return Err(t("未知的系统集成操作。", "Unknown integration action.").into()),
    };
    let direct = if action == "direct" {
        let enabled = args["enabled"]
            .as_bool()
            .ok_or_else(crate::integration_cleanup::changed)?;
        Ok(shell_menu::direct::set(enabled)?)
    } else {
        shell_menu::direct::status()
    };
    match direct {
        Ok(info) => value["direct"] = info,
        Err(reason) => value["directError"] = reason.into(),
    }
    let admin = if action == "adminFolders" {
        let enabled = args["enabled"]
            .as_bool()
            .ok_or_else(crate::integration_cleanup::changed)?;
        if enabled
            && (value["direct"]["enabled"] != true
                || value["direct"]["conflict"] != false
                || value["direct"]["stale"] != false)
        {
            return Err(t(
                "请先开启「用青屿直接打开文件夹」。",
                "Turn on direct folder opening first.",
            )
            .into());
        }
        Ok(shell_menu::admin::set(enabled, hwnd)?)
    } else {
        shell_menu::admin::status()
    };
    match admin {
        Ok(info) => value["adminFolders"] = info,
        Err(reason) => value["adminFoldersError"] = reason.into(),
    }
    let association = match action {
        "association" => {
            let formats: Vec<String> =
                serde_json::from_value(args["formats"].clone()).map_err(|e| e.to_string())?;
            Ok(shell_menu::association::set(&formats)?)
        }
        "defaultApps" => {
            shell_menu::association::open_settings()?;
            shell_menu::association::status()
        }
        _ => shell_menu::association::status(),
    };
    match association {
        Ok(info) => value["association"] = info,
        Err(e) => value["associationError"] = e.into(),
    }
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

// A short command is ready to run only when PATH addresses this installation.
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
    // Examples describe the stable command only. If it is not usable the
    // panel shows setup instructions instead of a versioned cache filename.
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let example = |op: &str, name: &str| {
        let path = clean_path(&windows.join(name));
        format!(r#"fileskiff {op} "{path}""#)
    };
    value["shortCommands"] = short.into();
    value["programPath"] = clean_path(stable.as_deref().unwrap_or(exe)).into();
    value["openCommand"] = "fileskiff --open .".into();
    value["selectCommand"] = example("--select", "notepad.exe").into();
    value["previewCommand"] = example("--preview", "win.ini").into();
    value["queryCommand"] = "fileskiff --query active --json".into();
    value["hwnd"] = hwnd.into();
    value["exe"] = clean_path(exe).into();
}

pub(crate) fn print_message(message: &str, allow_dialog: bool) {
    use std::io::Write;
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
    } else if allow_dialog {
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
    fn integration_examples_use_stable_paths_and_copy_the_stable_client() {
        let mut state = serde_json::json!({"pathEntry":{
            "enabled":true, "available":true, "directory":r"C:\Tools\Commands"
        }});
        let exe = Path::new(r"D:\Apps\My Files\FileSkiff.exe");
        command_examples(&mut state, exe, 1234);
        assert_eq!(state["programPath"], r"C:\Tools\Commands\fileskiff.exe");
        assert_eq!(state["queryCommand"], "fileskiff --query active --json");
        assert_eq!(state["openCommand"], "fileskiff --open .");
        assert!(
            state["selectCommand"]
                .as_str()
                .unwrap()
                .ends_with(r#"notepad.exe""#)
        );
        assert!(
            state["previewCommand"]
                .as_str()
                .unwrap()
                .ends_with(r#"win.ini""#)
        );
        assert_eq!(state["shortCommands"], true);
        assert!(!state.to_string().contains("%path%"));
        state["pathEntry"]["shadowed"] = true.into();
        command_examples(&mut state, exe, 1234);
        assert_eq!(state["shortCommands"], false);
        assert_eq!(state["programPath"], r"C:\Tools\Commands\fileskiff.exe");
    }

    #[test]
    fn integration_examples_flag_unavailable_short_commands() {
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
            for key in [
                "openCommand",
                "selectCommand",
                "previewCommand",
                "queryCommand",
            ] {
                assert!(state[key].as_str().unwrap().starts_with("fileskiff --"));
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
    #[ignore = "Measures bulk path resolution using temporary files"]
    fn bulk_plan_timing() {
        use std::hint::black_box;
        use std::time::Instant;
        let tmp = tempfile::tempdir().unwrap();
        let files: Vec<_> = (0..1850)
            .map(|n| {
                let file = tmp
                    .path()
                    .join(format!("{n:05}-{}.txt", "清单格".repeat(35)));
                fs::write(&file, []).unwrap();
                file
            })
            .collect();
        let mut args = vec!["--select".to_owned()];
        args.extend(files.iter().map(|p| clean_path(p)));
        let mut probes = [const { Vec::new() }; 5];
        for round in 0..9 {
            for i in 0..5 {
                let n = (i + round) % 5;
                let input = args.clone();
                let start = Instant::now();
                match n {
                    0 => {
                        for p in &files {
                            black_box(fs::symlink_metadata(p).unwrap());
                        }
                    }
                    1 => {
                        for p in &files {
                            black_box(entry_path(p));
                        }
                    }
                    2 => {
                        for p in &input[1..] {
                            black_box(resolve(p).unwrap());
                        }
                    }
                    3 => {
                        for item in fs::read_dir(tmp.path()).unwrap() {
                            let item = item.unwrap();
                            black_box((
                                item.file_name(),
                                item.metadata().unwrap().file_attributes(),
                            ));
                        }
                    }
                    _ => {
                        let prepared = plan(input, Missing::Fail).unwrap();
                        assert!(prepared.launch.tabs[0].selection == args[1..]);
                        black_box(prepared);
                    }
                }
                probes[n].push(start.elapsed());
            }
        }
        for (kind, mut samples) in [
            "attributes",
            "entry names",
            "resolve",
            "one listing",
            "full plan",
        ]
        .into_iter()
        .zip(probes)
        {
            samples.sort_unstable();
            eprintln!("{kind}: median={:?}", samples[4]);
        }
    }

    #[test]
    fn large_selection_preserves_exact_order_hidden_entries_and_missing_policies() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
        let root = tempfile::tempdir().unwrap();
        let mut paths = vec![];
        for n in 0..90 {
            let f = root.path().join(format!("文件 🧭 {n:03}.txt"));
            if n == 43 {
                fs::create_dir(&f).unwrap()
            } else {
                fs::write(&f, b"test").unwrap()
            }
            if n == 56 {
                let wide: Vec<_> = f.as_os_str().encode_wide().chain([0]).collect();
                assert_ne!(
                    unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) },
                    0
                );
            }
            paths.push(clean_path(&f));
        }
        let missing = clean_path(&root.path().join("gone.txt"));
        let mut args = vec!["--select".to_owned()];
        args.extend_from_slice(&paths[..41]);
        args.push(missing.clone());
        args.push(paths[8].clone());
        args.extend_from_slice(&paths[41..]);
        let err = plan(args.clone(), Missing::Fail).unwrap_err();
        assert!(!err.message.is_empty());
        let skipped = plan(args.clone(), Missing::Skip).unwrap();
        assert_eq!(skipped.skipped, [missing]);
        assert_eq!(skipped.launch.tabs[0].selection, paths);
        assert_eq!(skipped.launch.tabs[0].hidden, [paths[56].clone()]);
        let parent = plan(args, Missing::Parent).unwrap();
        assert_eq!(parent.fallback.len(), 1);
        assert_eq!(parent.launch.tabs.len(), 1);
        assert_eq!(parent.launch.tabs[0].selection, paths);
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
