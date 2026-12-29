//! One coalescing worker for every pinned query in a profile. The desktop
//! never crawls a folder per widget and never queries SQLite during paint.
use super::*;
use crate::{desktop_data::SavedSearch, index::IndexService};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

type Rules = Vec<(String, SavedSearch)>;
type Job = (Rules, Arc<AtomicBool>, HashMap<String, usize>);
pub(super) struct Page {
    pub id: String,
    pub rows: Vec<Value>,
    pub offset: usize,
    pub more: bool,
    pub message: String,
}
#[derive(Default)]
pub(super) struct Pins {
    current: Rules,
    offsets: HashMap<String, usize>,
    worker: Option<mpsc::Sender<Job>>,
    cancel: Arc<AtomicBool>,
}

impl Pins {
    pub(super) fn update(&mut self, data: &Value, roots: &[String], proxy: &Proxy) {
        let rules = data["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|g| g["kind"] == "search")
            .filter_map(|g| {
                Some((
                    g["id"].as_str()?.to_owned(),
                    serde_json::from_value(g["search"].clone()).ok()?,
                ))
            })
            .collect::<Rules>();
        if self.current == rules {
            return;
        }
        self.current = rules;
        self.offsets
            .retain(|id, _| self.current.iter().any(|(k, _)| id == k));
        if self.current.is_empty() {
            self.cancel.store(true, Ordering::Release);
            self.worker = None;
            return;
        }
        if self.worker.is_none() {
            let (tx, rx) = mpsc::channel();
            let proxy = proxy.clone();
            let roots = roots.to_vec();
            if thread::Builder::new()
                .name("fileskiff-pinned-search".into())
                .spawn(move || run(rx, proxy, roots))
                .is_ok()
            {
                self.worker = Some(tx);
            }
        }
        self.refresh()
    }
    pub(super) fn turn(&mut self, args: &Value) {
        if let (Some(id), Some(n)) = (args["group"].as_str(), args["offset"].as_u64())
            && n <= 10_000_000
            && (n as usize).is_multiple_of(desktop_data::MAX_RESULTS)
            && self.current.iter().any(|(k, _)| id == k)
        {
            self.offsets.insert(id.to_owned(), n as usize);
            self.refresh()
        }
    }
    pub(super) fn refresh(&mut self) {
        if let Some(worker) = self.worker.as_ref() {
            self.cancel.store(true, Ordering::Release);
            self.cancel = Arc::new(AtomicBool::new(false));
            let _ = worker.send((
                self.current.clone(),
                self.cancel.clone(),
                self.offsets.clone(),
            ));
        }
    }
}
impl Drop for Pins {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn results(id: &str, answer: &Value) -> Page {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    if let Some(items) = answer["items"].as_array() {
        for row in items {
            let Some(path) = row["path"].as_str() else {
                continue;
            };
            let Some(name) = row["name"].as_str() else {
                continue;
            };
            if !Path::new(path).is_absolute() || path.contains('\0') {
                continue;
            }
            let key = desktop_data::path_id(path);
            if !seen.insert(key.clone()) {
                continue;
            }
            let folder = row["isDir"] == true;
            // Keep selection local to a pin even when another tab (or the
            // actual desktop) represents this very same filesystem entry.
            let mut item = json!({"id":format!("{id}/{key}"),"path":path,
                "name":name,"title":name,"kind":if folder{"folder"}else{"file"},"isDir":folder,
                "size":row["size"],"modified":row["modifiedUnixMs"],
                "attributes":((u32::from(row["hidden"]==true)*2) | (u32::from(row["system"]==true)*4))});
            item["parent"] = Path::new(path)
                .parent()
                .and_then(Path::to_str)
                .unwrap_or("")
                .into();
            rows.push(item);
        }
    }
    let message = if answer["scopeCovered"] == false {
        t(
            "当前目录不在索引范围内。",
            "This folder is outside the index.",
        )
    } else if answer["building"] == true {
        t("正在更新本机索引", "Updating local index")
    } else {
        t("没有符合条件的项目", "No matching items")
    };
    Page {
        id: id.to_owned(),
        rows,
        more: answer["hasMore"] == true,
        offset: answer["offset"].as_u64().unwrap_or(0) as usize,
        message: message.into(),
    }
}

fn run(rx: mpsc::Receiver<Job>, proxy: Proxy, roots: Vec<String>) {
    let db = crate::index_database(&roots);
    let mut index = None;
    let mut last_stamp = None;
    let mut last_day = None;
    let mut last_role = None;
    // Keep one compact representation, not a second tree of JSON
    // allocations per file in addition to the visible desktop page.
    let mut last: HashMap<String, Vec<u8>> = HashMap::new();
    let Ok(mut job) = rx.recv() else { return };
    let mut force = true;
    loop {
        while let Ok(v) = rx.try_recv() {
            job = v;
            force = true
        }
        if !job.1.load(Ordering::Acquire) {
            let passive = IndexService::foreground_open(&db);
            if last_role != Some(passive) {
                // Release our lease before a main-window search needs to
                // rebuild the index or retry a previously skipped folder.
                drop(index.take());
                index = Some(IndexService::for_desktop(
                    db.clone(),
                    roots.iter().map(PathBuf::from).collect(),
                    crate::get_profile(),
                    passive,
                ));
                last_role = Some(passive);
                force = true;
            }
            let index = index.as_ref().expect("created index");
            let stamp = index.desktop_stamp();
            let day = crate::index::calendar::time_range(1);
            if force || Some(&stamp) != last_stamp.as_ref() || day != last_day {
                last.retain(|id, _| job.0.iter().any(|(k, _)| k == id));
                force = false;
                for (id, rule) in &job.0 {
                    if job.1.load(Ordering::Acquire) {
                        break;
                    }
                    let offset = job.2.get(id).copied().unwrap_or(0);
                    let result = rule.query().and_then(|mut q| {
                        q["offset"] = offset.into();
                        index.request_while(&q, Some(job.1.clone()))
                    });
                    if job.1.load(Ordering::Acquire) {
                        break;
                    }
                    let msg = match result {
                        Ok(mut result) if result["readerError"].is_null() => {
                            if result["preparingMatch"] == true {
                                force = true
                            }
                            // Ignore count and global status changes that don't
                            // affect the rendered page. Do not recreate icons.
                            let snapshot = json!({"items":result["items"].take(),"hasMore":result["hasMore"],"offset":offset,
                                "building":result["building"],"scopeCovered":result["scopeCovered"]});
                            let packed = serde_json::to_vec(&snapshot).unwrap_or_default();
                            if last.get(id) == Some(&packed) {
                                continue;
                            }
                            let msg = results(id, &snapshot);
                            last.insert(id.clone(), packed);
                            msg
                        }
                        _ => {
                            force = true;
                            last.remove(id);
                            Page {
                                id: id.clone(),
                                rows: vec![],
                                more: false,
                                offset,
                                message: t(
                                    "搜索暂不可用，请稍后刷新。",
                                    "Search unavailable. Refresh to retry.",
                                )
                                .into(),
                            }
                        }
                    };
                    if proxy.send_event(Signal::Matches(msg)).is_err() {
                        return;
                    }
                }
                last_stamp = Some(stamp);
                last_day = day;
            }
        }
        match rx.recv_timeout(Duration::from_millis(1500)) {
            Ok(v) => {
                job = v;
                force = true
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_paths_in_a_search_are_distinct_from_mapped_files() {
        let data = json!({"items":[{"name":"x.txt","path":"C:\\Work\\x.txt"},{"name":"X.txt","path":"C:\\WORK\\X.txt"},
            {"name":"x.txt","path":"C:\\Other\\x.txt"},{"name":"no","path":"relative"}],"hasMore":true});
        let a = results("a", &data);
        let b = results("b", &data);
        assert!(a.more && a.rows.len() == 2);
        assert_ne!(a.rows[0]["id"], b.rows[0]["id"]);
        assert_ne!(a.rows[0]["id"], a.rows[1]["id"]);
        assert_eq!(a.rows[0]["parent"], r"C:\Work");
    }
}
