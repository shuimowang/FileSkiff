//! Read-only Office previews. All document I/O and parsing is confined to
//! the preview worker. Subsequent requests name the original byte snapshot.
use super::{extension, get_bytes, picture, sheet, word, worker};
use crate::i18n::t;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs::File, path::Path};

pub(super) const LIMIT: u64 = 48 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct SheetRequest {
    stamp: String,
    sheet: usize,
    start: u32,
    query: Option<String>,
}

impl SheetRequest {
    pub(super) fn parse(args: &Value, find: bool) -> Result<Self, String> {
        let stamp = crate::text(args, "stamp")?;
        if stamp.len() != 64 || !stamp.bytes().all(|n| n.is_ascii_hexdigit()) {
            return Err(worker::failed());
        }
        let sheet = args["sheet"]
            .as_u64()
            .filter(|n| *n < 20_000)
            .ok_or_else(worker::failed)? as usize;
        let (start, query) = if find {
            let value = crate::text(args, "query")?.trim();
            if value.is_empty() || value.chars().count() > 128 {
                return Err(t(
                    "请输入 1 到 128 个字符。",
                    "Enter between 1 and 128 characters.",
                )
                .into());
            }
            (0, Some(value.to_owned()))
        } else {
            let row = args["start"]
                .as_u64()
                .filter(|n| *n < 1_048_576)
                .ok_or_else(worker::failed)?;
            (row as u32, None)
        };
        Ok(Self {
            stamp: stamp.into(),
            sheet,
            start,
            query,
        })
    }
}

pub(super) fn local(path: &Path, request: Option<&SheetRequest>) -> Result<Value, String> {
    let ext = extension(path);
    if !path.is_absolute()
        || !(matches!(ext.as_str(), "xlsx" | "xlsm")
            || request.is_none() && matches!(ext.as_str(), "docx" | "docm"))
    {
        return Err(worker::failed());
    }
    let bytes = get_bytes(
        File::open(path).map_err(|e| e.to_string())?,
        LIMIT,
        t("Office 文档", "Office document"),
    )?;
    read(&ext, &bytes, request)
}

pub(super) fn read(
    ext: &str,
    bytes: &[u8],
    request: Option<&SheetRequest>,
) -> Result<Value, String> {
    let stamp = picture::fingerprint(bytes);
    if request.is_some_and(|req| req.stamp != stamp) {
        return Err(t(
            "工作簿已变化，请重新预览。",
            "The workbook changed. Reopen the preview.",
        )
        .into());
    }
    let mut result = match (ext, request) {
        ("docx" | "docm", None) => word::read(bytes)?,
        ("xlsx" | "xlsm", None) => sheet::read(bytes, 0, 0)?,
        ("xlsx" | "xlsm", Some(req)) => match &req.query {
            Some(q) => sheet::find(bytes, req.sheet, q)?,
            None => sheet::read(bytes, req.sheet, req.start)?,
        },
        _ => return Err(worker::failed()),
    };
    result["officeStamp"] = stamp.into();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_invalid_queries_and_out_of_range_coordinates() {
        let good = json!({"stamp":"b".repeat(64),"sheet":0,"start":0,"query":"旅途"});
        assert!(SheetRequest::parse(&good, true).is_ok());
        assert!(SheetRequest::parse(&good, false).is_ok());
        for (key, change) in [
            ("sheet", json!(-1)),
            ("sheet", json!(1.2)),
            ("sheet", json!(20000)),
            ("start", json!(1_048_576)),
            ("start", json!(-2)),
            ("stamp", json!("anything")),
            ("query", json!("  ")),
            ("query", json!("旅".repeat(129))),
        ] {
            let mut value = good.clone();
            value[key] = change;
            assert!(SheetRequest::parse(&value, key == "query").is_err());
        }
    }

    #[test]
    fn refuses_replaced_workbooks_before_parsing_either_action() {
        let args =
            json!({"stamp":picture::fingerprint(b"original"),"sheet":0,"start":0,"query":"x"});
        for find in [true, false] {
            let req = SheetRequest::parse(&args, find).unwrap();
            let error = read("xlsx", b"modified", Some(&req)).unwrap_err();
            assert_eq!(
                error,
                t(
                    "工作簿已变化，请重新预览。",
                    "The workbook changed. Reopen the preview."
                )
            );
            assert!(read("docx", b"original", Some(&req)).is_err());
        }
    }
}
