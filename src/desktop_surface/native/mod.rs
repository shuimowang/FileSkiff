//! The only window attached to Explorer is the supervised, clipped content
//! child plus its per-pixel sibling. A detached host exists only for an
//! explicitly scoped profile. No browser, HTML renderer, or full-screen popup.
mod activity;
mod board;
mod cascade;
mod draw;
mod events;
mod feed;
mod fold;
mod icons;
mod item_tip;
mod layout;
mod menu;
mod pinned;
mod selection;
mod stash;
mod summon;
mod tiles;
mod weather;
mod widgets;
use super::*;
use crate::desktop_canvas::{
    Canvas,
    native::{Bitmap, Layer, Painter},
};
use layout::{Grid, Monitor, Rect};
use std::{
    collections::{HashMap, VecDeque},
    io::Write,
    process::{Command, Stdio},
};
use tao::{
    dpi::LogicalSize,
    event_loop::EventLoop,
    platform::windows::{WindowBuilderExtWindows, WindowExtWindows},
    window::WindowBuilder,
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::*,
};

const DESK: &str = "desktop";
const BIN: &str = "recycle-bin";
const CTRL: usize = 1;
const SHIFT: usize = 2;
const ALT: usize = 4;
const LEFT: usize = 8;
const REPEAT: usize = 16;

