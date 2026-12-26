//! Explicit, interactive maintenance only. No shell verb or IPC can supply a
//! target path. The wizard runs without loading a file pane, WebView or index.
use crate::{
    files,
    i18n::{self, t},
    integration_cleanup, packages, profile_cleanup,
};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    },
    System::{SystemInformation::GetSystemDirectoryW, Threading::CreateEventW},
    UI::{Controls::*, WindowsAndMessaging::*},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(crate) fn confirm_close(hwnd: isize) -> bool {
    let msg = wide(t(
        "仍有任务在运行，关闭可能中断文件操作。确定关闭？",
        "Tasks are running. Closing may interrupt file operations. Close anyway?",
    ));
    unsafe {
        MessageBoxW(
            hwnd as _,
            msg.as_ptr(),
            wide("FileSkiff").as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        ) == IDYES
    }
}
fn busy() -> String {
    t(
        "请先关闭其他青屿窗口，再重试。",
        "Close other FileSkiff windows and retry.",
    )
    .into()
}

// Separate per-user events let normal windows coexist. An exclusive wizard
// declines to run while any window still owns the shared event.
pub(crate) struct Guard(HANDLE);
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Guard {
    fn create(name: &str) -> Result<(Self, bool), String> {
        let root = files::local_app_data().ok_or_else(busy)?;
        let id = format!("{:x}", Sha256::digest(root.to_string_lossy().as_bytes()));
        let tag = wide(&format!("Local\\FileSkiff-{name}-{}", &id[..24]));
        let h = unsafe { CreateEventW(ptr::null(), 1, 0, tag.as_ptr()) };
        if h.is_null() {
            return Err(busy());
        }
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        Ok((Self(h), exists))
    }

    pub(crate) fn desktop() -> Result<Self, String> {
        let (active, _) = Self::create("desktop")?;
        if Self::create("uninstall")?.1 {
            return Err(busy());
        }
        Ok(active)
    }

    fn maintenance() -> Result<Self, String> {
        let (guard, exists) = Self::create("uninstall")?;
        if exists {
            return Err(busy());
        }
        let wait = Instant::now();
        while Self::create("desktop")?.1 {
            if wait.elapsed() > Duration::from_secs(5) {
                return Err(busy());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(guard)
    }
}

pub(crate) fn open() -> Result<(), String> {
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(path)
        .arg("--uninstall")
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn dialog(
    title: &str,
    body: &str,
    more: &str,
    options: &[&str],
    checkbox: Option<&str>,
) -> Result<(i32, bool), String> {
    let heading = wide(title);
    let body = wide(body);
    let details = wide(more);
    let app = wide("FileSkiff");
    let check = checkbox.map(wide);
    let labels: Vec<_> = options.iter().map(|v| wide(v)).collect();
    let buttons: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| TASKDIALOG_BUTTON {
            nButtonID: 100 + i as i32,
            pszButtonText: label.as_ptr(),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: app.as_ptr(),
        pszMainInstruction: heading.as_ptr(),
        pszContent: body.as_ptr(),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDCANCEL,
        pszVerificationText: check.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
        pszExpandedInformation: if more.is_empty() {
            ptr::null()
        } else {
            details.as_ptr()
        },
        cxWidth: 310,
        ..Default::default()
    };
    let (mut clicked, mut checked) = (0, 0);
    let hr = unsafe { TaskDialogIndirect(&config, &mut clicked, ptr::null_mut(), &mut checked) };
    if hr < 0 {
        return Err(format!("TaskDialog {hr:08X}"));
    }
    Ok((clicked, checked != 0))
}

fn refusal() -> String {
    t(
        "无法确认程序身份或启动系统清理组件，已停止卸载。",
        "Cannot verify the app or start Windows cleanup. Uninstall stopped.",
    )
    .into()
}

// Windows cannot recycle a mapped image. The inbox Windows PowerShell process
// receives the parent PID and digest over a pipe. It never accepts a pathname.
// Failure to verify the image aborts before settings or integrations change.
struct Recycle(Child);
impl Recycle {
    fn prepare(exe: &Path) -> Result<Self, String> {
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(exe)
            .map_err(|_| refusal())?;
        let meta = file.metadata().map_err(|_| refusal())?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !meta.is_file() {
            return Err(refusal());
        }
        use std::os::windows::io::AsRawHandle;
        let mut info = unsafe { std::mem::zeroed() };
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle(
                file.as_raw_handle(),
                &mut info,
            )
        } == 0
            || info.nNumberOfLinks != 1
        {
            return Err(refusal());
        }
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).map_err(|_| refusal())?;
        let mut buffer = [0u16; 512];
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if len == 0 || len >= buffer.len() {
            return Err(refusal());
        }
        let system = PathBuf::from(String::from_utf16(&buffer[..len]).map_err(|_| refusal())?);
        let mut child = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("../tools/recycle_after_exit.ps1"),
            ])
            .creation_flags(0x08000000)
            .current_dir(&system)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| refusal())?;
        let input = child.stdin.as_mut().ok_or_else(refusal)?;
        writeln!(input, "{}\n{:X}", std::process::id(), hash.finalize()).map_err(|_| refusal())?;
        let output = child.stdout.take().ok_or_else(refusal)?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(output).read_line(&mut line);
            let _ = tx.send(line);
        });
        if rx
            .recv_timeout(Duration::from_secs(12))
            .map_err(|_| refusal())?
            .trim()
            != "READY"
        {
            return Err(refusal());
        }
        Ok(Self(child))
    }
    fn finish(mut self, notice: &str) -> Result<(), String> {
        let encode = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
        let failed = t(
            "Windows 未能移除以下程序，请关闭占用后手动核对。",
            "Windows could not remove this app. Close any open copies and check the file.",
        );
        let mut input = self.0.stdin.take().ok_or_else(refusal)?;
        writeln!(input, "RECYCLE\n{}\n{}", encode(notice), encode(failed)).map_err(|_| refusal())
    }
}

