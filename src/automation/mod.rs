//! One-shot CLI clients, independent of the desktop renderer and optional
//! third-party protocol. Acknowledgements always belong to one request.
mod help;
mod present;
pub(crate) use present::Origin;
pub(crate) mod transport;
mod windows;
use crate::{
    launch::{self, Missing, Target},
    window_context,
};
pub(crate) use help::help_catalog;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
pub(crate) use transport::{Host, startup};
pub(crate) use windows::{
    close_windows, current_folder, current_selection, focused, open_folders, shown, summon,
    unregister,
};

pub(crate) const LIMIT: usize = 8 * 1024 * 1024;
const DEFAULT_TIMEOUT: u64 = 5000;
const VERSION: &str = env!("CARGO_PKG_VERSION");
type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug, Clone)]
pub(crate) struct Failure {
    code: &'static str,
    pub message: String,
    skipped: Vec<String>,
}
impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            skipped: vec![],
        }
    }
    pub fn with_skipped(mut self, paths: Vec<String>) -> Self {
        self.skipped = paths;
        self
    }
    pub fn io(error: io::Error, path: &Path) -> Self {
        let code = match error.kind() {
            io::ErrorKind::NotADirectory | io::ErrorKind::NotFound => "not_found",
            io::ErrorKind::PermissionDenied => "access_denied",
            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidFilename => "invalid_argument",
            _ => "launch_failed",
        };
        Self::new(code, format!("{}: {error}", path.display()))
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_argument", message)
    }
    fn timeout() -> Self {
        Self::new("timeout", "The command deadline expired.")
    }
    fn gone() -> Self {
        Self::new("window_not_found", "No matching FileSkiff window.")
    }
    fn denied() -> Self {
        Self::new(
            "access_denied",
            "Window or client does not match the current user, session, privilege level and executable.",
        )
    }
    fn busy() -> Self {
        Self::new("not_ready", "The requested window is not ready.")
    }
    fn failed(err: impl std::fmt::Display) -> Self {
        Self::new("launch_failed", err.to_string())
    }
    fn json(self, safe: bool) -> Value {
        json!({"ok":false,"error":self.code,"message":self.message,"safeToRetry":safe,"skipped":self.skipped})
    }
}
impl From<&str> for Failure {
    fn from(value: &str) -> Self {
        Self::invalid(value)
    }
}
impl From<String> for Failure {
    fn from(value: String) -> Self {
        Self::invalid(value)
    }
}
fn exit_code(code: &str) -> i32 {
    match code {
        "invalid_argument" => 2,
        "not_found" => 3,
        "access_denied" => 4,
        "not_ready" => 5,
        "window_not_found" => 6,
        "timeout" => 7,
        "launch_failed" => 8,
        "tab_not_found" => 9,
        "too_large" => 10,
        "tab_limit" => 11,
        "preview_failed" => 12,
        "busy" => 13,
        _ => 1,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Default,
    Reuse,
    NewTab,
    NewWindow,
}
#[derive(Debug, Default)]
struct Options {
    shell_action: Option<String>,
    mode: Mode,
    // Set only by our desktop, never by the CLI parser.
    from_desktop: bool,
    recycle_bin: bool,
    wait: bool,
    window: Option<isize>,
    tab: Option<String>,
    pane: Option<String>,
    mode_query: Option<String>,
    help_topic: Option<String>,
    activate: bool,
    background: bool,
    split: bool,
    missing: Missing,
    launch: Vec<String>,
    request_id: Option<String>,
    timeout: Option<u64>,
    paths: Option<String>,
    json: bool,
    quiet: bool,
}
fn hwnd(s: &str) -> Result<isize> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(v) => isize::from_str_radix(v, 16),
        None => s.parse(),
    }
    .ok()
    .filter(|h| *h > 0)
    .ok_or_else(|| Failure::invalid("Expected a positive decimal or hexadecimal HWND."))
}
fn once<T>(field: &mut Option<T>, value: T) -> Result<()> {
    if field.replace(value).is_some() {
        return Err(Failure::invalid("Duplicate option."));
    }
    Ok(())
}
fn id_valid(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
}
fn options(input: &[String]) -> Result<Options> {
    if let Some(index) = help_index(input) {
        let (flags, topic) = help::extract(input, index)?;
        let mut opt = parse_options(&flags)?;
        opt.help_topic = topic;
        return Ok(opt);
    }
    parse_options(input)
}
fn help_index(input: &[String]) -> Option<usize> {
    input
        .iter()
        .take_while(|s| s.as_str() != "--")
        .position(|s| help::is_help(s))
}