fn strval<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn msg_error() -> String {
    t(
        "无法连接 Windows 桌面，请稍后重试。",
        "Cannot attach to the Windows desktop. Try again later.",
    )
    .into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Hit {
    Body(String),
    Header(String),
    Resize(String),
    Tab(String, String),
    Item(String, String, String),
    Tool(String, &'static str),
    Branch(String, u64, Option<usize>),
}
impl Hit {
    fn window(&self) -> &str {
        match self {
            Self::Body(w)
            | Self::Header(w)
            | Self::Resize(w)
            | Self::Tab(w, _)
            | Self::Item(w, _, _)
            | Self::Branch(w, _, _)
            | Self::Tool(w, _) => w,
        }
    }
    fn key(&self) -> &str {
        if let Self::Item(_, _, k) = self {
            k
        } else {
            ""
        }
    }
    fn group(&self) -> &str {
        match self {
            Self::Item(_, g, _) | Self::Tab(_, g) => g,
            _ => "",
        }
    }
}
#[derive(Default)]
struct View {
    time_tick: Option<i64>,
    weather_daily: bool,
    weather_page: usize,
    weather_wheel: i32,
    reveal: fold::Reveal,
    query: String,
    surrogate: Option<u16>,
    scroll: i32,
    offsets: HashMap<String, i32>,
    bounds: Rect,
    art: Option<board::Output>,
}
#[derive(Default)]
struct Icons {
    images: HashMap<String, Bitmap>,
    stamps: HashMap<String, String>,
    wanted: HashMap<String, (String, bool)>,
    order: VecDeque<String>,
    sent: HashMap<String, String>,
    seen: HashMap<String, u64>,
    failed: HashMap<String, icons::Miss>,
    retry_at: Option<Instant>,
    tick: u64,
    epoch: u64,
    requests: usize,
}
enum Reply {
    ActivityFolder(String),
    ShortcutHint,
    Place(String, (i32, i32)),
    Children,
    Listing,
    Save,
    Edit,
    Icons(Vec<(String, String)>),
    Bin,
    Files,
    Action,
    Preview,
    Retarget(String),
    Folder(Option<String>),
    Added(Option<String>),
    Text(TextAction),
    PrepareBin,
    EmptyBin,
    NativeDrag,
}
enum TextAction {
    Deadline(String),
    Rename(String),
    New(String),
    Title(String),
    Label(String),
}
struct Scene {
    stash: stash::Stash,
    feed: feed::Feed,
    next_cards: Option<Instant>,
    next_countdown: Option<Instant>,
    timers: widgets::Timers,
    weather: crate::weather::schedule::Schedule,
    tx: mpsc::SyncSender<Value>,
    seq: u64,
    waiting: HashMap<u64, Reply>,
    scoped: bool,
    hwnd: isize,
    data: Value,
    refresh: Option<Instant>,
    edit: VecDeque<(Value, Reply)>,
    writing: bool,
    loading: bool,
    views: HashMap<String, View>,
    visit: Option<Box<summon::Visit>>,
    recent_board: String,
    activity: activity::Activity,
    cascade: cascade::Cascade,
    incoming: HashMap<String, searches::Page>,
    screens: Vec<Monitor>,
    size: (i32, i32),
    grid: Grid,
    tiles: HashMap<String, draw::Cached>,
    icons: Icons,
    bin: Value,
    next_bin: Instant,
    bin_busy: bool,
    preview: bool,
    hits: Vec<(Rect, Hit)>,
    selected: HashSet<String>,
    focus: Option<Hit>,
    hover: Option<Hit>,
    hint_at: Option<Instant>,
    tips_enabled: bool,
    item_tip: Option<item_tip::Card>,
    anchor: Option<Hit>,
    pressed: Option<events::Press>,
    drop: Option<Hit>,
    tab_wait: Option<(Instant, Hit)>,
    visited: HashMap<String, String>,
    foreign: bool,
    band: Option<Rect>,
    mouse: (i32, i32),
    dragging: bool,
    native_drag: Option<u64>,
    notice: Option<(String, Instant)>,
    redraw: bool,
    ready: bool,
    exit: bool,
    page: usize,
    moving: Option<(String, Rect)>,
    stop_requested: bool,
    qa: Option<PathBuf>,
    board_items: usize,
    board_resolved: usize,
    desk_resolved: usize,
}
fn bin_item() -> Value {
    json!({"id":BIN,"title":t("回收站","Recycle Bin"),"kind":"bin"})
}

impl Scene {
    fn new(tx: mpsc::SyncSender<Value>, scoped: bool, hwnd: isize, qa: Option<PathBuf>) -> Self {
        let mut s = Self {
            stash: Default::default(),
            feed: Default::default(),
            next_cards: None,
            next_countdown: None,
            timers: widgets::Timers::default(),
            weather: Default::default(),
            tx,
            seq: 0,
            waiting: Default::default(),
            scoped,
            hwnd,
            data: Value::Null,
            refresh: None,
            edit: Default::default(),
            writing: false,
            loading: false,
            views: Default::default(),
            visit: None,
            recent_board: String::new(),
            activity: Default::default(),
            cascade: Default::default(),
            incoming: Default::default(),
            screens: vec![],
            size: (0, 0),
            grid: Grid::new(&[], vec![], &Value::Null, "", 0),
            tiles: Default::default(),
            icons: Default::default(),
            bin: bin_item(),
            next_bin: Instant::now(),
            bin_busy: false,
            preview: false,
            hits: vec![],
            selected: Default::default(),
            focus: None,
            hover: None,
            hint_at: None,
            tips_enabled: true,
            item_tip: None,
            anchor: None,
            pressed: None,
            drop: None,
            tab_wait: None,
            visited: HashMap::new(),
            foreign: false,
            band: None,
            mouse: (0, 0),
            dragging: false,
            native_drag: None,
            moving: None,
            stop_requested: false,
            notice: None,
            redraw: false,
            ready: false,
            exit: false,
            page: 0,
            qa,
            board_items: 0,
            board_resolved: 0,
            desk_resolved: 0,
        };
        s.load();
        s
    }
    fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !text.is_empty() {
            self.notice = Some((text, Instant::now() + Duration::from_secs(3)));
            self.redraw = true;
        }
    }
    fn send(&mut self, mut args: Value, reply: Reply) -> bool {
        if self.visit.is_some()
            && (matches!(
                args["op"].as_str(),
                Some("transfer" | "recycle" | "paste" | "emptyBin" | "rename" | "newFolder")
            ) || (args["op"] == "copy" && args["cut"] == true))
        {
            return false;
        }
        self.seq += 1;
        args["id_"] = self.seq.into();
        if self.tx.try_send(args).is_err() {
            self.note(t(
                "文件操作较多，请稍后重试。",
                "Too many file operations. Try again shortly.",
            ));
            return false;
        }
        self.waiting.insert(self.seq, reply);
        true
    }
    fn load(&mut self) {
        if self.loading || self.writing || !self.edit.is_empty() || self.dragging || self.foreign {
            self.refresh = Some(Instant::now() + Duration::from_millis(160));
            return;
        }
        self.refresh = None;
        self.loading = self.send(json!({"op":"data","action":"list"}), Reply::Listing);
    }
    fn edit(&mut self, mut args: Value, reply: Reply) {
        args["op"] = "data".into();
        self.edit.push_back((args, reply));
        self.flush();
    }
    fn save(&mut self) {
        if self.data.is_null() || self.visit.is_some() {
            return;
        }
        self.weather
            .configure(array(&self.data["layout"]["windows"]));
        self.reschedule_widgets();
        let mut patch = json!({});
        for key in [
            "spots",
            "desktopSize",
            "windows",
            "hideOnDoubleClick",
            "directories",
            "itemOrders",
            "directoryOrders",
        ] {
            if let Some(v) = self.data["layout"].get(key) {
                patch[key] = v.clone();
            }
        }
        let cmd =
            json!({"op":"data","action":"nativeLayout","layout":patch,"hidden":self.hidden()});
        if let Some((v, Reply::Save)) = self.edit.back_mut() {
            *v = cmd;
        } else {
            self.edit.push_back((cmd, Reply::Save));
        }
        self.flush();
    }
    fn flush(&mut self) {
        if self.writing || self.loading {
            return;
        }
        if let Some((mut req, action)) = self.edit.pop_front() {
            req["revision"] = self.data["revision"].clone();
            self.writing = self.send(req, action);
            if !self.writing {
                self.edit.clear();
                self.load();
            }
        }
    }
    fn invalidate(&mut self, win: &str) {
        if let Some(v) = self.views.get_mut(win) {
            v.art = None;
        }
        self.redraw = true;
    }
    fn invalidate_all(&mut self) {
        for v in self.views.values_mut() {
            v.art = None;
        }
        self.redraw = true;
    }
    fn windows(&self) -> &[Value] {
        array(&self.data["layout"]["windows"])
    }
    fn spec(&self, id: &str) -> &Value {
        self.windows()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or(&Value::Null)
    }
    fn spec_mut(&mut self, id: &str) -> Option<&mut Value> {
        self.data["layout"]["windows"]
            .as_array_mut()?
            .iter_mut()
            .find(|v| v["id"] == id)
    }
    fn group(&self, id: &str) -> &Value {
        array(&self.data["groups"])
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or(&Value::Null)
    }
    fn item(&self, id: &str) -> &Value {
        if id == BIN {
            return &self.bin;
        }
        if let Some(item) = self.collection_item(id) {
            return item;
        }
        array(&self.data["groups"])
            .iter()
            .flat_map(|g| array(&g["items"]))
            .find(|i| i["id"] == id)
            .unwrap_or(&Value::Null)
    }
    fn list_paths(&self) -> Vec<String> {
        if let Some(rows) = self.collection_selection() {
            return rows
                .iter()
                .filter(|r| widgets::usable(r))
                .map(|row| strval(row, "path").to_owned())
                .collect();
        }
        if let Some(order) = self.filtered_selection() {
            let mut seen = HashSet::new();
            return order
                .items
                .iter()
                .filter(|entry| self.selected.contains(entry.key()))
                .filter_map(|entry| entry.item["path"].as_str())
                .filter(|path| !path.is_empty() && seen.insert(*path))
                .map(str::to_owned)
                .collect();
        }
        let mut out = vec![];
        let mut seen = HashSet::new();
        for i in array(&self.data["groups"])
            .iter()
            .flat_map(|g| array(&g["items"]))
        {
            if self.selected.contains(strval(i, "id"))
                && let Some(path) = i["path"].as_str()
                && seen.insert(path)
            {
                out.push(path.into());
            }
        }
        out
    }
    fn active(&self, id: &str) -> &str {
        if let Some(group) = self.visit.as_ref().and_then(|v| v.tabs.get(id)) {
            return group;
        }
        strval(self.spec(id), "selectedGroupId")
    }
    fn hidden(&self) -> bool {
        self.visit.is_none() && self.data["hidden"] == true
    }
    fn adopt(&mut self, mut state: Value) {
        if !state["groups"].is_array() {
            return;
        }
        if state["layout"].get("windows").is_none() {
            state["layout"]["windows"] = json!([]);
        }
        self.keep_search_pages(&mut state);
        if self.data == state {
            return;
        }
        let keys: HashSet<_> = array(&state["groups"])
            .iter()
            .flat_map(|g| array(&g["items"]))
            .map(|i| strval(i, "id"))
            .collect();
        self.selected
            .retain(|k| k == BIN || keys.contains(k.as_str()) || widgets::collection_key(k));
        self.views.retain(|id, _| {
            array(&state["layout"]["windows"])
                .iter()
                .any(|v| v["id"] == *id)
        });
        self.activity.adopt(&self.data, &state, Instant::now());
        self.data = state;
        self.reschedule_widgets();
        self.check_item_tip();
        self.weather
            .configure(array(&self.data["layout"]["windows"]));
        if let Some(v) = self.visit.as_ref()
            && !v.board.is_empty()
            && !crate::weather::is_widget(self.spec(&v.board))
            && !desktop_data::utility_card(self.spec(&v.board))
            && (!self.spec(&v.board).is_object()
                || !array(&self.spec(&v.board)["ids"])
                    .iter()
                    .any(|g| g == self.active(&v.board)))
        {
            self.dismiss_visit(false);
        }
        self.reconcile_selection();
        self.reindex_art();
        self.invalidate_all();
    }
    fn receive(&mut self, mut message: Value) {
        let id = message["id"].as_u64().unwrap_or(0);
        let Some(reply) = self.waiting.remove(&id) else {
            return;
        };
        let err = message["error"].as_str().map(str::to_owned);
        let mut data = message["data"].take();
        if matches!(reply, Reply::ShortcutHint) {
            self.accept_target(id, data);
            return;
        }
        if matches!(reply, Reply::Children) {
            self.folder_ready(id, data, err);
            return;
        }
        if matches!(reply, Reply::NativeDrag) && self.native_drag == Some(id) {
            self.native_drag = None;
        }
        if let Reply::Icons(batch) = reply {
            self.icons_arrived(batch, data);
            return;
        }
        if let Reply::Bin = reply {
            if let Some(img) = data["image"].as_str().and_then(Bitmap::decode)
                && (self.bin["count"] != data["count"] || !self.icons.images.contains_key(BIN))
            {
                self.bin["count"] = data["count"].clone();
                self.icons.images.insert(BIN.into(), img);
                self.tiles.remove(BIN);
                self.redraw = true;
            }
            return;
        }
        if matches!(reply, Reply::Listing) {
            self.loading = false;
        }
        if matches!(reply, Reply::Save | Reply::Edit | Reply::Added(_)) {
            self.writing = false;
        }
        if matches!(reply, Reply::Preview) {
            self.preview = false;
        }
        if matches!(reply, Reply::EmptyBin | Reply::PrepareBin) {
            self.bin_busy = false;
        }
        if let Some(error) = err {
            if self.selected.iter().any(|id| id.starts_with("stash:")) {
                self.stash.refresh();
            }
            if matches!(reply, Reply::Listing) && !self.ready {
                self.exit = true;
            }
            if matches!(reply, Reply::Save | Reply::Edit | Reply::Added(_)) {
                self.edit.clear();
            }
            if !matches!(reply, Reply::Listing) {
                self.load();
            }
            self.note(error);
            self.flush();
            return;
        }
        match reply {
            Reply::ActivityFolder(win) => {
                if let Some(path) = data.as_str().filter(|s| !s.is_empty())
                    && self.spec(&win)["kind"] == "activity"
                {
                    self.feed.bind(&win, path);
                    self.reschedule_widgets();
                }
            }
            Reply::Place(id, at) => {
                if let Some(place) = crate::weather::Place::from(&data) {
                    self.set_weather(&id, at, place);
                }
            }
            Reply::Listing => {
                if self.edit.is_empty() && !self.dragging && !self.foreign {
                    self.adopt(data);
                } else {
                    self.refresh = Some(Instant::now() + Duration::from_millis(180));
                }
            }
            Reply::Save => self.data["revision"] = data["revision"].take(),
            Reply::Edit => self.adopt(data),
            Reply::Added(win) => {
                let key = strval(&data, "addedId").to_owned();
                self.adopt(data);
                if !key.is_empty() {
                    self.add_tab(win, key);
                }
            }
            Reply::Retarget(group_id) => {
                if let Some(path) = data.as_str().filter(|p| !p.is_empty()) {
                    self.edit(
                        json!({"action":"editGroup","id":group_id,"path":path}),
                        Reply::Edit,
                    )
                }
            }
            Reply::Folder(win) => {
                if let Some(path) = data.as_str().filter(|s| !s.is_empty()) {
                    self.edit(json!({"action":"addGroup","path":path}), Reply::Added(win));
                }
            }
            Reply::Text(what) => {
                if let Some(s) = data.as_str() {
                    self.submit_text(what, s.trim());
                }
            }
            Reply::Files => {
                self.next_bin = Instant::now();
                if data["failed"].as_array().is_some_and(|v| !v.is_empty()) {
                    self.note(t(
                        "部分项目未能移入回收站。",
                        "Some items could not be recycled.",
                    ));
                }
                self.load();
            }
            Reply::Action if data["shortcutRecycled"] == true => {
                self.next_bin = Instant::now();
                self.load();
            }
            Reply::PrepareBin => self.confirm_bin(data),
            Reply::EmptyBin => {
                self.next_bin = Instant::now();
                let count = data["succeeded"].as_u64().unwrap_or_default();
                self.note(crate::i18n::fmt!("已清理 {count} 项","Cleared {count} items";count));
            }
            _ => {}
        }
        self.flush();
    }
    fn tick(&mut self, now: Instant) {
        if self.hint_at.is_some_and(|by| now >= by) {
            self.hint_at = None;
            self.begin_item_tip();
            self.redraw = true;
        }
        self.apply_search_pages();
        self.tick_fold(now);
        self.tick_folders(now);
        self.tick_arrivals(now);
        if self.icons.retry_at.is_some_and(|t| now >= t) {
            self.icons.retry_at = None;
            if !self.hidden() {
                self.redraw = true;
            }
        }
        if self.refresh.is_some_and(|at| now >= at) {
            self.load();
        }
        if self.notice.as_ref().is_some_and(|(_, at)| now >= *at) {
            self.notice = None;
            self.redraw = true;
        }
        if self.next_bin <= now {
            self.next_bin = now + Duration::from_secs(45);
            if !self.hidden() {
                self.send(json!({"op":"binStatus"}), Reply::Bin);
            }
        }
        if self.tab_wait.as_ref().is_some_and(|(at, _)| now >= *at)
            && let Some((_, Hit::Tab(w, g))) = self.tab_wait.take()
        {
            let previous = self.active(&w).to_owned();
            self.visited.entry(w.clone()).or_insert(previous);
            self.switch(&w, &g, false);
        }
    }
}

fn child(mut cmd: Command, input: Option<&Value>) -> Result<Value> {
    use std::process::Child;
    let mut proc: Child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    unsafe {
        AllowSetForegroundWindow(proc.id());
    }
    if let Some(body) = input {
        proc.stdin
            .take()
            .ok_or_else(invalid)?
            .write_all(&serde_json::to_vec(body).map_err(|_| invalid())?)
            .map_err(|e| e.to_string())?;
    }
    let out = proc.wait_with_output().map_err(|e| e.to_string())?;
    let answer: Value = serde_json::from_slice(&out.stdout).map_err(|_| invalid())?;
    if !out.status.success() && answer["cancelled"] != true && !answer.is_null() {
        return Err(invalid());
    }
    Ok(answer)
}
pub(super) fn prompt(args: &Value) -> Result<Value> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.arg("--desktop-text");
    Ok(child(cmd, Some(args))?
        .get("value")
        .cloned()
        .unwrap_or_default())
}
pub(super) fn choose(args: &Value, roots: &[String]) -> Result<Value> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args(["--pick-folder", "--json", "--no-dialog"]);
    if let Some(folder) = args["path"]
        .as_str()
        .filter(|s| !s.is_empty() && Path::new(s).is_dir())
    {
        cmd.args(["--initial-dir", folder]);
    }
    for r in roots {
        cmd.args(["--index-root", r]);
    }
    let data = child(cmd, None)?;
    Ok(data
        .get("paths")
        .and_then(|a| a.get(0))
        .cloned()
        .unwrap_or_default())
}

