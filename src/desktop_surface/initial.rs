//! Start the initial listing before the first native frame. The shell
//! can warm icon handles while the UI process starts, without doing a second
//! enumeration or waiting for icon extraction on the event thread.
use super::{Watches, desktop_data, previews};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    thread,
};

pub(super) fn prepare(root: &Path, watch: &mut Watches) -> Option<Value> {
    let state = desktop_data::request(root, &json!({"action":"list"})).ok()?;
    watch.update(&state);
    let chunks = plan(&state);
    for entries in chunks.into_iter().filter(|v| !v.is_empty()) {
        let _ = thread::Builder::new()
            .name("desktop-icon-prime".into())
            .spawn(move || {
                let _ = previews::icons(&json!({"tile":true,"preload":true,"entries":entries}));
            });
    }
    Some(state)
}

fn plan(model: &Value) -> [Vec<Value>; 2] {
    let mut batches = [vec![], vec![]];
    if model["hidden"] == true {
        return batches;
    }
    let Some(boards) = model["layout"]["windows"].as_array() else {
        return batches;
    };
    let groups: HashMap<_, _> = model["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| Some((g["id"].as_str()?, g["items"].as_array()?)))
        .collect();
    let mut tabs = HashSet::new();
    let mut paths = HashSet::new();
    // Stripe the first visible rows over two bounded lanes. One slow Shell
    // extension cannot block a whole tab. Never enumerate a closed mapping.
    for step in [0i32, 1, -1] {
        for win in boards {
            let Some(ids) = win["ids"].as_array().filter(|v| !v.is_empty()) else {
                continue;
            };
            let at = ids
                .iter()
                .position(|v| v == &win["selectedGroupId"])
                .unwrap_or(0) as i32;
            let Some(id) = ids[(at + step).rem_euclid(ids.len() as i32) as usize].as_str() else {
                continue;
            };
            if !tabs.insert(id) {
                continue;
            }
            let Some(items) = groups.get(id) else {
                continue;
            };
            for item in items.iter().take(24) {
                let Some(path) = item["path"].as_str() else {
                    continue;
                };
                if item["attributes"].as_u64().unwrap_or(0) & 0x441400 != 0 || !paths.insert(path) {
                    continue;
                }
                let field = |key: &str| {
                    item[key]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                };
                let is_dir = item["isDir"] == true;
                let stamp = format!(
                    "{}:{}:{}:{}:0",
                    is_dir as u8,
                    field("modified"),
                    field("size"),
                    field("attributes")
                );
                batches[paths.len() % 2]
                    .push(json!({"path":path,"isDir":is_dir,"exact":true,"iconStamp":stamp}));
                if paths.len() >= 64 {
                    return batches;
                }
            }
        }
    }
    batches
}
#[cfg(test)]
mod tests {
    use super::{json, plan};
    #[test]
    fn initial_art_uses_visible_tabs_only_and_bounds_both_lanes() {
        let mut m = json!({"layout":{"windows":[{"ids":["a","b","c","d"],"selectedGroupId":"a"}]},"groups":[]});
        for id in ["a", "b", "c", "d", "closed"] {
            let items=(0..40).map(|n|json!({"path":format!("D:\\{id}\\{n}.lnk"),"size":40,"modified":90,"isDir":false,"attributes":if n==0{4096}else{32}})).collect::<Vec<_>>();
            m["groups"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id,"items":items}));
        }
        for lane in plan(&m) {
            assert_eq!(lane.len(), 32);
            assert!(lane.iter().all(|v| v["iconStamp"] == "0:90:40:32:0"
                && !v["path"].as_str().unwrap().contains("\\c\\")
                && !v["path"].as_str().unwrap().contains("closed")));
        }
        m["hidden"] = true.into();
        assert!(plan(&m).iter().all(Vec::is_empty));
    }
}
