use crate::files::{self, Directory, Entry};
use crate::i18n::t;
use crate::{Request, flag, number, text};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const ROW_PAGE: usize = 128;
const CACHE_LIFETIME: Duration = Duration::from_secs(12);

/// The directory has one natural, folders-first order. Other columns only need
/// permutations of that order. Each permutation is shared by all tabs and filters.
struct Listing {
    data: Directory,
    orders: [OnceLock<Arc<[usize]>>; 3],
}

impl Listing {
    // Breadcrumbs share the scan, not the pane's filtered/sorted snapshot.
    // Only the requested page crosses IPC, even for very large directories.
    fn folder_page(&self, args: &Value) -> Value {
        let data = &self.data;
        let count = data.entries.partition_point(|row| row.is_dir);
        let filter = text(args, "filter")
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let filtered = (!filter.is_empty()).then(|| {
            data.folded_names[..count]
                .iter()
                .enumerate()
                .filter_map(|(i, name)| name.contains(&filter).then_some(i))
                .collect::<Vec<_>>()
        });
        let total = filtered.as_ref().map_or(count, Vec::len);
        let entry = |i: usize| &data.entries[filtered.as_ref().map_or(i, |ids| ids[i])];
        let current = args["currentChild"]
            .as_str()
            .filter(|s| !s.is_empty())
            .and_then(|path| {
                (0..total)
                    .find(|&i| entry(i).path == path)
                    .or_else(|| (0..total).find(|&i| entry(i).path.eq_ignore_ascii_case(path)))
            });
        // Start at the selected child only when opening an unfiltered menu.
        let initial = if filter.is_empty() {
            current.unwrap_or(0)
        } else {
            0
        };
        let requested = number(args, "offset", initial as u64) as usize;
        let offset = requested.min(total.saturating_sub(1)) / ROW_PAGE * ROW_PAGE;
        let folders = (offset..(offset + ROW_PAGE).min(total))
            .map(|i| {
                let row = entry(i);
                json!({"name":row.name,"path":row.path})
            })
            .collect::<Vec<_>>();
        json!({"folders":folders,"offset":offset,"pageSize":ROW_PAGE,"total":total,"current":current})
    }

    fn order(&self, column: &str) -> Option<Arc<[usize]>> {
        let slot = match column {
            "size" => 0,
            "modified" | "date" => 1,
            "type" | "extension" => 2,
            _ => return None,
        };
        let entries = &self.data.entries;
        let order = self.orders[slot].get_or_init(|| {
            let mut indices: Vec<_> = (0..entries.len()).collect();
            indices.sort_unstable_by(|&i, &j| {
                let (a, b) = (&entries[i], &entries[j]);
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| match slot {
                        0 => a.size.cmp(&b.size),
                        1 => a.modified.cmp(&b.modified),
                        _ => a.extension.cmp(&b.extension),
                    })
                    .then_with(|| i.cmp(&j))
            });
            indices.into()
        });
        Some(Arc::clone(order))
    }
}

struct Snapshot {
    listing: Arc<Listing>,
    order: Option<Arc<[usize]>>,
    reverse_at: Option<usize>,
}

impl Snapshot {
    fn new(listing: Arc<Listing>, args: &Value, picker: Option<&crate::picker::Picker>) -> Self {
        let mut order = listing.order(text(args, "sort").unwrap_or("name"));
        let filter = text(args, "filter").unwrap_or("").trim().to_lowercase();
        let data = &listing.data;
        if !filter.is_empty() || picker.is_some() {
            let filtered: Vec<_> = (0..data.entries.len())
                .map(|position| order.as_ref().map_or(position, |indices| indices[position]))
                .filter(|&i| {
                    let entry = &data.entries[i];
                    (filter.is_empty() || data.folded_names[i].contains(&filter))
                        && (entry.is_dir || picker.is_none_or(|p| p.matches(&entry.name)))
                })
                .collect();
            order = Some(filtered.into());
        }
        // Reverse the two groups separately, keeping directories before files.
        let reverse_at = flag(args, "descending").then(|| match &order {
            Some(indices) => indices.partition_point(|&i| data.entries[i].is_dir),
            None => data.entries.partition_point(|entry| entry.is_dir),
        });
        Self {
            listing,
            order,
            reverse_at,
        }
    }

