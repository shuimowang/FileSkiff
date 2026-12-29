//! Saved searches are virtual tabs. Only the literal query and its filters
//! cross the storage boundary; pages, matches and suggestions never do.
use super::*;
use crate::index::{calendar::time_range, valid_desktop_query};

const MAX_PINS: usize = 16;
pub(crate) const MAX_RESULTS: usize = 500;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedSearch {
    request: Value,
    relative: usize,
}
impl SavedSearch {
    pub(crate) fn new(mut request: Value, period: usize) -> Result<Self> {
        let map = request.as_object_mut().ok_or_else(invalid)?;
        for k in ["offset", "limit", "includeCount", "fuzzyFallback"] {
            map.remove(k);
        }
        let relative = match period {
            0 | 7 => 0,
            1..=6 => period,
            _ => return Err(invalid()),
        };
        if relative > 0 {
            let filters = request["filters"].as_object_mut().ok_or_else(invalid)?;
            filters.remove("modifiedFrom");
            filters.remove("modifiedBefore");
        }
        let value = Self { request, relative };
        value.query()?;
        Ok(value)
    }

    pub(crate) fn query(&self) -> Result<Value> {
        let mut q = self.request.clone();
        if self.relative != 0 {
            let (from, to) = time_range(self.relative).ok_or_else(invalid)?;
            let filters = q
                .get_mut("filters")
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?;
            filters.insert("modifiedFrom".into(), from.into());
            filters.insert("modifiedBefore".into(), to.into());
        }
        if !valid_desktop_query(&q) {
            return Err(invalid());
        }
        q["limit"] = MAX_RESULTS.into();
        q["includeCount"] = false.into();
        // A saved predicate must not be broadened by a spelling suggestion.
        q["fuzzyFallback"] = false.into();
        Ok(q)
    }
}

fn placement(windows: &[Value]) -> Value {
    let mut best = f64::INFINITY;
    let mut pos = (0.03, 0.04);
    // Prefer free space. Where all slots are taken, keep title bars reachable.
    for y in [0.05, 0.54, 0.16, 0.38, 0.27, 0.46] {
        for x in [0.56, 0.04, 0.30, 0.49, 0.11] {
            let mut cost = 0.0f64;
            for spec in windows {
                let b = &spec["board"];
                if b["screen"].as_u64().unwrap_or(0) != 0 {
                    continue;
                }
                let (l, t) = (
                    b["x"].as_f64().unwrap_or(0.45),
                    b["y"].as_f64().unwrap_or(0.04),
                );
                let width = (x + 0.40f64).min(l + b["w"].as_f64().unwrap_or(0.54)) - l.max(x);
                let height = (y + 0.40f64).min(t + b["h"].as_f64().unwrap_or(0.48)) - t.max(y);
                if width > 0. && height > 0. {
                    cost += width * height + if (t - y).abs() < 0.06 { 1. } else { 0. };
                }
            }
            if cost < best {
                pos = (x, y);
                best = cost;
            }
        }
    }
    json!({"screen":0,"x":pos.0,"y":pos.1,"w":0.40,"h":0.40})
}