fn mb(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1048575 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        _ => format!("{:.2} MiB", bytes as f64 / 1048576.0),
    }
}

pub(crate) fn run() -> Result<(), String> {
    let profile = files::local_app_data()
        .ok_or_else(refusal)?
        .join("QingyuExplorer");
    if let Some(language) = crate::preferences::saved_language(&profile.join("Rust")) {
        i18n::select(language);
    }
    let _guard = Guard::maintenance()?;
    let exe = std::env::current_exe().map_err(|_| refusal())?;
    // Pin the displayed file throughout both prompts. A replacement that
    // arrives between review and confirmation must never become the target.
    let _image = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&exe)
        .map_err(|_| refusal())?;
    let integration = integration_cleanup::inspect(&exe)?;
    let binding = integration.view();
    let plan = profile_cleanup::inspect().map_err(|_| refusal())?;
    let data = plan.view();
    let managed = crate::update::managed_path(&exe);
    let old = if managed {
        packages::list()?
    } else {
        Vec::new()
    };
    if old.iter().any(|item| item.reason == "busy") {
        return Err(busy());
    }
    let mut ids = Vec::new();
    let mut kept = 0;
    let mut bytes = 0;
    let mut details = vec![exe.display().to_string(), profile.display().to_string()];
    let special = t("保留", "Keep");
    let remove = t("移除", "Remove");
    for item in old {
        let action = if item.eligible {
            bytes += item.bytes;
            ids.push(item.id);
            remove
        } else {
            kept += 1;
            special
        };
        details.push(format!("{action}  {}", item.name));
    }
    let shortcuts = binding["shortcuts"].as_array().cloned().unwrap_or_default();
    for item in &shortcuts {
        if let Some(p) = item.as_str() {
            details.push(p.to_owned());
        }
    }
    for view in [&binding, &data] {
        if let Some(warnings) = view["warnings"].as_array() {
            for warning in warnings.iter().take(10) {
                if let Some(s) = warning.as_str() {
                    details.push(format!("{special}  {s}"))
                }
            }
        }
    }
    let title = t("卸载青屿", "Uninstall FileSkiff");
    let mut summary = format!(
        "FileSkiff {}  ·  {}\n{}\n\n",
        env!("CARGO_PKG_VERSION"),
        mb(fs::metadata(&exe).map_err(|_| refusal())?.len()),
        exe.display()
    );
    if binding["path"] == true {
        summary.push_str("• fileskiff · PATH\n");
    }
    if binding["menu"] == true {
        summary.push_str(t("• 资源管理器右键菜单\n", "• Explorer context menu\n"));
    }
    let login_label = t("登录 Windows 时启动", "Start when I sign in to Windows");
    if binding["login"] == true {
        summary.push_str(&format!("• {login_label}\n"));
        details.push(format!("{remove}  {login_label}"));
    }
    if managed {
        summary.push_str(&format!(
            "{}  {} · {}\n{}\n",
            t("旧版安装包", "Old versions"),
            ids.len(),
            mb(bytes),
            t(
                "会保留 Quicker 动作，再次运行动作将重新下载。",
                "The Quicker action stays installed. Running it downloads the app again."
            )
        ));
    }
    summary.push_str(t(
        "仅移除指向此程序的集成。不会删除你的文件或收发目录。",
        "Only integrations for this copy are removed. Your files and transfer folders stay intact.",
    ));
    let choice = t("卸载并保留个人设置", "Uninstall and keep preferences");
    let full = t("彻底卸载", "Remove app and data");
    let cache = mb(data["cacheBytes"].as_u64().unwrap_or(0));
    let standard = format!(
        "{choice}\n{} · {cache}",
        t(
            "移除程序、索引和缓存。保留收藏、最近访问记录、监控规则、复制恢复记录和密码。",
            "Remove the app, index and cache. Keep favorites, recent history, rules, copy recovery records and passwords."
        )
    );
    let all = format!(
        "{full}\n{}",
        t(
            "同时清除本用户的青屿设置、收藏、最近访问记录、监控规则、复制恢复记录和压缩包密码，影响其他副本。",
            "Also erase this user's FileSkiff preferences, favorites, recent history, monitor rules, copy recovery records and archive passwords for all copies."
        )
    );
    let shortcut_option = (!shortcuts.is_empty())
        .then(|| t("移除指向此程序的快捷方式", "Remove shortcuts to this copy"));
    let (picked, remove_links) = dialog(
        title,
        &summary,
        &details.join("\n"),
        &[&standard, &all],
        shortcut_option,
    )?;
    if !matches!(picked, 100 | 101) {
        return Ok(());
    }
    let erase = picked == 101;
    let mut confirm = format!(
        "{}\n{}\n\n{}",
        if erase { &all } else { &standard },
        profile.display(),
        t(
            "程序将移入回收站。选中的应用数据将永久删除。",
            "The app goes to the Recycle Bin. Selected app data will be permanently deleted."
        )
    );
    if erase {
        confirm.push_str(&format!(
            "\n{} · {cache}",
            t("索引和缓存", "Index and cache")
        ));
        confirm.push_str(&format!(
            "\n{} · {}",
            t("设置和密码", "Preferences and passwords"),
            mb(data["settingsBytes"].as_u64().unwrap_or(0)
                + data["passwordBytes"].as_u64().unwrap_or(0))
        ));
    }
    if remove_links {
        confirm.push_str(&format!(
            "\n{} · {}",
            shortcut_option.unwrap_or_default(),
            shortcuts.len()
        ));
    }
    if binding["login"] == true {
        confirm.push_str(&format!("\n{remove}  {login_label}"));
    }
    if dialog(
        title,
        &confirm,
        &details.join("\n"),
        &[if erase { full } else { choice }],
        None,
    )?
    .0 != 100
    {
        return Ok(());
    }
    let finalizer = Recycle::prepare(&exe)?;
    crate::shell_menu::admin::remove_if_owned()?;
    crate::enhanced::remove_if_owned()?;
    crate::background::stop_for_uninstall(&exe)?;
    integration.apply(remove_links)?;
    if managed {
        let report = packages::remove(&ids)?;
        kept += report.skipped;
    }
    plan.apply(true, erase, erase).map_err(|_| {
        t(
            "部分数据已更改或正在使用。程序已保留，可重试。",
            "Some data changed or is in use. The app was kept. Retry.",
        )
    })?;
    if managed {
        packages::forget_current_receipt()?;
    }
    let leftovers = kept > 0
        || [&binding, &data]
            .iter()
            .any(|v| v["warnings"].as_array().is_some_and(|a| !a.is_empty()));
    finalizer.finish(if leftovers {
        t(
            "已卸载。未确认归属或仍有引用的项目已保留。",
            "Uninstalled. Unverified or referenced items were kept.",
        )
    } else {
        t("青屿已卸载。", "FileSkiff has been uninstalled.")
    })
}