fn parse_options(input: &[String]) -> Result<Options> {
    let mut out = Options::default();
    let mut it = input.iter();
    let mut query_active = false;
    while let Some(value) = it.next() {
        if value == "--" {
            out.launch.push(value.clone());
            out.launch.extend(it.cloned());
            break;
        }
        let (name, inline) = match value.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (value.as_str(), None),
        };
        let mut arg = || -> Result<&str> {
            inline
                .or_else(|| it.next().map(String::as_str))
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(|| Failure::invalid(format!("Missing value for {name}")))
        };
        match name {
            "--archive" if inline.is_none() => {
                once(&mut out.shell_action, "browse".into())?;
                out.launch.push("--select".into());
            }
            "--shell-action" => {
                let op = arg()?;
                let target = match op {
                    "search" | "favorite" | "monitor" => "--open",
                    "browse" | "zip" | "7z" | "extract-here" | "extract-to" | "smart-extract"
                    | "shelf" | "transfer" | "rename" => "--select",
                    _ => return Err(Failure::invalid("Unknown Explorer action.")),
                };
                once(&mut out.shell_action, op.into())?;
                out.launch.push(target.into());
            }
            "--window" => once(&mut out.window, hwnd(arg()?)?)?,
            "--tab" => once(&mut out.tab, arg()?.into())?,
            "--pane" => once(&mut out.pane, arg()?.into())?,
            "--request-id" => once(&mut out.request_id, arg()?.into())?,
            "--paths-file" => {
                once(&mut out.paths, arg()?.into())?;
                out.launch.push("\0batch".into());
            }
            "--timeout-ms" => once(
                &mut out.timeout,
                arg()?
                    .parse::<u64>()
                    .ok()
                    .filter(|n| (1..=120_000).contains(n))
                    .ok_or_else(|| Failure::invalid("timeout-ms must be 1..120000"))?,
            )?,
            "--if-missing" if out.missing == Missing::Fail && arg()? == "parent" => {
                out.missing = Missing::Parent
            }
            "--skip-missing" if inline.is_none() && out.missing == Missing::Fail => {
                out.missing = Missing::Skip
            }
            "--wait-ready" if inline.is_none() => out.wait = true,
            "--no-dialog" if inline.is_none() => out.quiet = true,
            "--json" if inline.is_none() => out.json = true,
            "--background" if inline.is_none() => out.background = true,
            "--split" if inline.is_none() => out.split = true,
            "--activate" if inline.is_none() => out.activate = true,
            "--reuse" | "--new-tab" | "--new-window" if inline.is_none() => {
                if out.mode != Mode::Default {
                    return Err(Failure::invalid("Choose only one window mode."));
                }
                out.mode = match name {
                    "--reuse" => Mode::Reuse,
                    "--new-tab" => Mode::NewTab,
                    _ => Mode::NewWindow,
                };
            }
            "--query" => {
                let window = arg()?;
                query_active = window == "active";
                if !query_active {
                    once(&mut out.window, hwnd(window)?)?;
                }
                once(&mut out.mode_query, "--query".into())?;
            }
            "--list-windows" | "--active-window" | "--current-dir" | "--selection"
            | "--capabilities" | "--version" | "--help"
                if inline.is_none() =>
            {
                once(&mut out.mode_query, name.into())?
            }
            "--index-root" => {
                out.launch.push(name.into());
                out.launch.push(arg()?.into());
            }
            "--open" | "--select" | "--locate" | "--preview" | "--maximized" => {
                out.launch.push(value.clone())
            }
            _ if name.starts_with("--") => {
                return Err(Failure::invalid(format!(
                    "Unknown, incompatible or malformed option: {name}"
                )));
            }
            _ => out.launch.push(value.clone()),
        }
    }
    if out.request_id.as_deref().is_some_and(|s| !id_valid(s)) {
        return Err(Failure::invalid("Invalid request ID."));
    }
    if out.tab.as_deref().is_some_and(|s| !id_valid(s))
        || out
            .pane
            .as_deref()
            .is_some_and(|s| !matches!(s, "left" | "right"))
    {
        return Err(Failure::invalid("Invalid tab or pane."));
    }
    if out.shell_action.is_some() {
        if out.activate
            || out.split
            || out.background
            || out.missing != Missing::Fail
            || out.mode_query.is_some()
            || out
                .launch
                .iter()
                .filter(|s| {
                    matches!(
                        s.split('=').next().unwrap(),
                        "--open" | "--select" | "--preview" | "--locate"
                    )
                })
                .count()
                != 1
        {
            return Err(Failure::invalid("Use a single foreground Explorer action."));
        }
        if out.mode == Mode::Default {
            out.mode = Mode::Reuse;
        }
        out.wait = true;
    }
    if out.mode_query.is_some() {
        if (query_active && out.window.is_some())
            || out.tab.is_some()
            || out.pane.is_some()
            || out.mode != Mode::Default
            || out.activate
            || out.split
            || out.wait
            || out.background
            || out.missing != Missing::Fail
            || out.paths.is_some()
            || out
                .launch
                .chunks(2)
                .any(|a| a.len() != 2 || a[0] != "--index-root")
            || (out.window.is_some()
                && !matches!(
                    out.mode_query.as_deref(),
                    Some("--query" | "--selection" | "--current-dir")
                ))
        {
            return Err(Failure::invalid(
                "Query options cannot navigate or change a window.",
            ));
        }
        return Ok(out);
    }
    if (out.window.is_some() && out.mode == Mode::NewWindow)
        || ((out.tab.is_some() || out.pane.is_some() || out.activate)
            && (out.window.is_none()
                || matches!(out.mode, Mode::NewTab | Mode::NewWindow)
                || out.split))
        || (out.background
            && (out.activate
                || out
                    .launch
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case("--maximized"))))
    {
        return Err(Failure::invalid(
            "Incompatible window, tab or background options.",
        ));
    }
    if out.mode == Mode::Default {
        out.mode = if out.window.is_some() {
            Mode::Reuse
        } else {
            Mode::NewWindow
        };
    }
    Ok(out)
}
fn expand_batch(opts: &mut Options) -> Result<()> {
    let Some(path) = opts.paths.take() else {
        return Ok(());
    };
    let mut data = Vec::new();
    let src: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin())
    } else {
        let p = Path::new(&path);
        if !p.is_file() {
            return Err(Failure::io(
                std::fs::metadata(p)
                    .err()
                    .unwrap_or_else(|| io::ErrorKind::InvalidInput.into()),
                p,
            ));
        }
        Box::new(std::fs::File::open(p).map_err(|e| Failure::io(e, p))?)
    };
    src.take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(Failure::failed)?;
    if data.len() > LIMIT {
        return Err(Failure::new("too_large", "Manifest exceeds 8 MiB."));
    }
    let mut batch: Vec<String> =
        serde_json::from_slice(data.strip_prefix(&[239, 187, 191]).unwrap_or(&data))
            .map_err(|_| Failure::invalid("Expected a UTF-8 JSON array of paths."))?;
    if batch.is_empty() || batch.len() > 20_000 {
        return Err(Failure::invalid("Expected 1..20000 paths."));
    }
    for item in &mut batch {
        if item.starts_with('-') {
            item.insert_str(0, r".\")
        }
        if item.starts_with('/') {
            *item = item.replace('/', r"\")
        }
        if item.contains('\0') || item.trim().is_empty() {
            return Err(Failure::invalid("Invalid manifest path."));
        }
    }
    let index = opts.launch.iter().position(|s| s == "\0batch").unwrap();
    opts.launch.splice(index..=index, batch);
    Ok(())
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Incoming {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_action: Option<String>,
    pub token: String,
    pub request_id: String,
    pub targets: Vec<Target>,
    pub roots: Vec<String>,
    pub tab: Option<String>,
    pub pane: Option<String>,
    pub new_tab: bool,
    pub split: bool,
    pub background: bool,
    pub maximized: bool,
    pub wait: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_desktop: bool,
    #[serde(default)]
    pub recycle_bin: bool,
}
pub(crate) fn unique() -> String {
    {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("Windows random source");
        format!("{:032x}", u128::from_ne_bytes(bytes))
    }
}

impl Incoming {
    pub(super) fn valid_shell_action(&self) -> bool {
        let Some(op) = self.shell_action.as_deref() else {
            return true;
        };
        let [target] = self.targets.as_slice() else {
            return false;
        };
        if self.background
            || self.recycle_bin
            || self.from_desktop
            || self.split
            || target.preview
            || !self.wait
        {
            return false;
        }
        let selected = &target.selection;
        match op {
            "search" | "favorite" | "monitor" => selected.is_empty(),
            "browse" | "extract-here" | "extract-to" | "smart-extract" => {
                selected.len() == 1 && crate::archive::Format::of(Path::new(&selected[0])).is_some()
            }
            "shelf" | "zip" | "7z" | "rename" => !selected.is_empty(),
            "transfer" => (1..=128).contains(&selected.len()),
            _ => false,
        }
    }
}

// Arbitration with the deadline thread. Once a potentially visible operation
// wins this CAS, a lost reply cannot authorize another application to retry.
pub(super) struct Budget {
    start: Instant,
    limit: Duration,
    state: AtomicU8,
}
impl Budget {
    fn remaining(&self) -> Result<Duration> {
        self.limit
            .checked_sub(self.start.elapsed())
            .filter(|d| !d.is_zero())
            .ok_or_else(Failure::timeout)
    }
    fn commit(&self) -> Result<()> {
        self.remaining()?;
        self.state
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| ())
            .map_err(|_| Failure::timeout())
    }
    fn cancel(&self) -> bool {
        self.state
            .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    fn uncommitted(&self) -> bool {
        self.state.load(Ordering::SeqCst) != 1
    }
}
fn perform(mut opt: Options, id: String, budget: &Budget) -> Result<Value> {
    if let Some(op) = opt.mode_query.as_deref() {
        let roots = launch::parse(opt.launch)?.roots;
        return match op {
            "--version" | "--capabilities" => Ok(json!({
                "ok":true,"version":VERSION,"apiVersion":1,
                "executable":std::env::current_exe().map_err(Failure::failed)?,
                "commands":["open","select","preview","archive","query","list-windows","active-window",
                    "current-dir","selection","activate","capabilities","help","version",
                    "pick-file","pick-folder","save-file","gpui"],
                "nativeWindow":{"trial":false,"default":true,"firstArgument":"--gpui","maxTargets":24,
                    "options":["open","select","preview","maximized","split","mappings"]},
                "options":["wait-ready","timeout-ms","request-id","json","no-dialog","reuse",
                    "new-tab","new-window","window","tab","pane","background","skip-missing",
                    "if-missing","split","paths-file","index-root","maximized",
                    "initial-dir","multiple","filter","source","name","close-on-stdin-eof"],
                "picker":{"sources":["shelf","search","recent","favorites","tabs","downloads"],
                    "cancelExitCode":1,"maxPaths":20000,"returnsPathsOnly":true},
                "limits":{"tabs":24,"paths":20000,"timeoutMs":120000,
                    "manifestBytes":LIMIT,"snapshotBytes":window_context::LIMIT}
            })),
            "--help" => {
                if !roots.is_empty() {
                    select_help_language(&roots);
                }
                help::response(opt.help_topic.as_deref())
            }
            _ => windows::query(op, opt.window, &roots, opt.json),
        };
    }
    if opt.missing != Missing::Fail
        && opt
            .launch
            .iter()
            .take_while(|a| *a != "--")
            .any(|s| s == "--preview" || s.starts_with("--preview="))
    {
        return Err(Failure::invalid("Quick Look requires one existing path."));
    }
    expand_batch(&mut opt)?;
    let no_targets = opt
        .launch
        .chunks(2)
        .all(|a| a.len() == 2 && a[0] == "--index-root");
    if opt.activate && !no_targets {
        return Err(Failure::invalid("--activate takes no paths."));
    }
    if no_targets && !opt.activate && opt.tab.is_none() && opt.pane.is_none() {
        return Err(Failure::invalid("A path is required."));
    }
    let plan = launch::plan(opt.launch, opt.missing)?;
    let mut launch = plan.launch;
    if no_targets {
        // A standalone index root normally supplies the first folder. Here it only
        // scopes the command, never navigate away from the tab being activated.
        if opt.background || opt.missing != Missing::Fail {
            return Err(Failure::invalid(
                "Tab activation cannot run in the background or skip paths.",
            ));
        }
        launch.tabs.clear();
    }
    if opt.background && launch.tabs.iter().any(|t| t.preview) {
        return Err(Failure::invalid(
            "Quick Look requires foreground navigation.",
        ));
    }
    if (opt.tab.is_some() || opt.pane.is_some()) && launch.tabs.len() > 1 {
        return Err(Failure::invalid("A tab target accepts only one folder."));
    }
    if opt.split && launch.tabs.len() != 2 {
        return Err(Failure::invalid(
            "--split requires two distinct directories.",
        ));
    }
    // Probe directory enumeration once per group. Attribute queries alone
    // can succeed even when the DACL denies FILE_LIST_DIRECTORY.
    for target in &launch.tabs {
        let dir = Path::new(&target.folder);
        std::fs::read_dir(dir).map_err(|e| Failure::io(e, dir))?;
    }
    let msg = Incoming {
        shell_action: opt.shell_action,
        token: unique(),
        request_id: id,
        targets: std::mem::take(&mut launch.tabs),
        roots: launch.roots,
        tab: opt.tab,
        pane: opt.pane,
        new_tab: opt.mode == Mode::NewTab,
        split: opt.split,
        background: opt.background,
        maximized: launch.maximized,
        wait: opt.wait,
        from_desktop: opt.from_desktop,
        recycle_bin: opt.recycle_bin,
    };
    if !msg.valid_shell_action() {
        return Err(Failure::invalid(
            "This action requires a supported selection in one folder.",
        ));
    }
    if serde_json::to_vec(&msg).map_err(Failure::failed)?.len() > LIMIT {
        return Err(Failure::new("too_large", "Resolved request exceeds 8 MiB."));
    }
    let mut result = transport::send(msg, opt.window, opt.mode, opt.json, budget)?;
    result["partial"] = json!(!plan.skipped.is_empty() || !plan.fallback.is_empty());
    result["skipped"] = json!(plan.skipped);
    result["fallback"] = json!(plan.fallback);
    Ok(result)
}
// The desktop already runs in a trusted FileSkiff process. Route on its
// file-operation worker, without starting a second, short-lived CLI process.
// Keep the CLI's path validation, scope checks, reuse mutex and IPC.
pub(crate) fn open_from_desktop(
    path: &str,
    select: bool,
    roots: &[String],
) -> std::result::Result<(), String> {
    let origin = Origin::capture();
    let mut options = Options {
        wait: true,
        from_desktop: true,
        mode: Mode::Reuse,
        ..Default::default()
    };
    options
        .launch
        .push(if select { "--select" } else { "--open" }.into());
    options.launch.push(path.to_owned());
    for root in roots {
        options.launch.extend(["--index-root".into(), root.clone()]);
    }
    let start = Instant::now();
    let limit = Duration::from_millis(DEFAULT_TIMEOUT);
    let reply = invoke_bounded(Ok(options), unique(), start, limit);
    if reply["ok"] == true {
        origin.finish(&reply, roots, start + limit);
        return Ok(());
    }
    Err(reply["message"]
        .as_str()
        .unwrap_or_else(|| crate::i18n::t("找不到文件夹。", "Folder not found."))
        .to_owned())
}

pub(crate) fn trusted_host_parent() -> bool {
    trusted_host_pid().is_some()
}

pub(crate) fn trusted_host_pid() -> Option<u32> {
    use windows_sys::Win32::System::{
        Console::{GetStdHandle, STD_INPUT_HANDLE},
        Pipes::GetNamedPipeServerProcessId,
    };
    let mut id = 0;
    unsafe {
        GetNamedPipeServerProcessId(GetStdHandle(STD_INPUT_HANDLE), &mut id) != 0
            && id != std::process::id()
            && window_context::peer(id)
    }
    .then_some(id)
}

fn select_help_language(roots: &[String]) {
    let mut storage = crate::get_profile().join("Rust");
    if !roots.is_empty() {
        storage = storage.join("Scopes").join(crate::scope_key(roots));
    }
    let language =
        crate::preferences::saved_language(&storage).unwrap_or(crate::i18n::FOLLOW_SYSTEM);
    crate::i18n::select(language);
}

pub(crate) fn handles(args: &[String]) -> bool {
    args.iter().take_while(|a| a.as_str() != "--").any(|s| {
        matches!(
            s.split('=').next().unwrap(),
            "--cli"
                | "--archive"
                | "--shell-action"
                | "--help"
                | "-h"
                | "/?"
                | "--query"
                | "--json"
                | "--no-dialog"
                | "--wait-ready"
                | "--request-id"
                | "--timeout-ms"
                | "--reuse"
                | "--window"
                | "--new-tab"
                | "--list-windows"
                | "--active-window"
                | "--current-dir"
                | "--selection"
                | "--activate"
                | "--tab"
                | "--pane"
                | "--background"
                | "--split"
                | "--skip-missing"
                | "--if-missing"
                | "--paths-file"
                | "--capabilities"
        )
    })
}
fn invoke_bounded(parsed: Result<Options>, id: String, start: Instant, limit: Duration) -> Value {
    let budget = Arc::new(Budget {
        start,
        limit,
        state: AtomicU8::new(0),
    });
    let (tx, rx) = mpsc::sync_channel(1);
    let run_budget = budget.clone();
    let worker_id = id.clone();
    let _ = std::thread::Builder::new()
        .name("fileskiff-cli".into())
        .spawn(move || {
            let result = parsed.and_then(|opts| perform(opts, worker_id, &run_budget));
            let _ = tx.send(result);
        });
    let mut body = match rx.recv_timeout(budget.remaining().unwrap_or_default()) {
        Ok(Ok(reply)) => reply,
        Ok(Err(error)) => error.json(budget.uncommitted()),
        Err(mpsc::RecvTimeoutError::Timeout) => Failure::timeout().json(budget.cancel()),
        Err(_) => {
            Failure::failed("Command processor ended unexpectedly.").json(budget.uncommitted())
        }
    };
    body["requestId"] = json!(id);
    body
}

fn can_open_separately(reply: &Value) -> bool {
    reply["ok"] == false
        && reply["safeToRetry"] == true
        && matches!(
            reply["error"].as_str(),
            Some("busy" | "tab_limit" | "window_not_found" | "not_ready")
        )
}

// The Shell hands us an ordinary directory and optionally some selected
// children. Keep a valid directory target when the last download disappears.
// Do not automatically retry a caller's explicit CLI or HWND request.
pub(crate) fn open_from_shell(folder: String, items: Vec<String>, origin: Origin) -> i32 {
    let start = Instant::now();
    let limit = Duration::from_millis(DEFAULT_TIMEOUT);
    let mut launch = vec!["--open".to_string(), folder];
    let missing = if items.is_empty() {
        Missing::Fail
    } else {
        launch.push("--select".into());
        launch.extend(items);
        Missing::Skip
    };
    let attempt = |mode, paths| {
        invoke_bounded(
            Ok(Options {
                mode,
                launch: paths,
                missing,
                wait: true,
                quiet: true,
                ..Default::default()
            }),
            unique(),
            start,
            limit,
        )
    };
    let mut reply = attempt(Mode::Reuse, launch.clone());
    // New budget state, same deadline. The first host positively rejected
    // this request before touching the document, tab or pending operation.
    if can_open_separately(&reply) && start.elapsed() < limit {
        reply = attempt(Mode::NewWindow, launch);
    }
    if reply["ok"] == true {
        origin.finish(&reply, &[], start + limit);
        return 0;
    }
    let code = reply["error"].as_str().unwrap_or("launch_failed");
    launch::print_message(reply["message"].as_str().unwrap_or(code), true);
    exit_code(code)
}
pub(crate) fn run(mut args: Vec<String>) -> i32 {
    let start = Instant::now();
    if args.first().is_some_and(|s| s == "--cli") {
        args.remove(0);
    }
    let machine = args
        .iter()
        .take_while(|a| a.as_str() != "--")
        .any(|s| s == "--json");
    let wants_help = help_index(&args).is_some();
    let shell = args
        .iter()
        .any(|s| matches!(s.as_str(), "--archive" | "--shell-action"));
    if wants_help || shell {
        select_help_language(&[]);
    }
    let read = !wants_help
        && args.iter().any(|s| {
            matches!(
                s.split_once('=').map_or(s.as_str(), |(k, _)| k),
                "--query"
                    | "--list-windows"
                    | "--current-dir"
                    | "--selection"
                    | "--active-window"
                    | "--capabilities"
            )
        });
    let parsed = options(&args);
    let quiet = parsed.as_ref().is_ok_and(|opts| opts.quiet);
    let id = parsed
        .as_ref()
        .ok()
        .and_then(|o| o.request_id.clone())
        .or_else(|| {
            args.iter()
                .take_while(|s| *s != "--")
                .enumerate()
                .find_map(|(i, s)| {
                    let id = if s == "--request-id" {
                        args.get(i + 1)?.as_str()
                    } else {
                        s.strip_prefix("--request-id=")?
                    };
                    id_valid(id).then(|| id.to_string())
                })
        })
        .unwrap_or_else(unique);
    let ms = parsed
        .as_ref()
        .ok()
        .and_then(|o| o.timeout)
        .unwrap_or(DEFAULT_TIMEOUT);
    let body = invoke_bounded(parsed, id, start, Duration::from_millis(ms));
    let code = if body["ok"] == true {
        0
    } else {
        exit_code(body["error"].as_str().unwrap_or_default())
    };
    if machine || read {
        let _ = writeln!(io::stdout().lock(), "{body}");
    } else if let Some(message) = body["help"].as_str() {
        launch::print_message(message, !quiet);
    } else if code == 0 && body.get("version").is_some() {
        println!("FileSkiff {VERSION}");
    } else if code != 0 && shell && !quiet && !args.iter().any(|s| s == "--no-dialog") {
        launch::print_message(body["message"].as_str().unwrap_or("FileSkiff"), true);
    } else if code != 0 {
        eprintln!(
            "FileSkiff: {}",
            body["message"].as_str().unwrap_or("Command failed.")
        );
    }
    if !machine && code != 0 && args.first().map(String::as_str) == Some("--query") {
        1
    } else {
        code
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_opens_separately_only_after_an_explicit_safe_refusal() {
        for code in ["busy", "tab_limit", "window_not_found", "not_ready"] {
            assert!(can_open_separately(
                &json!({"ok":false,"error":code,"safeToRetry":true})
            ));
            assert!(!can_open_separately(&json!({"ok":false,"error":code})));
            assert!(!can_open_separately(
                &json!({"ok":false,"error":code,"safeToRetry":false})
            ));
        }
        for code in ["timeout", "launch_failed", "access_denied", "not_found"] {
            assert!(!can_open_separately(
                &json!({"ok":false,"error":code,"safeToRetry":true})
            ));
        }
        assert!(!can_open_separately(&json!({"ok":true,"foreground":false})));
    }

    #[test]
    fn archive_request_routes_to_one_foreground_panel() {
        let o = parse("--archive a.zip --json").unwrap();
        assert_eq!(o.launch, ["--select", "a.zip"]);
        assert_eq!(o.shell_action.as_deref(), Some("browse"));
        assert!(o.wait && o.mode == Mode::Reuse);
        for cmd in [
            "--archive a.zip --background",
            "--archive a.zip --open B",
            "--shell-action unknown x",
            "--archive a.zip --archive b.zip",
        ] {
            assert!(parse(cmd).is_err(), "{cmd}");
        }
    }
    fn parse(argv: &str) -> Result<Options> {
        options(
            &argv
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    }
    #[test]
    fn routing_and_validation() {
        let p=parse("--select x --reuse --window 0x2A --wait-ready --request-id app.1:a --timeout-ms=5000 --json --no-dialog").unwrap();
        assert_eq!(p.window, Some(42));
        assert_eq!(p.launch, ["--select", "x"]);
        assert_eq!(p.mode, Mode::Reuse);
        assert!(p.wait && p.json && p.quiet);
        assert_eq!(parse("--open x").unwrap().mode, Mode::NewWindow);
        for s in [
            "--window 2 --new-window",
            "--window 1 --window 2",
            "--window 1 --query active",
            "--new-tab --reuse",
            "--new-tab --tab tab1 --window 2",
            "--activate --background --window 1",
            "--skip-missing --if-missing parent",
            "--timeout-ms 0",
            "--timeout-ms 120001",
            "--list-windows --open x",
            "--query 1 --select x",
            "--query 0",
            "--query -1",
            "--request-id bad/id",
            "--split --tab t --window 1",
            "--window 1 --pane bottom",
        ] {
            assert_eq!(parse(s).unwrap_err().code, "invalid_argument", "{s}");
        }
    }
    #[test]
    fn cancellation_and_dispatch_are_exclusive() {
        let budget = || Budget {
            start: Instant::now(),
            limit: Duration::from_secs(1),
            state: AtomicU8::new(0),
        };
        let early = budget();
        assert!(early.cancel());
        assert_eq!(early.commit().unwrap_err().code, "timeout");
        let late = budget();
        late.commit().unwrap();
        assert!(!late.cancel() && !late.uncommitted());
    }
    #[test]
    fn batch_keeps_paths_literal() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"\xef\xbb\xbf[\"--new-window\",\"/select,x\"]").unwrap();
        let mut p = options(&[
            "--select".into(),
            "--paths-file".into(),
            file.path().display().to_string(),
        ])
        .unwrap();
        expand_batch(&mut p).unwrap();
        assert_eq!(p.launch, [r"--select", r".\--new-window", r"\select,x"]);
    }
}
