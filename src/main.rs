#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod automation;
mod background;
mod batch_rename;
mod copy_log;
mod desktop_canvas;
mod desktop_data;
mod desktop_host;
mod desktop_look;
mod desktop_surface;
mod enhanced;
mod explorer_pins;
mod file_manager;
mod files;
mod i18n;
mod index;
mod infotip;
mod integration_cleanup;
mod lan;
mod launch;
mod lock_info;
mod module_status;
mod monitor;
mod native_picker;
mod packages;
mod path_entry;
mod picker;
mod preferences;
mod preview_meta;
mod previews;
mod profile_cleanup;
mod quicker;
mod recent;
mod reveal;
mod shelf;
mod shell_menu;
mod startup;
mod taskbar_shell;
mod thumbnails;
mod uninstall;
mod update;
mod user_registry;
mod weather;
mod widget_shortcut;
mod window_context;

use base64::Engine;
use files::Place;
use i18n::t;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

fn text<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.contains('\0'))
        .ok_or_else(|| i18n::fmt!("缺少参数 {key}。", "Missing parameter: {key}."; key))
}

fn flag(a: &Value, key: &str) -> bool {
    a.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn number(a: &Value, key: &str, default: u64) -> u64 {
    a.get(key).and_then(Value::as_u64).unwrap_or(default)
}

fn strings(a: &Value, key: &str) -> Result<Vec<String>, String> {
    let values = a
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| i18n::fmt!("缺少参数 {key}。", "Missing parameter: {key}."; key))?;
    if values.len() > 20_000 {
        return Err(t(
            "操作超过 20,000 个项目。",
            "This operation exceeds 20,000 items.",
        )
        .into());
    }
    values
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| t("项目路径无效。", "Invalid item path.").into())
        })
        .collect()
}

fn get_profile() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("QingyuExplorer")
}

fn scope_key(scopes: &[String]) -> String {
    let mut all: Vec<String> = scopes.iter().map(|s| s.to_uppercase()).collect();
    all.sort();
    all.dedup();
    Sha256::digest(all.join("\n"))
        .iter()
        .take(12)
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn import_favorites(locations: &[Place], scopes: &[String]) -> Vec<Value> {
    let profile = get_profile();
    let root = if scopes.is_empty() {
        profile
    } else {
        profile.join("Index").join("Scopes").join(scope_key(scopes))
    };
    let make = |p: &Place| json!({"name":p.name,"path":p.path,"kind":p.kind});
    let Ok(data) = fs::read_to_string(root.join("Favorites").join("places.v2")) else {
        return locations
            .iter()
            .filter(|p| matches!(p.kind, "desktop" | "downloads" | "documents" | "pictures"))
            .map(make)
            .collect();
    };
    let mut result = Vec::new();
    for line in data.lines().skip(1).take(500) {
        if let Some(place) = line.strip_prefix("known\t") {
            if let Some(location) = locations
                .iter()
                .find(|p| p.kind == place || (place == "user-profile" && p.kind == "home"))
            {
                result.push(make(location));
            }
        } else if let Some(path) = line
            .strip_prefix("path\t")
            .or_else(|| line.strip_prefix("legacy\t"))
        {
            let decoded = path
                .strip_prefix("!utf16:")
                .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                .and_then(|bytes| {
                    String::from_utf16(
                        &bytes
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect::<Vec<_>>(),
                    )
                    .ok()
                });
            let path = decoded.as_deref().unwrap_or(path);
            if Path::new(path).is_absolute() {
                let name = Path::new(path)
                    .file_name()
                    .and_then(OsStr::to_str)
                    .unwrap_or(path);
                result.push(json!({"name":name,"path":path,"kind":"folder"}));
            }
        }
    }
    result
}

fn response(id: u64, result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => json!({"id":id,"data":value}),
        Err(error) => json!({"id":id,"error":error}),
    }
}

