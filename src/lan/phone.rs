//! Quicker Link prepares a draft or opens its pairing screen. A user-selected
//! action has its own contract and never receives data without an explicit click.
use super::Result;
use crate::{files, i18n::t, quicker};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{ffi::OsStr, path::Path, sync::atomic::AtomicBool};

const SHARE: &str = "b02b2732-f087-4e45-416d-08deee3e76ba";
const MAX_BATCH: usize = 32;
const LIMIT: u64 = 256 * 1024 * 1024;

pub(super) fn hold_outgoing(args: &Value) -> Result<Option<crate::shelf::Guard>> {
    if args.get("shelf").is_none() || (args["action"] == "custom" && args["direction"] != "send") {
        return Ok(None);
    }
    let paths = crate::strings(args, "paths")?;
    if paths.is_empty() {
        // An empty Link draft opens pairing, without any file handoff.
        return Ok(None);
    }
    let limit = if args["action"] == "phone" {
        MAX_BATCH
    } else {
        super::MAX_FILES
    };
    if paths.len() > limit {
        return Err(crate::i18n::fmt!(
            "每批最多发送 {limit} 个文件。",
            "Send at most {limit} files at a time."; limit
        ));
    }
    crate::shelf::hold(args, &paths).map(Some)
}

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

// Custom actions are selected by GUID, never by a shell command or an arbitrary URL.
// Build one argument and pass it to QuickerStarter without a command interpreter.
fn custom_command(args: &Value) -> Result<String> {
    let id = quicker::parse_action(crate::text(args, "id")?.trim()).ok_or(t(
        "请输入有效的 Quicker 动作 ID 或分享 ID。",
        "Enter a valid Quicker action or share ID.",
    ))?;
    let data = match (
        crate::text(args, "direction")?,
        crate::text(args, "format")?,
    ) {
        ("send", format @ ("paths" | "json")) => {
            let paths = crate::strings(args, "paths")?;
            if paths.is_empty() || paths.len() > super::MAX_FILES {
                return Err(t(
                    "每批请选择 1 至 128 个文件。",
                    "Select 1 to 128 files per batch.",
                )
                .into());
            }
            for raw in &paths {
                let path = Path::new(raw);
                if !super::transfer::local_path(path) || !path.is_file() {
                    return Err(failure("invalid_path"));
                }
            }
            if format == "paths" {
                paths.join("\r\n")
            } else {
                serde_json::to_string(&paths).map_err(|e| e.to_string())?
            }
        }
        ("receive", "none") => String::new(),
        ("receive", "folder") => {
            let folder = crate::text(args, "folder")?;
            let path = Path::new(folder);
            if !super::transfer::local_path(path) || !path.is_dir() {
                return Err(t(
                    "请打开本机文件夹后重试。",
                    "Open a local folder and try again.",
                )
                .into());
            }
            folder.to_owned()
        }
        _ => {
            return Err(t(
                "请重新设置手机收发动作。",
                "Review the phone action settings.",
            )
            .into());
        }
    };
    let mut argument = format!("runaction:{id}");
    if !data.is_empty() {
        argument.push('?');
        argument.push_str(&data);
    }
    if quicker::command_line_len(&argument) > 30_000 {
        return Err(t(
            "所选路径过长，请分批发送。",
            "The paths are too long. Split the selection into smaller batches.",
        )
        .into());
    }
    Ok(argument)
}

pub(super) fn custom(args: &Value) -> Result<Value> {
    let command = custom_command(args)?;
    let starter = quicker::starter()?;
    quicker::call(&starter, &command, 30, &AtomicBool::new(true)).map_err(|_| t(
        "未确认动作执行结果，请先查看 Quicker 中的动作和运行记录。",
        "No confirmation from Quicker. Check the action and its run history before trying again."
    ))?;
    Ok(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_is_checked_only_for_file_handoffs() {
        let _fixture = crate::shelf::fixture();
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("待发送.txt");
        let moved = root.path().join("original.txt");
        std::fs::write(&original, b"sample").unwrap();
        let path = crate::clean_path(&original);
        let added = crate::shelf::request(&json!({"action":"add", "paths":[path]})).unwrap();
        let mut request = json!({
            "action":"phone","paths":[path],
            "shelf":{"revision":added["revision"],"ids":[added["items"][0]["id"]]}
        });
        // Stop at validation: the test never starts Quicker or dispatches an action.
        let guard = hold_outgoing(&request).unwrap().unwrap();
        assert!(std::fs::rename(&original, &moved).is_err());
        drop(guard);
        request["action"] = "custom".into();
        request["direction"] = "send".into();
        assert!(hold_outgoing(&request).unwrap().is_some());
        std::fs::rename(&original, &moved).unwrap();
        std::fs::write(&original, b"changed").unwrap();
        assert!(hold_outgoing(&request).is_err());
        request["direction"] = "receive".into();
        assert!(hold_outgoing(&request).unwrap().is_none());
        request["action"] = "phone".into();
        assert!(hold_outgoing(&request).is_err());
        request["paths"] = json!([]);
        assert!(hold_outgoing(&request).unwrap().is_none());
        assert!(
            hold_outgoing(&json!({"action":"phone","paths":[path]}))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn custom_actions_keep_selected_paths_in_order_and_separate_the_directions() {
        let temp = tempfile::tempdir().unwrap();
        let dir = crate::clean_path(temp.path());
        let files: Vec<_> = ["中 文+&%.txt", "two#.csv"]
            .iter()
            .map(|name| {
                let path = temp.path().join(name);
                std::fs::write(&path, []).unwrap();
                crate::clean_path(&path)
            })
            .collect();
        let id = "6e2254c6-9c01-4341-a819-7a6b276b7ce5";
        let base = format!("runaction:{id}");
        let mut args =
            json!({"direction":"send","id":id,"format":"paths","paths":files,"folder":dir});
        assert_eq!(
            custom_command(&args).unwrap(),
            format!("{base}?{}", files.join("\r\n"))
        );
        args["format"] = json!("json");
        assert_eq!(
            custom_command(&args).unwrap(),
            format!("{base}?{}", serde_json::to_string(&files).unwrap())
        );
        args["direction"] = json!("receive");
        assert!(custom_command(&args).is_err());
        args["format"] = json!("folder");
        assert_eq!(custom_command(&args).unwrap(), format!("{base}?{dir}"));
        args["format"] = json!("none");
        assert_eq!(custom_command(&args).unwrap(), base);
        args["id"] = json!(format!("{id}?unexpected"));
        assert!(custom_command(&args).is_err());
        args["id"] = json!(id);
        args["direction"] = json!("send");
        args["format"] = json!("paths");
        for selection in [
            vec![],
            vec![dir.clone()],
            vec![files[0].clone(); 129],
            vec![r"\\server\share\a".into()],
        ] {
            args["paths"] = json!(selection);
            assert!(custom_command(&args).is_err());
        }
    }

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
