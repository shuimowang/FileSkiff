//! Send large previews in bounded pieces. Each decoder lane waits for the
//! WebView callback before issuing its next piece. The GUI never waits on us.
use super::DesktopEvent;
use crate::i18n::t;
use serde_json::{Value, json};
use std::{sync::mpsc, time::Duration};
use tao::event_loop::EventLoopProxy;

const CHUNK: usize = 192 * 1024;
const ROWS: usize = 1024;

// UTF-8 file names and source text must not be split in the middle of a
// character. Lists cross the bridge as arrays, without one giant JSON.parse.
fn split(id: u64, data: &mut Value, mut send: impl FnMut(String) -> bool) -> bool {
    let payload = if data["preview"].is_object() {
        &mut data["preview"]
    } else {
        data
    };
    for key in ["entries", "items", "uri", "text"] {
        let Some(value) = payload.get_mut(key) else {
            continue;
        };
        match value {
            Value::Array(items) => {
                let mut part = String::new();
                let mut n = 0;
                for item in items.iter() {
                    use std::fmt::Write;
                    if n != 0 {
                        part.push(',');
                    }
                    write!(part, "{item}").expect("formatting into String");
                    n += 1;
                    if n >= ROWS || part.len() >= CHUNK {
                        if !send(format!("window.qingyuAppend({id},'{key}',[{part}])")) {
                            return false;
                        }
                        part.clear();
                        n = 0;
                    }
                }
                // Small arrays stay in the final response.
                if n == items.len() {
                    continue;
                }
                if n != 0 && !send(format!("window.qingyuAppend({id},'{key}',[{part}])")) {
                    return false;
                }
                items.clear();
            }
            Value::String(text) if text.len() > CHUNK => {
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let end = rest.floor_char_boundary(CHUNK.min(rest.len()));
                    let (piece, tail) = rest.split_at(end);
                    let encoded = serde_json::to_string(piece).unwrap();
                    if !send(format!("window.qingyuAppend({id},'{key}',{encoded})")) {
                        return false;
                    }
                    rest = tail;
                }
                text.clear();
            }
            _ => {}
        }
    }
    true
}

fn split_assets(id: u64, data: &mut Value, mut send: impl FnMut(String) -> bool) -> bool {
    let Some(assets) = data.as_object_mut() else {
        return true;
    };
    for (name, value) in assets {
        let key = serde_json::to_string(name).unwrap();
        for field in ["uri", "css"] {
            let Some(Value::String(text)) = value.get_mut(field) else {
                continue;
            };
            if text.len() < 4096 {
                continue;
            }
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let end = rest.floor_char_boundary(rest.len().min(CHUNK));
                let (part, tail) = rest.split_at(end);
                let part = serde_json::to_string(part).unwrap();
                if !send(format!("window.qingyuAppend({id},'{field}',{part},{key})")) {
                    return false;
                }
                rest = tail;
            }
            text.clear();
        }
    }
    true
}

pub(super) fn deliver(
    id: u64,
    assets: bool,
    mut reply: Value,
    events: &EventLoopProxy<DesktopEvent>,
    stale: &dyn Fn() -> bool,
) {
    let post = |script| {
        let (ack, received) = mpsc::channel();
        events
            .send_event(DesktopEvent::Prepared(script, ack))
            .is_ok()
            && received
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or(false)
    };
    if let Some(data) = reply.get_mut("data") {
        let send = |chunk| !stale() && post(chunk);
        let delivered = if assets {
            split_assets(id, data, send)
        } else {
            split(id, data, send)
        };
        if !delivered {
            reply = if stale() {
                json!({"id":id,"code":"superseded","error":t("请求已更新。","The request was superseded.")})
            } else {
                json!({"id":id,"code":"preview_timeout","error":crate::previews::worker::timed_out()})
            };
        }
    }
    // Even a cancelled operation must settle its original promise.
    if !post(format!("window.qingyuReceive?.({reply});true")) {
        let error =
            json!({"id":id,"code":"preview_timeout","error":crate::previews::worker::timed_out()});
        let _ = events.send_event(DesktopEvent::Reply(error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_asset_references_stay_separate_and_round_trip() {
        let key = "图集/a'b.png";
        let large = "中文🙂".repeat(CHUNK / 3);
        let mut data = json!({(key): {"uri":large},"theme.css":{"css":"body{}"}});
        let mut restored = String::new();
        assert!(split_assets(7, &mut data, |chunk| {
            let args = chunk
                .strip_prefix("window.qingyuAppend(7,'uri',")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let (piece, asset): (String, String) =
                serde_json::from_str(&format!("[{args}]")).unwrap();
            assert_eq!(asset, key);
            assert!(piece.len() <= CHUNK);
            restored.push_str(&piece);
            true
        }));
        assert_eq!(restored, large);
        assert_eq!(data[key]["uri"], "");
        assert_eq!(data["theme.css"]["css"], "body{}");
    }

    #[test]
    fn list_chunks_preserve_order_and_only_commit_complete_data() {
        let items: Vec<_> = (0..2500)
            .map(|id| json!({"id":id,"path":format!("例子/行 {id}.txt")}))
            .collect();
        let mut data = json!({"entries":items,"encrypted":true});
        let mut decoded = Vec::new();
        assert!(split(7, &mut data, |chunk| {
            let raw = chunk
                .strip_prefix("window.qingyuAppend(7,'entries',")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let array: Vec<Value> = serde_json::from_str(raw).unwrap();
            assert!(array.len() <= ROWS);
            decoded.extend(array);
            true
        }));
        assert_eq!(decoded, items);
        assert_eq!(data, json!({"entries":[],"encrypted":true}));
    }

    #[test]
    fn text_chunks_preserve_multibyte_characters_and_cancel_promptly() {
        let text = "文😀\"\\\n".repeat(CHUNK / 2);
        let mut data = json!({"preview":{"text":text}});
        let mut restored = String::new();
        assert!(split(1, &mut data, |chunk| {
            let raw = chunk
                .strip_prefix("window.qingyuAppend(1,'text',")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            restored.push_str(&serde_json::from_str::<String>(raw).unwrap());
            true
        }));
        assert_eq!(restored, text);
        let mut data = json!({"entries":vec![1;10000]});
        let mut calls = 0;
        assert!(!split(1, &mut data, |_| {
            calls += 1;
            false
        }));
        assert_eq!(calls, 1);
        assert!(split(
            2,
            &mut json!({"text":"short","items":[1]}),
            |_| panic!("unexpected chunk")
        ));
    }
}