fn main() {
    i18n::select(i18n::FOLLOW_SYSTEM);
    let mut arguments = std::env::args().skip(1);
    let command = arguments.next();
    if matches!(
        command.as_deref(),
        Some("--fileskiff-folder-install" | "--fileskiff-folder-remove")
    ) {
        if arguments.len() != 0 {
            std::process::exit(2)
        }
        let install = command.as_deref() == Some("--fileskiff-folder-install");
        if let Err(code) = shell_menu::admin::elevated(install) {
            std::process::exit(code)
        }
        return;
    }
    if command.as_deref() == Some("--fileskiff-folder-com") {
        if arguments.len() != 1
            || !arguments
                .next()
                .is_some_and(|a| a.eq_ignore_ascii_case("-Embedding"))
        {
            std::process::exit(2);
        }
        if shell_menu::admin::serve().is_err() {
            std::process::exit(1)
        }
        return;
    }
    if command.as_deref() == Some("--folder-handler")
        || (command.as_deref() == Some("--cli")
            && std::env::args().nth(2).as_deref() == Some("--folder-handler"))
    {
        if command.as_deref() == Some("--cli") {
            arguments.next();
        }
        let result = match arguments.next().filter(|_| arguments.len() == 0).as_deref() {
            Some("status") => shell_menu::direct::status(),
            Some("enable") => shell_menu::admin::set_integrated(true, 0),
            Some("disable") => shell_menu::admin::set_integrated(false, 0),
            Some("admin-status") => shell_menu::admin::status(),

            _ => {
                eprintln!("fileskiff --folder-handler status|enable|disable|admin-status");
                std::process::exit(2)
            }
        };
        match result {
            Ok(value) => {
                println!("{value}");
                return;
            }
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1)
            }
        }
    }
    if command.as_deref() == Some("--fileskiff-browse")
        || (command.as_deref() == Some("--cli")
            && std::env::args().nth(2).as_deref() == Some("--fileskiff-browse"))
    {
        if command.as_deref() == Some("--cli") {
            arguments.next();
        }
        let Some(path) = arguments.next().filter(|_| arguments.len() == 0) else {
            std::process::exit(2)
        };
        std::process::exit(reveal::run(&path));
    }
    if command.as_deref() == Some("--fileskiff-selection") {
        i18n::select(
            preferences::saved_language(&get_profile().join("Rust")).unwrap_or(i18n::FOLLOW_SYSTEM),
        );
        if let Err(e) = shell_menu::selection::run(arguments.collect()) {
            launch::print_message(&e, true);
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--index-service-status") && arguments.len() == 0 {
        match enhanced::status() {
            Ok(status) => println!("{}", status),
            Err(error) => {
                println!("{}", json!({"error":error}));
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(action @ ("--fileskiff-index-install" | "--fileskiff-index-remove")) =
        command.as_deref()
    {
        if arguments.next().is_some() {
            std::process::exit(2);
        }
        if let Err(e) = enhanced::elevated(action == "--fileskiff-index-install") {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    if background::try_open_grouped() {
        return;
    }
    if matches!(command.as_deref(), Some("--standby" | "--desktop-surface")) {
        let _ = taskbar_shell::set_process_id();
    }
    let verb = command.as_deref() == Some("--restore-desktop");
    let from_cli = command.as_deref() == Some("--cli")
        && std::env::args().nth(2).as_deref() == Some("--restore-desktop");
    if verb || from_cli {
        if arguments.count() != usize::from(from_cli) {
            eprintln!("--restore-desktop takes no arguments");
            std::process::exit(2);
        }
        if let Err(e) = background::restore_desktop() {
            if from_cli {
                eprintln!("{e}");
            } else {
                launch::print_message(&e, true);
            }
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--picker-worker") {
        if arguments.next().is_some() || native_picker::serve_picker().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--native-media-worker") {
        if native_picker::media::serve().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--desktop-text") {
        if native_picker::desktop_prompt::run().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if matches!(
        command.as_deref(),
        Some("--desktop-peek" | "--desktop-look")
    ) {
        if native_picker::desktop_peek::run(arguments.collect()).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--desktop-surface") {
        if let Err(error) = desktop_surface::run(arguments.collect()) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--standby") {
        if background::standby(arguments.collect()).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if matches!(command.as_deref(), Some("--quicker-fm" | "--fm-launch")) {
        if file_manager::run(command.as_deref().unwrap(), arguments.collect()).is_err() {
            eprintln!("FileSkiff could not process the file manager request.");
            std::process::exit(1);
        }
        return;
    }
    // Previously installed fixed commands prepend --cli to a new switch.
    // Detach the native window so the calling terminal never waits for it.
    if command.as_deref() == Some("--cli") && std::env::args().nth(2).as_deref() == Some("--gpui") {
        use std::process::{Command, Stdio};
        // A launcher from an earlier release passes inheritable handles.
        // Replacing stdin/stdout/stderr alone does not clear their old flags.
        picker::prevent_inheritance();
        if std::env::current_exe()
            .and_then(|exe| {
                Command::new(exe)
                    .args(arguments)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
            .is_err()
        {
            std::process::exit(8);
        }
        return;
    }
    if command.as_deref() == Some("--gpui") {
        if let Err(error) = native_picker::launch_browser(arguments) {
            launch::print_message(&error, true);
            std::process::exit(1);
        }
        return;
    }
    let mut picking = None;
    if !matches!(
        command.as_deref(),
        Some(
            "--preview-worker"
                | "--index-worker"
                | "--quicker-sha256"
                | "--cli-host"
                | "--desktop-look"
                | "--monitor-panel"
        )
    ) {
        let cli_args = std::env::args().skip(1).collect::<Vec<_>>();
        picking = picker::parse(&cli_args)
            .unwrap_or_else(|message| picker::fail("invalid_argument", &message));
        if picking.is_none() && automation::handles(&cli_args) {
            std::process::exit(automation::run(cli_args));
        }
    }
    if command.as_deref() == Some("--version") {
        launch::print_message(concat!("FileSkiff ", env!("CARGO_PKG_VERSION")), true);
        return;
    }
    if command.as_deref() == Some("--preview-worker") {
        if previews::worker::serve().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--index-worker") {
        if let Err(error) = index::serve(arguments) {
            println!("{}", json!({"error":error}));
            std::process::exit(1);
        }
        return;
    }
    if let Some(picker) = &picking {
        if let Err(err) = native_picker::run(picker.launch(), Some(picker.clone())) {
            picker::fail("launch_failed", &err);
        }
        picker::return_native();
    }
    let result = if command.as_deref() == Some("--uninstall") && arguments.next().is_none() {
        uninstall::run()
    } else {
        desktop()
    };
    if let Err(error) = result {
        if picking.is_some() {
            picker::fail("launch_failed", &error);
        }
        if matches!(command.as_deref(), Some("--cli-host" | "--desktop-look")) {
            std::process::exit(8)
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(h: isize, text: *const u16, title: *const u16, flags: u32) -> i32;
        }
        let welcome: Vec<u16> = OsStr::new(t("青屿文件管理器", "FileSkiff"))
            .encode_wide()
            .chain(Some(0))
            .collect();
        let details: Vec<u16> = OsStr::new(&error).encode_wide().chain(Some(0)).collect();
        unsafe {
            MessageBoxW(0, details.as_ptr(), welcome.as_ptr(), 0x10);
        }
        std::process::exit(1);
    }
}

fn index_database(scopes: &[String]) -> PathBuf {
    let mut root = get_profile().join("Rust").join("Index");
    if !scopes.is_empty() {
        root = root.join("Scopes").join(scope_key(scopes));
    }
    root.join("files.db")
}

pub fn clean_path(path: &Path) -> String {
    let name = path.to_string_lossy();
    if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned()
}

fn desktop() -> Result<(), String> {
    let mut args = std::env::args().skip(1).peekable();
    let monitor = args.next_if(|a| a == "--monitor-panel").is_some();
    let managed = args
        .next_if(|a| a == "--quicker-sha256")
        .and_then(|_| args.next())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let incoming = if args.next_if(|a| a == "--cli-host").is_some() {
        Some(automation::startup().map_err(|err| err.message)?)
    } else {
        None
    };
    let launch = if let Some(req) = &incoming {
        launch::Launch {
            tabs: req.targets.clone(),
            roots: req.roots.clone(),
            maximized: req.maximized,
        }
    } else {
        let rest = args.collect::<Vec<_>>();
        let mut parsed = launch::parse(rest.iter().cloned())?;
        // An index root selects a profile, not a request to replace its tabs.
        let mut switches = rest.iter();
        let mut bare = true;
        while let Some(a) = switches.next() {
            match a.as_str() {
                "--index-root" => {
                    switches.next();
                }
                "--maximized" => {}
                _ => {
                    bare = false;
                    break;
                }
            }
        }
        if bare && !parsed.roots.is_empty() {
            parsed.tabs.clear();
        }
        parsed
    };
    native_picker::workspace(launch, incoming, managed, monitor)
}
