//! Quick Look for the desktop. A private pipe carries the current view,
//! so paths are neither written to disk nor limited by the command line.
mod present;
use crate::i18n::t;
pub(crate) use present::{Source, ready, recall};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};

const LIMIT: u64 = 2 * 1024 * 1024;

fn invalid() -> String {
    t("请求格式无效。", "Invalid request.").into()
}

fn check(request: &Value) -> Result<(), String> {
    let items = request["items"].as_array().ok_or_else(invalid)?;
    if items.is_empty()
        || items.len() > 512
        || request["index"]
            .as_u64()
            .is_none_or(|n| n >= items.len() as u64)
        || items.iter().any(|entry| {
            entry["path"]
                .as_str()
                .is_none_or(|p| p.contains('\0') || !Path::new(p).is_absolute())
                || !entry["isDir"].is_boolean()
        })
    {
        return Err(invalid());
    }
    Ok(())
}

pub fn read() -> Result<Value, String> {
    if !crate::automation::trusted_host_parent() {
        return Err(invalid());
    }
    let mut bytes = vec![];
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    let request = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    check(&request)?;
    Ok(request)
}

pub(crate) fn native(args: &Value, roots: &[String]) -> Result<Value, String> {
    check(args)?;
    let source: Source = serde_json::from_value(args["source"].clone()).map_err(|_| invalid())?;
    let mut payload = json!({"items":args["items"],"index":args["index"],"source":source});
    let mut bytes = serde_json::to_vec(&payload).map_err(|_| invalid())?;
    if bytes.len() as u64 > LIMIT {
        payload = json!({"items":[args["items"][args["index"].as_u64().unwrap() as usize]],"index":0,"source":source});
        bytes = serde_json::to_vec(&payload).map_err(|_| invalid())?;
    }
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    child.arg("--desktop-peek");
    for r in roots {
        child.arg("--index-root").arg(r);
    }
    let mut child = child
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    source.grant(child.id());
    child
        .stdin
        .take()
        .ok_or_else(invalid)?
        .write_all(&bytes)
        .map_err(|e| e.to_string())?;
    // The private ready reply identifies the exact HWND, even with multiple
    // preview processes. Only this worker waits for the child.
    let _window = present::receive(&mut child, source);
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(t("无法打开预览。", "Could not open the preview.").into());
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_requires_real_paths_and_a_valid_cursor() {
        let ok = json!({"path":"D:\\资料\\测试 😊.txt","isDir":false});
        assert!(check(&json!({"items":[ok],"index":0})).is_ok());
        for invalid in [
            json!({"items":[ok],"index":1}),
            json!({"items":[],"index":0}),
            json!({"items":[{"path":"https://example.org/","isDir":false}],"index":0}),
        ] {
            assert!(check(&invalid).is_err());
        }
    }
}
