//! Quicker Link owns Android pairing, the outbox and delivery receipts.
//! The local handoff only opens a draft for the user to review.
use super::Result;
use crate::{files, i18n::t, quicker};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{ffi::OsStr, path::Path, sync::atomic::AtomicBool};

const SHARE: &str = "b02b2732-f087-4e45-416d-08deee3e76ba";
const MAX_BATCH: usize = 32;
const LIMIT: u64 = 256 * 1024 * 1024;

pub(super) fn help() -> Result<Value> {
    let link = format!("https://getquicker.net/Sharedaction?code={SHARE}");
    files::shell_open(OsStr::new(&link), None)?;
    Ok(Value::Null)
}

fn failure(code: &str) -> String {
    match code {
        "invalid_path" | "file_not_found" => t(
            "请选择可读取的本机普通文件。",
            "Select readable, regular local files.",
        ),
        "too_many_files" => t(
            "手机每批最多 32 个文件。",
            "Select up to 32 files per phone transfer.",
        ),
        "file_too_large" => t(
            "手机传输单文件上限为 256 MiB。",
            "Phone transfers are limited to 256 MiB per file.",
        ),
        "name_too_long" => t(
            "手机传输的文件名最多 120 个字符。",
            "Phone transfers support file names up to 120 characters.",
        ),
        "queue_full" => t(
            "Quicker Link 队列已满，请先处理之前的文件。",
            "The Quicker Link queue is full. Finish the previous batch first.",
        ),
        "queue_busy" => t(
            "Quicker Link 正在检查其他文件，请稍后重试。",
            "Quicker Link is checking another batch. Try again shortly.",
        ),
        "secure_websocket_required" | "invalid_connection_password" => t(
            "请在 Quicker 中配置安全 WebSocket 并允许其他设备连接。",
            "Enable secure WebSocket and allow other devices in Quicker.",
        ),
        "no_lan_address" => t("请先连接局域网。", "Connect to a local network first."),
        "internal_error" => t(
            "无法打开 Quicker Link 待发送列表，请在 Quicker 中检查动作。",
            "Could not open the Quicker Link outbox. Check the action in Quicker.",
        ),
        _ => t(
            "请在电脑上安装或更新支持文件交接的 Quicker Link 动作。",
            "Install or update the Quicker Link action with file handoff support on this PC.",
        ),
    }
    .into()
}

fn command(paths: &[String]) -> Result<String> {
    if paths.len() > MAX_BATCH {
        return Err(failure("too_many_files"));
    }
    for raw in paths {
        let path = Path::new(raw);
        if raw.encode_utf16().count() > 2048 || !super::transfer::local_path(path) {
            return Err(failure("invalid_path"));
        }
        let meta = path
            .symlink_metadata()
            .map_err(|_| failure("file_not_found"))?;
        if !meta.is_file() || meta.is_symlink() {
            return Err(failure("invalid_path"));
        }
        if meta.len() > LIMIT {
            return Err(failure("file_too_large"));
        }
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_none_or(|s| s.encode_utf16().count() > 120)
        {
            return Err(failure("name_too_long"));
        }
    }
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(paths).map_err(|e| e.to_string())?);
    if encoded.len() > 30_000 {
        return Err(t(
            "所选路径过长，请分批添加。",
            "The selected paths are too long. Split the selection into smaller batches.",
        )
        .into());
    }
    Ok(format!("runaction:{SHARE}?fileskiff:draft:v1:{encoded}"))
}

fn decode(answer: &str, selected: usize) -> Result<Value> {
    let response: Value = serde_json::from_str(answer).map_err(|_| failure("missing"))?;
    if response["op"] != "files.draft" || response["ok"] != true {
        return Err(failure(response["code"].as_str().unwrap_or_default()));
    }
    let count = response["count"]
        .as_u64()
        .filter(|&n| n <= selected as u64)
        .ok_or_else(|| failure("missing"))?;
    Ok(json!({"ok":true,"count":count}))
}

pub(super) fn draft(paths: Vec<String>) -> Result<Value> {
    let starter = quicker::starter()?;
    let arguments = command(&paths)?;
    let response =
        quicker::call(&starter, &arguments, 30, &AtomicBool::new(true)).map_err(|_| {
            t(
                "未收到交接结果，请先查看 Quicker Link 待发送列表，并确认动作已安装。",
                "No handoff receipt. Check the Quicker Link outbox and the installed action.",
            )
        })?;
    decode(&response, paths.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_is_an_explicit_queue_request_not_a_delivery_receipt() {
        assert!(command(&[]).unwrap().ends_with("fileskiff:draft:v1:W10"));
        assert!(decode(r#"{"ok":true,"op":"files.draft","count":0}"#, 3).is_ok());
        assert!(decode(r#"{"ok":true,"count":2}"#, 2).is_err());
        assert!(decode(r#"{"ok":true,"op":"files.draft","count":3}"#, 2).is_err());
        assert!(decode(r#"{"ok":false,"code":"queue_full"}"#, 1).is_err());
        assert!(command(&[r"\\remote\share\sample".to_string()]).is_err());
        assert!(command(&vec!["x".into(); 33]).is_err());
    }
}
