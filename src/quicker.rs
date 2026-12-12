//! Bounded local invocation shared by folder monitoring and the phone handoff.
use crate::i18n::t;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc,
};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000; // CREATE_NO_WINDOW

pub fn starter() -> Result<PathBuf, String> {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .map(|path| path.join("Quicker").join("QuickerStarter.exe"))
        .filter(|path| path.is_file())
        .ok_or(t(
            "请先安装并启动 Quicker。",
            "Install and start Quicker first.",
        ))
        .map_err(str::to_owned)
}

pub fn call(starter: &Path, arg: &str, seconds: u64, live: &AtomicBool) -> Result<String, String> {
    let mut process = Command::new(starter)
        .arg(format!("-c{seconds}"))
        .arg(arg)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            crate::i18n::fmt!(
                "无法启动 QuickerStarter：{error}",
                "Could not start QuickerStarter: {error}"; error
            )
        })?;
    let (reply, output) = mpsc::sync_channel(1);
    let mut stdout = process.stdout.take().ok_or(t(
        "无法读取 QuickerStarter 的响应。",
        "Could not read the response from QuickerStarter.",
    ))?;
    std::thread::spawn(move || {
        let mut message = Vec::new();
        let _ = stdout.by_ref().take(4096).read_to_end(&mut message);
        // Drain the rest if needed so a full stdout pipe cannot block QuickerStarter.
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        let _ = reply.send(message);
    });
    let deadline = Instant::now() + Duration::from_secs(seconds + 5);
    let status = loop {
        if let Some(status) = process.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        let active = live.load(Relaxed);
        if !active || Instant::now() >= deadline {
            let _ = process.kill();
            let _ = process.wait();
            return if active {
                Err(t(
                    "等待 Quicker 响应超时。",
                    "Quicker did not respond in time.",
                )
                .into())
            } else {
                Ok(String::new())
            };
        }
        std::thread::sleep(Duration::from_millis(55));
    };
    let bytes = output
        .recv_timeout(Duration::from_millis(1500))
        .map_err(|_| {
            t(
                "等待 Quicker 响应超时。",
                "Quicker did not respond in time.",
            )
        })?;
    let answer = String::from_utf8_lossy(&bytes);
    let answer = answer.trim_start_matches(['\u{feff}', ' ', '\r', '\n']);
    if !status.success()
        || answer
            .get(..6)
            .is_some_and(|s| s.eq_ignore_ascii_case("Error:"))
    {
        let detail = if answer.is_empty() {
            t(
                "Quicker 拒绝了动作请求。",
                "Quicker rejected the action request.",
            )
            .into()
        } else {
            answer.chars().take(160).collect()
        };
        return Err(detail);
    }
    Ok(answer.trim_end().to_owned())
}

pub(crate) fn parse_action(id: &str) -> Option<String> {
    let id = id
        .strip_prefix('{')
        .and_then(|p| p.strip_suffix('}'))
        .or_else(|| id.strip_prefix('(').and_then(|p| p.strip_suffix(')')))
        .unwrap_or(id);
    if id.len() != 32
        && (id.len() != 36 || [8, 13, 18, 23].iter().any(|i| id.as_bytes()[*i] != b'-'))
    {
        return None;
    }
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        || hex.bytes().all(|b| b == b'0')
    {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

// Count the UTF-16 size after quoting for Windows, including escaped backslashes.
pub(crate) fn command_line_len(arg: &str) -> usize {
    let mut length = 2;
    let mut slashes = 0;
    for unit in arg.encode_utf16() {
        length += 1;
        match unit {
            92 => slashes += 1,
            34 => {
                length += slashes + 1;
                slashes = 0;
            }
            _ => slashes = 0,
        }
    }
    length + slashes
}