    fn len(&self) -> usize {
        self.order
            .as_ref()
            .map_or(self.listing.data.entries.len(), |v| v.len())
    }

    fn entry(&self, position: usize) -> &Entry {
        let index = match self.reverse_at {
            Some(boundary) if position < boundary => boundary - 1 - position,
            Some(boundary) => self.len() - 1 - (position - boundary),
            None => position,
        };
        let slot = self.order.as_ref().map_or(index, |indices| indices[index]);
        &self.listing.data.entries[slot]
    }

    fn position(&self, path: &str) -> Option<usize> {
        // A case-sensitive folder may contain two names that only differ by case.
        let mut fallback = None;
        for i in 0..self.len() {
            let candidate = &self.entry(i).path;
            if candidate == path {
                return Some(i);
            }
            if fallback.is_none() && candidate.eq_ignore_ascii_case(path) {
                fallback = Some(i);
            }
        }
        fallback
    }

    fn rows(&self, start: usize, limit: usize) -> Vec<&Entry> {
        let end = start.saturating_add(limit).min(self.len());
        (start..end).map(|position| self.entry(position)).collect()
    }

    fn retained(&self, args: &Value) -> Vec<(usize, &Entry)> {
        let mut wanted: HashSet<_> = args["retain"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut found = Vec::with_capacity(wanted.len().min(self.len()));
        // A visit can suggest the old first row and cursor. Accept a hint only
        // if the complete path still matches a requested item in this snapshot.
        for hint in args["frame"]["indices"]
            .as_array()
            .into_iter()
            .flatten()
            .take(2)
        {
            if let Some(index) = hint
                .as_u64()
                .map(|i| i as usize)
                .filter(|&i| i < self.len())
            {
                let entry = self.entry(index);
                if wanted.remove(entry.path.as_str()) {
                    found.push((index, entry));
                }
            }
        }
        let used_hints = !found.is_empty();
        for position in 0..self.len() {
            if wanted.is_empty() {
                break;
            }
            let entry = self.entry(position);
            if wanted.remove(entry.path.as_str()) {
                found.push((position, entry));
            }
        }
        if used_hints {
            found.sort_unstable_by_key(|&(index, _)| index);
        }
        found
    }

    // Send the page containing the intended viewport instead of always
    // sending row zero and waiting for the next UI frame to ask again.
    fn initial_page(&self, frame: &Value, retained: &[(usize, &Entry)]) -> (usize, Vec<&Entry>) {
        let target = frame["path"].as_str().and_then(|path| {
            retained
                .iter()
                .find(|(_, entry)| entry.path == path)
                .map(|&(index, _)| index)
        });
        let Some(index) = target else {
            return (0, self.rows(0, ROW_PAGE));
        };
        let before = (number(frame, "before", 0) as usize).min(ROW_PAGE);
        let after = (number(frame, "after", 1) as usize).clamp(1, ROW_PAGE);
        let offset = index.saturating_sub(before) / ROW_PAGE * ROW_PAGE;
        let pages = if index - offset + after > ROW_PAGE {
            2
        } else {
            1
        };
        (offset, self.rows(offset, pages * ROW_PAGE))
    }
}

// Insert a new cell before starting I/O. A refresh removes that cell from the
// cache, so a slower, older scan can finish for its caller but cannot write back.
type Scan = Arc<OnceLock<Result<Arc<Listing>, String>>>;

struct CachedDirectory {
    path: String,
    hidden: bool,
    protected: bool,
    started: Instant,
    scan: Scan,
}

#[derive(Default)]
struct Cache {
    directories: VecDeque<CachedDirectory>,
    snapshots: VecDeque<(u64, Arc<Snapshot>)>,
}

impl Cache {
    fn scan(&mut self, path: &str, hidden: bool, protected: bool, refresh: bool) -> Scan {
        let key = Path::new(path);
        self.directories.retain(|other| {
            other.started.elapsed() < CACHE_LIFETIME && !(refresh && Path::new(&other.path) == key)
        });
        if let Some(existing) = self.directories.iter().find(|other| {
            Path::new(&other.path) == key && other.hidden == hidden && other.protected == protected
        }) {
            return Arc::clone(&existing.scan);
        }
        let scan = Arc::new(OnceLock::new());
        self.directories.push_back(CachedDirectory {
            path: path.to_owned(),
            hidden,
            protected,
            started: Instant::now(),
            scan: Arc::clone(&scan),
        });
        while self.directories.len() > 6 {
            self.directories.pop_front();
        }
        scan
    }

