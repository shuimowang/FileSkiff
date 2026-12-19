//! Desktop emptying uses the same verified item identities as the file window.
//! Return only a count and a single-use handle, never names or original paths.
use super::{Proxy, Result, Signal, invalid};
use crate::{files::bin::Bin, i18n::t};
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct EmptyBin(Mutex<Option<Batch>>);

struct Batch {
    bin: Bin,
    token: String,
    ids: Vec<Value>,
}

fn changed() -> String {
    t(
        "回收站内容已变化，请重试。",
        "The Recycle Bin has changed. Try again.",
    )
    .to_owned()
}

fn ids(list: &Value) -> Result<Vec<Value>> {
    if list["truncated"] != false || list["skipped"] != 0 {
        return Err(t(
            "列表不完整，无法清空回收站。",
            "The list is incomplete. Emptying the Recycle Bin is disabled.",
        )
        .into());
    }
    list["items"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|v| {
            v["id"]
                .as_str()
                .map(|id| Value::String(id.to_owned()))
                .ok_or_else(invalid)
        })
        .collect()
}

impl EmptyBin {
    fn take(&self, token: &str) -> Result<Batch> {
        let mut pending = self.0.try_lock().map_err(|_| changed())?;
        if !pending.as_ref().is_some_and(|b| b.token == token) {
            return Err(changed());
        }
        pending.take().ok_or_else(changed)
    }

    pub(super) fn request(&self, args: &Value, proxy: &Proxy) -> Result<Value> {
        match args["op"].as_str() {
            Some("binPrepare") => {
                let mut pending = self.0.try_lock().map_err(|_| changed())?;
                *pending = None;
                let bin = Bin::default();
                let list = bin.request(&json!({"action":"list"}), 0, &|| false, |_| {})?;
                let ids = ids(&list)?;
                if ids.is_empty() {
                    return Ok(json!({"count":0}));
                }
                let token = crate::automation::unique();
                let info = json!({"token":token,"count":ids.len()});
                *pending = Some(Batch { bin, token, ids });
                Ok(info)
            }
            Some("binDiscard") => {
                self.take(crate::text(args, "token")?)?;
                Ok(Value::Null)
            }
            Some("binCommit") if args["acknowledged"] == true => {
                let job = args["job"].as_u64().ok_or_else(invalid)?;
                let batch = self.take(crate::text(args, "token")?)?;
                let result = batch.bin.request(
                    &json!({"action":"delete","acknowledged":true,"ids":batch.ids,"job":job}),
                    args["owner"].as_i64().unwrap_or_default() as isize,
                    &|| false,
                    |v| {
                        let _ = proxy.send_event(Signal::BinProgress(v));
                    },
                )?;
                Ok(
                    json!({"succeeded":result["succeeded"],"failed":result["failed"].as_array().ok_or_else(invalid)?.len()}),
                )
            }
            _ => Err(invalid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_partial_or_unreadable_list() {
        let mut list = json!({"skipped":0,"truncated":false,"items":[{"id":"test"}]});
        assert_eq!(ids(&list).unwrap(), vec![json!("test")]);
        list["truncated"] = json!(true);
        assert!(ids(&list).is_err());
        list["truncated"] = json!(false);
        list["skipped"] = json!(1);
        assert!(ids(&list).is_err());
        assert!(ids(&Value::Null).is_err());
    }
    #[test]
    fn snapshot_is_one_shot_and_keeps_original_ids() {
        let empty = EmptyBin::default();
        *empty.0.lock().unwrap() = Some(Batch {
            bin: Bin::default(),
            token: "current".into(),
            ids: vec![json!("a")],
        });
        assert!(empty.take("previous").is_err());
        assert_eq!(empty.take("current").unwrap().ids, vec![json!("a")]);
        assert!(empty.take("current").is_err());
    }
}