impl Scene {
    fn spec_screen(&self, s: &Value) -> usize {
        let n = s["board"]["screen"].as_u64().unwrap_or(0) as usize;
        if n < self.screens.len() { n } else { 0 }
    }
    fn effective_spec(&self, spec: &Value) -> Value {
        let mut v = spec.clone();
        for k in [
            "view",
            "density",
            "opacity",
            "windowLocked",
            "itemOrderLocked",
        ] {
            if v[k].is_null() {
                v[k] = self.data["layout"][k].clone();
            }
        }
        if let Some(panel) = &self.visit {
            let id = strval(spec, "id");
            v["selectedGroupId"] = self.active(id).into();
            v["temporary"] = true.into();
            v["widgetIndex"] = self
                .windows()
                .iter()
                .position(|w| w["id"] == panel.board)
                .unwrap_or(0)
                .into();
            v["widgetCount"] = self.windows().len().into();
            v["windowLocked"] = true.into();
            v["autoFold"] = false.into();
            v["opacity"] = 0.95.into();
        }
        v
    }
    fn panel_bounds(&self, spec: &Value) -> (Rect, f32) {
        if let Some(p) = &self.visit {
            return (p.bounds, self.screens[0].scale);
        }
        let m = self.screens[self.spec_screen(spec)];
        let mut bounds = self
            .moving
            .as_ref()
            .filter(|(id, _)| spec["id"] == *id)
            .map_or_else(|| m.panel(spec), |(_, r)| *r);
        if self.folded(strval(spec, "id")) {
            bounds.h = bounds.h.min(board::header_height(m.scale));
        }
        (bounds, m.scale)
    }
    fn resize(&mut self, g: &Value) -> Result<()> {
        let monitors = layout::displays(g, self.hwnd);
        if monitors.is_empty() {
            return Err(msg_error());
        }
        let size = (
            g["width"].as_i64().unwrap_or_default() as i32,
            g["height"].as_i64().unwrap_or_default() as i32,
        );
        if self.size != size || self.screens != monitors {
            self.size = size;
            self.screens = monitors;
            self.reset_folders();
            self.moving = None;
            self.tiles.clear();
            self.invalidate_all();
        }
        Ok(())
    }
    // Only a detached QA instance may export its own transparent DIB.
    // The file names and location never come from a window message.
    fn probe(&self, canvas: &Canvas, n: isize) {
        let Some(dir) = self
            .qa
            .as_ref()
            .filter(|_| self.scoped && (1..=9999).contains(&n))
        else {
            return;
        };
        let png = dir.join(format!("desktop-frame-{n}.png"));
        if canvas.save_frame(&png).is_err() {
            return;
        }
        let hits:Vec<_>=self.hits.iter().map(|(r,h)|{
            let kind=match h{Hit::Header(_)=>"header", Hit::Body(_)=>"body",Hit::Resize(_)=>"resize",Hit::Item(..)=>"item",Hit::Tool(..)=>"tool",Hit::Tab(..)=>"tab",Hit::Branch(_,_,None)=>"flyout",Hit::Branch(_,_,Some(_))=>"child"};
            json!({"x":r.x,"y":r.y,"w":r.w,"h":r.h,"kind":kind,"window":h.window(),"group":h.group(),"id":h.key(),"tool":if let Hit::Tool(_,tool)=h{*tool}else{""}})
        }).collect();
        let windows:Vec<_>=self.windows().iter().map(|s|{
            let (b,_)=self.panel_bounds(s);
            let id=strval(s,"id");
            json!({"id":id,"x":b.x,"y":b.y,"w":b.w,"h":b.h,"active":self.active(id),"scroll":self.views.get(id).map(|v|v.scroll),
                "kind":s["kind"],"path":s["path"],"ruleId":s["ruleId"],"enabled":self.feed.rule(id).and_then(|r|r["enabled"].as_bool()),"rows":self.collection_rows(id),"status":if s["kind"]=="activity"{self.feed.status(id)}else{""},
                "folded":self.folded(id),"new":array(&s["ids"]).iter().filter_map(Value::as_str).map(|k|self.activity.count(k)).sum::<usize>(),
                "downloading":array(&s["ids"]).iter().filter_map(Value::as_str).map(|k|self.activity.downloads(k)).sum::<usize>()})
        }).collect();
        let (width, height) = if self.visit.is_some() {
            (self.screens[0].area.w, self.screens[0].area.h)
        } else {
            self.size
        };
        let info = json!({"hits":hits,"windows":windows,"width":width,"height":height,"scale":self.screens[0].scale,
            "temporary":self.visit.is_some(),"visibleWidget":self.visit.as_ref().map(|v|&v.board),
            "dragAction":self.drag_hint().map(|(label,_,_)|label),
            "weather":self.weather_diagnostics(),
            "monitor":self.feed.diagnostics(),
            "shelf":self.stash.rows().iter().map(|r|json!({"id":r["id"],"missing":r["missing"]})).collect::<Vec<_>>(),
            "timerAlerts":self.timers.alerts,"notice":self.notice.as_ref().map(|n|&n.0),
            "tooltip":self.item_tip.as_ref().and_then(item_tip::Card::probe),
            "depth":self.cascade.len(),"isHover":self.hover.is_some(),
            "pins":array(&self.data["groups"]).iter().filter(|g|g["kind"]=="search").map(|g|json!({"id":g["id"],"loaded":g["loaded"],"count":array(&g["items"]).len(),"more":g["more"]})).collect::<Vec<_>>(),
            "hidden":self.hidden(),"selected":self.selected,"revision":self.data["revision"],
            "boardItems":self.board_items,"boardResolved":self.board_resolved,
            "desktopItems":if self.hidden()||self.visit.is_some(){0}else{self.grid.assigned.len()},"desktopResolved":self.desk_resolved});
        if let Ok(mut f) = std::fs::File::create_new(dir.join(format!("desktop-frame-{n}.json"))) {
            let _ = serde_json::to_writer(&mut f, &info);
        }
    }
}
fn sandbox_geometry(host: &tao::window::Window) -> Value {
    let s = host.inner_size();
    let work = json!({"x":0,"y":0,"width":s.width,"height":s.height});
    json!({"width":s.width,"height":s.height,"monitors":[{"primary":true,"work":work}]})
}
pub(super) fn run(
    event_loop: EventLoop<Signal>,
    proxy: Proxy,
    session: surface::Session,
    tx: mpsc::SyncSender<Value>,
    roots: Vec<String>,
    storage: PathBuf,
    scoped: bool,
) -> Result<()> {
    let sandbox = if scoped {
        Some(
            WindowBuilder::new()
                .with_title(t("青屿桌面", "FileSkiff desktop"))
                .with_visible(false)
                .with_focused(false)
                .with_drag_and_drop(false)
                .with_inner_size(LogicalSize::new(1120., 710.))
                .build(&event_loop)
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let parent = match &sandbox {
        Some(mock) => mock.hwnd(),
        None => desktop_host::parent()?,
    };
    let window = WindowBuilder::new()
        .with_title(t("青屿桌面", "FileSkiff desktop"))
        .with_visible(false)
        .with_focused(false)
        .with_drag_and_drop(false)
        .with_skip_taskbar(true)
        .with_maximizable(false)
        .with_minimizable(false)
        .with_resizable(false)
        .with_parent_window(parent)
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let registration = crate::module_status::register(
        window.hwnd(),
        &storage,
        crate::module_status::Role::Desktop,
    );
    let shell = if scoped {
        None
    } else {
        Some(desktop_host::Host::attach(window.hwnd())?)
    };
    let weather_proxy = proxy.clone();
    let weather_online = !scoped
        || (std::env::var("FILESKIFF_DESKTOP_QA").as_deref() == Ok("1")
            && std::env::var("FILESKIFF_WEATHER_QA").as_deref() == Ok("online"));
    let canvas = Canvas::attach(window.hwnd(), move |data| {
        if !files::drag::active() {
            let _ = proxy.send_event(Signal::Drop(data));
        }
    })?;
    let qa = (scoped && std::env::var("FILESKIFF_DESKTOP_QA").as_deref() == Ok("1"))
        .then(|| storage.clone());
    let mut s = Scene::new(tx, scoped, canvas.hwnd(), qa);
    s.stash.set_roots(&roots);
    s.tips_enabled = crate::preferences::saved_tips(&storage);
    let mut hotkey = crate::widget_shortcut::Binding::new(window.hwnd());
    let mut wallpaper = crate::desktop_canvas::wallpaper::Binding::default();
    let test_wallpaper =
        s.qa.is_some() && std::env::var("FILESKIFF_WALLPAPER_QA").as_deref() == Ok("1");
    let mut passthrough = None;
    let keys_allowed =
        !scoped || (s.qa.is_some() && std::env::var("FILESKIFF_WIDGET_QA").as_deref() == Ok("1"));
    let start = Instant::now();
    let mut next = start;
    let mut present = None;
    let mut idle_deadline = None;
    event_loop.run(move |event, _, flow| {
        let shutdown = || {
            let _ = &registration;
            canvas.hide();
            if let Some(shell) = &shell {
                shell.restore();
            }
        };
        let now = Instant::now();
        if matches!(&event, Event::LoopDestroyed) {
            shutdown();
            return;
        }
        let heartbeat = now >= next;
        if heartbeat {
            next = now + Duration::from_millis(750);
            if !session.alive() || (!s.ready && start.elapsed() > Duration::from_secs(16)) {
                s.exit = true;
            }
            if !s.exit {
                let geo = match (&shell, &sandbox) {
                    (Some(host), _) => host.refresh(),
                    (_, Some(mock)) => Ok(sandbox_geometry(mock)),
                    _ => Err(msg_error()),
                };
                if geo
                    .and_then(|v| {
                        if s.visit.is_none() {
                            s.resize(&v)
                        } else {
                            Ok(())
                        }
                    })
                    .and_then(|_| canvas.fit(s.ready))
                    .is_err()
                {
                    s.exit = true;
                }
            }
        }
        if !s.exit {
            match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested | WindowEvent::Destroyed,
                    ..
                } => s.exit = true,
                Event::WindowEvent {
                    event: WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. },
                    ..
                } => next = now,
                Event::UserEvent(signal) => match signal {
                    Signal::Weather(result) => {
                        s.weather.finish(*result, crate::weather::now());
                        s.redraw_weather();
                    }
                    Signal::Matches(page) => {
                        s.incoming.insert(page.id.clone(), page);
                    }
                    Signal::Summon(h, detail) => {
                        if s.ready
                            && hotkey.accepts(h, detail)
                            && let Err(e) = s.summon(summon::Origin::current())
                        {
                            s.note(e)
                        }
                    }
                    Signal::Background(h, message, pt) => {
                        let msg = (message & 65535) as u32;
                        if let Some(v) = s.visit.as_ref() {
                            if h == s.hwnd && msg == WM_APP + 291 {
                                s.probe(&v.canvas, pt)
                            } else if h == s.hwnd && s.ready {
                                s.visit_input(
                                    msg,
                                    (message >> 16) & 65535,
                                    pt,
                                    ((message as u64) >> 32) as i16,
                                );
                            } else if h == window.hwnd() && msg == WM_LBUTTONDOWN {
                                s.dismiss_visit(false)
                            }
                        } else if h != window.hwnd() && h != canvas.hwnd() {
                            // Ignore events queued by an already destroyed temporary window.
                        } else if msg == WM_APP + 291 {
                            s.probe(&canvas, pt);
                        } else if s.ready {
                            s.input(
                                msg,
                                (message >> 16) & 65535,
                                pt,
                                ((message as u64) >> 32) as i16,
                            );
                        }
                    }
                    Signal::Toggle => {
                        if s.ready {
                            s.dismiss_visit(true);
                            s.finish_visit();
                            s.toggle()
                        }
                    }
                    Signal::Reload => {
                        hotkey.retry_failed();
                        s.tips_enabled = crate::preferences::saved_tips(&storage);
                        s.cancel_item_tip();
                        i18n::select(
                            crate::preferences::saved_language(&storage)
                                .unwrap_or(i18n::FOLLOW_SYSTEM),
                        );
                        registration.refresh();
                        s.bin["title"] = t("回收站", "Recycle Bin").into();
                        s.load();
                        s.invalidate_all();
                    }
                    Signal::Dirty => {
                        s.refresh.get_or_insert(now + Duration::from_millis(160));
                    }
                    Signal::Reply(data) => s.receive(data),
                    Signal::Drop(drop) => {
                        if s.ready && s.visit.is_none() {
                            s.external(drop)
                        }
                    }
                    Signal::Drag(id, drag) => {
                        if s.native_drag == Some(id)
                            && s.dragging
                            && files::drag::held(s.hwnd)
                            && (s.visit.is_some() || files::drag::outside(s.hwnd, false))
                        {
                            s.clear_drag();
                            if let Some(v) = &s.visit {
                                let result = drag.start_with(s.hwnd, || v.hide(true));
                                s.dismiss_visit(true);
                                if let Err(e) = result {
                                    s.note(e)
                                }
                            } else if let Err(e) = drag.start(s.hwnd) {
                                s.note(e)
                            }
                        }
                    }
                    Signal::BinProgress(progress) => {
                        use crate::files::bin::Phase;
                        if s.bin_busy {
                            let title = match progress.phase {
                                Phase::Checking => t("正在核对…", "Checking…"),
                                Phase::Processing => {
                                    t("正在清空回收站…", "Emptying the Recycle Bin…")
                                }
                                Phase::Verifying => t("正在核实操作结果…", "Verifying the result…"),
                            };
                            let mut text =
                                format!("{title}   {} / {}", progress.position, progress.total);
                            let done = progress.processed;
                            if done.count > 0 && (done.bytes > 0 || done.unknown == 0) {
                                let lower = if done.unknown > 0 { "≥ " } else { "" };
                                text.push_str(&format!(
                                    " · {lower}{}",
                                    crate::native_picker::format_file_bytes(done.bytes)
                                ));
                            }
                            s.note(text);
                        }
                    }
                },
                _ => {}
            }
            if (!scoped || test_wallpaper) && !s.data.is_null() {
                let enabled = s.data["layout"]["wallpaperInput"] != false;
                if heartbeat || passthrough != Some(enabled) {
                    if wallpaper.apply(&canvas, enabled, scoped).is_err() {
                        s.exit = true;
                    }
                    passthrough = Some(enabled);
                }
            }
            if keys_allowed && !s.data.is_null() {
                let key = strval(&s.data["layout"], "widgetShortcut");
                hotkey.sync(key);
                if s.visit.is_some() && key.is_empty() {
                    s.dismiss_visit(true)
                }
            }
            s.tick(now);
            s.tick_widgets(now, &storage, &roots, &session);
            s.finish_visit();
            if s.weather.check_due(heartbeat) {
                s.start_weather(&storage, &weather_proxy, weather_online);
            }
            if s.stop_requested {
                s.stop_requested = false;
                if let Err(e) = session.stop() {
                    s.note(e);
                }
            }
            if s.redraw && !s.data.is_null() {
                let due = *idle_deadline.get_or_insert(now);
                if now >= due {
                    let pop = s.visit.as_ref().map(|v| v.canvas.clone());
                    if s.paint(pop.as_deref().unwrap_or(&canvas)).is_err() {
                        if pop.is_some() {
                            s.dismiss_visit(true);
                            s.finish_visit();
                            idle_deadline = None;
                        } else {
                            s.exit = true;
                        }
                    } else {
                        if pop.is_some() {
                            s.show_visit();
                            s.finish_visit();
                        }
                        idle_deadline = None;
                        if !s.ready {
                            present.get_or_insert(now + Duration::from_millis(280));
                        }
                    }
                }
            }
            if !s.exit
                && !s.ready
                && present.is_some_and(|by| {
                    now >= by
                        || (s.board_items == s.board_resolved
                            && s.desk_resolved >= s.grid.assigned.len())
                        || s.hidden()
                })
            {
                let prepared = if let Some(host) = &shell {
                    host.show()
                } else {
                    if let Some(mock) = &sandbox {
                        mock.set_visible(true);
                    }
                    window.set_visible(true);
                    Ok(())
                };
                if !session.alive()
                    || prepared
                        .and_then(|_| canvas.fit(true))
                        .and_then(|_| session.ready(window.hwnd()))
                        .is_err()
                {
                    s.exit = true;
                } else {
                    s.ready = true;
                    present = None;
                }
            }
        }
        if s.exit {
            shutdown();
            *flow = ControlFlow::Exit;
            return;
        }
        let wake = [
            s.next_cards,
            s.next_countdown,
            s.hint_at,
            s.cascade.deadline(),
            s.fold_deadline(),
            s.activity.deadline(),
            s.refresh,
            s.icons.retry_at,
            s.notice.as_ref().map(|t| t.1),
            s.tab_wait.as_ref().map(|t| t.0),
            present,
            idle_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(next);
        *flow = ControlFlow::WaitUntil(next.min(wake));
    })
}
