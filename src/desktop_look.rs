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
    read_frame(&mut std::io::stdin().lock())
}

// Desktop and preview already have a private inherited pipe. Frame messages
// on that pipe so a later Space can change the subject without another EXE.
fn read_frame(input: &mut impl Read) -> Result<Value, String> {
    let mut size = [0; 4];
    input.read_exact(&mut size).map_err(|_| invalid())?;
    let size = u32::from_le_bytes(size);
    if size == 0 || u64::from(size) > LIMIT {
        return Err(invalid());
    }
    let mut bytes = vec![0; size as usize];
    input.read_exact(&mut bytes).map_err(|_| invalid())?;
    let request = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    check(&request)?;
    Ok(request)
}

pub(crate) fn updates() -> Result<async_channel::Receiver<Value>, String> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("peek-input".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            while let Ok(frame) = read_frame(&mut input) {
                if tx.force_send(frame).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

fn frame(args: &Value) -> Result<(Source, Vec<u8>), String> {
    check(args)?;
    if args.get("shelf").is_some() {
        let paths = args["items"]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .map(|item| crate::text(item, "path").map(str::to_owned))
            .collect::<Result<Vec<_>, _>>()?;
        // Both the initial frame and a later Space must still refer to the
        // captured files. Do not lock the sources while the viewer is open.
        drop(crate::shelf::hold(args, &paths)?);
    }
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
    Ok((source, bytes))
}

fn write_frame(output: &mut impl Write, bytes: &[u8]) -> std::io::Result<()> {
    output.write_all(&(bytes.len() as u32).to_le_bytes())?;
    output.write_all(bytes)
}

pub(crate) fn native(args: &Value, roots: &[String]) -> Result<Value, String> {
    run(args, roots, None)
}

// Ordinary selection updates are fire-and-forget. A shelf update can fail
// validation, so it may also carry a reply to the originating desktop.
pub(crate) struct Selection {
    pub(crate) args: Value,
    pub(crate) reply: Option<Box<dyn FnOnce(Result<Value, String>) + Send>>,
}
impl Drop for Selection {
    fn drop(&mut self) {
        // A newer selection can supersede one still waiting in the channel.
        if let Some(reply) = self.reply.take() {
            reply(Ok(Value::Null));
        }
    }
}

pub(crate) fn run(
    args: &Value,
    roots: &[String],
    feed: Option<async_channel::Receiver<Selection>>,
) -> Result<Value, String> {
    let (source, bytes) = frame(args)?;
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
    let mut input = child.stdin.take().ok_or_else(invalid)?;
    if let Err(e) = write_frame(&mut input, &bytes) {
        drop(input);
        let _ = child.wait();
        return Err(e.to_string());
    }
    // Never write to a full pipe on the desktop thread. A bounded queue
    // coalesces rapid changes, and closing it releases the idle writer.
    if let Some(rx) = feed.clone() {
        if let Err(e) = std::thread::Builder::new()
            .name("peek-selection".into())
            .spawn(move || {
                while let Ok(mut next) = rx.recv_blocking() {
                    let bytes = match frame(&next.args) {
                        Ok((_, bytes)) => bytes,
                        Err(e) => {
                            if let Some(reply) = next.reply.take() {
                                reply(Err(e));
                            }
                            continue;
                        }
                    };
                    if write_frame(&mut input, &bytes).is_err() {
                        break;
                    }
                }
            })
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.to_string());
        }
    } else {
        drop(input);
    }
    // The private ready reply identifies the exact HWND, even with multiple
    // preview processes. Only this worker waits for the child.
    let _window = present::receive(&mut child, source);
    let status = child.wait();
    if let Some(rx) = feed {
        rx.close();
    }
    let status = status.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(t("无法打开预览。", "Could not open the preview.").into());
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_preview_verifies_every_frame_without_pinning_between_frames() {
        let _guard = crate::shelf::fixture();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("preview.txt");
        std::fs::write(&file, "first").unwrap();
        let view = crate::shelf::request(&json!({"action":"add","paths":[file]})).unwrap();
        let mut args = json!({"op":"preview","items":view["items"],"index":0,
            "source":{"front":0,"pid":0,"surface":0},
            "shelf":{"revision":view["revision"],"ids":[view["items"][0]["id"]]}});
        let (_, bytes) = frame(&args).unwrap();
        assert!(
            serde_json::from_slice::<Value>(&bytes)
                .unwrap()
                .get("shelf")
                .is_none()
        );
        std::fs::rename(&file, dir.path().join("old")).unwrap();
        std::fs::write(&file, "other").unwrap();
        assert!(frame(&args).is_err());
        args["op"] = "previewSelection".into();
        assert!(frame(&args).is_err());
    }

    #[test]
    fn one_pipe_preserves_message_boundaries_and_rejects_invalid_lengths() {
        let mut buf = vec![];
        for path in [r"D:\A.txt", r"D:\B.txt"] {
            let msg = json!({"index":0,"items":[{"path":path,"isDir":false}]});
            write_frame(&mut buf, &serde_json::to_vec(&msg).unwrap()).unwrap();
        }
        let mut input = buf.as_slice();
        for path in [r"D:\A.txt", r"D:\B.txt"] {
            assert_eq!(read_frame(&mut input).unwrap()["items"][0]["path"], path);
        }
        assert!(read_frame(&mut input).is_err());
        assert!(read_frame(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read_frame(&mut &[3, 0, 0, 0, 1][..]).is_err());
    }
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