pub(crate) struct PinResult {
    pub added: bool,
    pub hidden: bool,
}
// Append to the current document under its ordinary writer lock. A concurrent
// renderer saving an older layout will get a conflict, never overwrite a pin.
pub(crate) fn pin_search(storage: &Path, title: &str, rule: SavedSearch) -> Result<PinResult> {
    if !title_ok(title) {
        return Err(invalid());
    }
    rule.query()?;
    let path = storage.join(FILE_NAME);
    let _lock = WriteLock::acquire(&path)?;
    let mut doc = load(&path).map_err(|e| read_error(FILE_NAME, e))?;
    let opened = layout::opened_ids(&doc.desktop.layout);
    if doc
        .groups
        .iter()
        .any(|g| g.search.as_ref() == Some(&rule) && opened.contains(g.id.as_str()))
    {
        return Ok(PinResult {
            added: false,
            hidden: doc.desktop.hidden,
        });
    }
    if doc.groups.iter().filter(|g| g.search.is_some()).count() >= MAX_PINS {
        return Err(t(
            "最多固定 16 个搜索，请先关闭一个搜索组件。",
            "Close a pinned search first. You can keep up to 16.",
        )
        .into());
    }
    let id = new_id()?;
    doc.groups.push(Group {
        id: id.clone(),
        title: title.to_owned(),
        path: String::new(),
        search: Some(rule),
    });
    let windows = doc
        .desktop
        .layout
        .entry("windows")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(invalid)?;
    let board = placement(windows);
    windows.push(
        json!({"id":format!("desk-{id}"),"ids":[id],"selectedGroupId":id,
        "board":board,"view":"list","opacity":0.68}),
    );
    doc.revision += 1;
    if !doc.valid() {
        return Err(invalid());
    }
    publish(storage, &doc)
        .map_err(|e| crate::i18n::fmt!("保存失败：{e}","Could not save changes: {e}";e))?;
    Ok(PinResult {
        added: true,
        hidden: doc.desktop.hidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_rules_preserve_location_and_refresh_dates_but_never_suggestions_or_commands() {
        let q = json!({"query":"photo","filters":{"drives":["E:"],"extensions":["png"],"modifiedFrom":1,"modifiedBefore":2},
            "offset":500,"fuzzyFallback":true,"order":"modified","descending":true,"matchMode":"pinyin"});
        let saved = SavedSearch::new(q.clone(), 3).unwrap();
        let real = saved.query().unwrap();
        assert_eq!(real["filters"]["drives"], json!(["E:"]));
        assert_eq!(real["filters"]["modifiedFrom"], time_range(3).unwrap().0);
        assert!(real.get("offset").is_none());
        assert_eq!(real["fuzzyFallback"], false);
        assert_eq!(real["matchMode"], "pinyin");
        assert_eq!(real["order"], "modified");
        assert_eq!(
            SavedSearch::new(q, 7).unwrap().query().unwrap()["filters"]["modifiedFrom"],
            1
        );
        for v in [
            json!({"action":"rebuild","query":"x"}),
            json!({"query":"","filters":{}}),
            json!({"query":"x","filters":{"unknown":2}}),
            json!({"scope":"relative","query":"a"}),
        ] {
            assert!(SavedSearch::new(v, 0).is_err())
        }
    }
    #[test]
    fn repeat_pin_does_not_duplicate_or_stomp_layout_and_close_forgets_query() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path();
        let rule = SavedSearch::new(json!({"query":"a","filters":{}}), 0).unwrap();
        assert!(pin_search(p, "one", rule.clone()).unwrap().added);
        assert!(!pin_search(p, "same", rule).unwrap().added);
        let other = SavedSearch::new(json!({"query":"b","filters":{}}), 0).unwrap();
        assert!(pin_search(p, "two", other).unwrap().added);
        let info = request(p, &json!({"action":"status"})).unwrap();
        assert_eq!(info["revision"], 2);
        let list = info["layout"]["windows"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_ne!(list[0]["board"], list[1]["board"]);
        let mut patch = json!({"action":"nativeLayout","revision":1,"layout":{"windows":list}});
        assert!(request(p, &patch).is_err());
        patch["revision"] = 2.into();
        patch["layout"]["windows"] = json!([list[1]]);
        request(p, &patch).unwrap();
        let doc = load(&p.join(FILE_NAME)).unwrap();
        assert_eq!(doc.groups.len(), 1);
        assert_eq!(doc.groups[0].title, "two");
        assert!(mapping_windows(p).unwrap().is_empty());
        assert_eq!(
            preferences(p, &json!({"action":"status"})).unwrap()["windowCount"],
            1
        )
    }
}