    fn trim_directories(&mut self) {
        self.directories
            .retain(|saved| !matches!(saved.scan.get(), Some(Err(_))));
        while self.directories.len() > 1
            && self
                .directories
                .iter()
                .filter_map(|saved| saved.scan.get()?.as_ref().ok())
                .map(|listing| listing.data.entries.len())
                .sum::<usize>()
                > 420_000
        {
            self.directories.pop_front();
        }
    }

    fn store_snapshot(&mut self, id: u64, snapshot: Snapshot) {
        self.snapshots.push_back((id, Arc::new(snapshot)));
        while self.snapshots.len() > 20 {
            self.snapshots.pop_front();
        }
        // Several filtered or sorted views may share one large directory.
        let mut seen = HashSet::new();
        let mut entries = 0;
        for (index, (_, snapshot)) in self.snapshots.iter().rev().enumerate() {
            if seen.insert(Arc::as_ptr(&snapshot.listing)) {
                entries += snapshot.listing.data.entries.len();
            }
            if index >= 6 && entries > 700_000 {
                self.snapshots.drain(..self.snapshots.len() - index);
                break;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Browser {
    cache: Mutex<Cache>,
}

impl Browser {
    fn lock(&self) -> Result<MutexGuard<'_, Cache>, String> {
        self.cache
            .lock()
            .map_err(|_| t("目录缓存正忙。", "The folder cache is busy.").into())
    }

    pub fn invalidate(&self) {
        if let Ok(mut cache) = self.lock() {
            cache.directories.clear();
        }
    }

    #[cfg(test)]
    pub fn browse(&self, request: &Request) -> Result<Value, String> {
        self.browse_filtered(request, None)
    }
    pub fn browse_filtered(
        &self,
        request: &Request,
        picker: Option<&crate::picker::Picker>,
    ) -> Result<Value, String> {
        let args = &request.args;
        let since = Instant::now();
        let path = text(args, "path")?;
        let hidden = flag(args, "showHidden");
        let protected = flag(args, "showProtected");
        let folders_only = flag(args, "foldersOnly");
        let reveal: HashSet<_> = args["reveal"]
            .as_array()
            .filter(|_| !folders_only)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let scan = if reveal.is_empty() {
            self.lock()?
                .scan(path, hidden, protected, flag(args, "refresh"))
        } else {
            // A hidden item requested by name is visible only in this pane.
            // Do not populate the ordinary directory cache with that exception.
            Arc::new(OnceLock::new())
        };
        let result = scan.get_or_init(|| {
            files::list_directory(path, hidden, protected, &reveal).map(|data| {
                Arc::new(Listing {
                    data,
                    orders: Default::default(),
                })
            })
        });
        self.lock()?.trim_directories();
        let listing = result.clone()?;
        if folders_only {
            return Ok(listing.folder_page(args));
        }
        if flag(args, "recentDownloads") {
            // Only used when the user opens Downloads in Recent. Reuse the
            // existing directory scan, without evicting a pane's paged view.
            let snapshot = Snapshot::new(
                listing,
                &json!({"sort":"modified","descending":true}),
                picker,
            );
            let start = snapshot.reverse_at.unwrap_or(0);
            let files: Vec<_> = (start..snapshot.len())
                .map(|i| snapshot.entry(i))
                .filter(|entry| {
                    !matches!(
                        entry
                            .extension
                            .trim_start_matches('.')
                            .to_ascii_lowercase()
                            .as_str(),
                        "crdownload" | "part" | "partial" | "tmp" | "download" | "opdownload"
                    )
                })
                .take(100)
                .collect();
            return Ok(json!({"files":files}));
        }
        let snapshot = Snapshot::new(listing, args, picker);
        let data = &snapshot.listing.data;
        let retained = snapshot.retained(args);
        let (offset, first) = snapshot.initial_page(&args["frame"], &retained);
        let reply = json!({"key":request.id, "path":data.path, "parent":data.parent,
            "retained":retained, "offset":offset,
            "total":snapshot.len(), "first":first, "omitted":data.omitted,
            "milliseconds":since.elapsed().as_secs_f64() * 1000.0});
        self.lock()?.store_snapshot(request.id, snapshot);
        Ok(reply)
    }

    pub fn snapshot_query(&self, args: &Value, locate: bool) -> Result<Value, String> {
        let id = args["key"]
            .as_u64()
            .ok_or(t("缺少目录版本。", "The folder version is missing."))?;
        let view = self
            .lock()?
            .snapshots
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, view)| Arc::clone(view));
        if view.is_none() && !locate {
            return Ok(json!({"stale": true}));
        }
        let view = view.ok_or(t(
            "目录视图已更新，请刷新。",
            "The folder view has changed. Refresh the folder.",
        ))?;
        if locate {
            Ok(json!(view.position(text(args, "path")?)))
        } else {
            let start = number(args, "offset", 0) as usize;
            let limit = number(args, "limit", ROW_PAGE as u64).min(256) as usize;
            Ok(json!(view.rows(start, limit)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NORMAL_MESSAGE_BYTES, parse_request};
    use std::fs;

    fn browse(browser: &Browser, id: u64, args: Value) -> Value {
        browser
            .browse(&Request {
                id,
                command: "browse".into(),
                args,
            })
            .unwrap()
    }

    #[test]
    fn breadcrumb_pages_cover_all_folders_without_evicting_pane_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        for i in 1..=300 {
            fs::create_dir(path.join(format!("组{i}"))).unwrap();
        }
        fs::write(path.join("组301.txt"), b"file").unwrap();
        let browser = Browser::default();
        let pane = browse(
            &browser,
            1,
            json!({"path":path,"filter":"301","sort":"size"}),
        );
        assert_eq!(pane["total"], 1);
        let current = path.join("组289");
        let args = json!({"path":path, "foldersOnly":true, "currentChild":current});
        let menu = browse(&browser, 2, args.clone());
        assert_eq!(menu["total"], 300);
        assert_eq!(menu["current"], 288);
        assert_eq!(menu["offset"], 256);
        assert_eq!(menu["folders"][32]["path"], json!(current));
        assert_eq!(menu["folders"].as_array().unwrap().len(), 44);
        let mut first = args.clone();
        first["offset"] = json!(0);
        let menu = browse(&browser, 3, first);
        assert_eq!(menu["folders"][1]["name"], "组2");
        assert_eq!(menu["folders"][9]["name"], "组10");
        let mut filter = args;
        filter["filter"] = json!("289");
        for id in 4..=30 {
            let result = browse(&browser, id, filter.clone());
            assert_eq!(result["offset"], 0);
            assert_eq!(result["folders"][0]["path"], json!(current));
        }
        filter["filter"] = json!("301");
        assert_eq!(browse(&browser, 31, filter)["folders"], json!([]));
        let cache = browser.lock().unwrap();
        assert_eq!(cache.directories.len(), 1);
        assert_eq!(cache.snapshots.len(), 1);
        assert_eq!(cache.snapshots[0].0, 1);
    }

    #[test]
    fn resume_pages_verify_hints_and_handle_page_boundaries() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        for i in 0..390 {
            fs::write(path.join(format!("Report-{i}.txt")), b"").unwrap();
        }
        let browser = Browser::default();
        let top = path.join("Report-252.txt");
        let cursor = path.join("Report-257.txt");
        let mut args = json!({"path":path, "retain":[top, cursor],
            "frame":{"path":top,"indices":[257,252],"before":9,"after":28}});
        let page = browse(&browser, 1, args.clone());
        assert_eq!(page["offset"], 128);
        assert_eq!(page["first"].as_array().unwrap().len(), 256);
        assert_eq!(page["first"][124]["path"], json!(top));
        assert_eq!(page["first"][129]["path"], json!(cursor));
        assert_eq!(page["retained"][0][0], 252);
        assert_eq!(page["retained"][1][0], 257);

        args["frame"]["indices"] = json!([99999, 0]);
        args["descending"] = json!(true);
        let reordered = browse(&browser, 2, args.clone());
        assert_eq!(reordered["retained"][0][0], 132);
        assert_eq!(reordered["retained"][1][0], 137);
        assert_eq!(reordered["offset"], 128);
        fs::remove_file(&top).unwrap();
        args["refresh"] = json!(true);
        let removed = browse(&browser, 3, args);
        assert_eq!(removed["offset"], 0);
        assert_eq!(removed["retained"].as_array().unwrap().len(), 1);
        assert_eq!(removed["retained"][0][1]["path"], json!(cursor));
    }

    #[test]
    fn breadcrumb_menu_honors_visibility_without_pane_reveal_exceptions() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_SYSTEM, SetFileAttributesW,
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let hidden = path.join("Private");
        let system = path.join("System");
        let set = |dir: &Path, value| {
            let name: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
            assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), value) }, 0);
        };
        fs::create_dir(&hidden).unwrap();
        fs::create_dir(&system).unwrap();
        let browser = Browser::default();
        let mut args =
            json!({"path":path,"foldersOnly":true,"currentChild":hidden,"reveal":[hidden,system]});
        set(&hidden, FILE_ATTRIBUTE_HIDDEN);
        set(&system, FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
        assert_eq!(browse(&browser, 10, args.clone())["total"], 0);
        args["showHidden"] = json!(true);
        assert_eq!(browse(&browser, 11, args.clone())["total"], 1);
        args["showProtected"] = json!(true);
        assert_eq!(browse(&browser, 12, args.clone())["total"], 2);
        args["filter"] = json!("priVATE");
        assert_eq!(browse(&browser, 13, args)["folders"][0]["name"], "Private");
        set(&hidden, FILE_ATTRIBUTE_NORMAL);
        set(&system, FILE_ATTRIBUTE_NORMAL);
    }

    #[test]
    fn refresh_invalidates_every_sort_and_preserves_old_pages() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        fs::create_dir(path.join("组2")).unwrap();
        fs::create_dir(path.join("组10")).unwrap();
        fs::write(path.join("笔记2.txt"), b"x").unwrap();
        fs::write(path.join("笔记10.txt"), b"x").unwrap();
        let browser = Browser::default();
        let page = browse(
            &browser,
            1,
            json!({"path":path,"sort":"size","descending":true}),
        );
        let names = page["first"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, ["组10", "组2", "笔记10.txt", "笔记2.txt"]);
        let new_path = path.join("笔记3.md");
        fs::write(&new_path, b"larger").unwrap();
        let fresh = browse(
            &browser,
            2,
            json!({"path":path,"sort":"modified","refresh":true}),
        );
        assert_eq!(fresh["total"], 5);
        let resized = browse(
            &browser,
            3,
            json!({"path":path,"sort":"size","descending":true,
            "filter":"笔记","retain":[new_path,path.join("笔记2.txt"),path.join("不存在")]}),
        );
        assert_eq!(resized["first"][0]["name"], "笔记3.md");
        assert_eq!(resized["first"][1]["name"], "笔记10.txt");
        assert_eq!(resized["retained"][0][0], 0);
        assert_eq!(resized["retained"][1][0], 2);
        assert_eq!(resized["retained"].as_array().unwrap().len(), 2);
        assert_eq!(
            browser
                .snapshot_query(&json!({"key":3,"path":new_path}), true)
                .unwrap(),
            0
        );
        assert_eq!(
            browser
                .snapshot_query(&json!({"key":1,"offset":2}), false)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            browser
                .snapshot_query(&json!({"key":3,"offset":usize::MAX}), false)
                .unwrap(),
            json!([])
        );
    }

    #[test]
    fn a_late_scan_cannot_replace_a_newer_scan() {
        let mut cache = Cache::default();
        let older = cache.scan(r"C:\测试", false, false, false);
        let same = cache.scan(r"C:\测试\", false, false, false);
        assert!(Arc::ptr_eq(&older, &same));
        let refreshed = cache.scan(r"C:\测试", false, false, true);
        assert!(!Arc::ptr_eq(&older, &refreshed));
        assert!(older.set(Err("旧读取失败".into())).is_ok());
        cache.trim_directories();
        assert!(Arc::ptr_eq(
            &refreshed,
            &cache.scan(r"C:\测试", false, false, false)
        ));
        cache.directories.clear();
        assert!(!Arc::ptr_eq(
            &refreshed,
            &cache.scan(r"C:\测试", false, false, false)
        ));
    }

    #[test]
    fn large_selection_ipc_round_trips_and_reports_invalid_payloads() {
        let paths: Vec<_> = (0..20_000)
            .map(|i| format!(r"C:\项目\十二月\演示文稿和其他材料\记录-{i}.txt"))
            .collect();
        let envelope = json!({"id":232,"command":"browse","args":{"retain":paths}}).to_string();
        assert!(envelope.len() > NORMAL_MESSAGE_BYTES);
        let request = parse_request(&envelope).unwrap();
        assert_eq!(request.args["retain"].as_array().unwrap().len(), 20_000);
        let invalid = envelope.replace("\"browse\"", "\"caption\"");
        assert_eq!(parse_request(&invalid).err().unwrap().0, 232);
    }

    #[test]
    fn repeated_large_sorts_share_the_same_permutations() {
        let mut entries = Vec::new();
        let mut folded_names = Vec::new();
        for i in 0..50_000 {
            let name = format!("文件{i}.txt");
            folded_names.push(name.clone());
            entries.push(Entry {
                path: format!(r"C:\文件夹\{name}"),
                name,
                is_dir: false,
                size: Some((i * 101) % 371),
                modified: Some((i * 7 % 1023) as i64),
                extension: "txt".to_owned(),
                attributes: 0,
            });
        }
        let listing = Arc::new(Listing {
            data: Directory {
                path: r"C:\文件夹".into(),
                parent: None,
                entries,
                folded_names,
                omitted: 0,
            },
            orders: Default::default(),
        });
        for sort in ["name", "size", "modified", "type"] {
            let ascending = Snapshot::new(Arc::clone(&listing), &json!({"sort":sort}), None);
            let descending = Snapshot::new(
                Arc::clone(&listing),
                &json!({"sort":sort, "descending":true}),
                None,
            );
            if sort != "name" {
                assert!(Arc::ptr_eq(
                    ascending.order.as_ref().unwrap(),
                    descending.order.as_ref().unwrap()
                ));
            }
            for position in [0, 127, 128, 49_999] {
                assert_eq!(
                    ascending.entry(position).path,
                    descending.entry(49_999 - position).path
                );
            }
        }
    }
}
