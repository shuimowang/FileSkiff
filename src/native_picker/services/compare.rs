//! Folder comparison uses opaque session IDs and single-use plans. The review
//! is immutable and a distinct user gesture is required to start copying.
use super::*;
use crate::files::compare::request;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) struct Comparison {
    folders: [Entity<InputState>; 2],
    query: Entity<InputState>,
    snapshot: Value,
    page: Value,
    plan: Value,
    receipt: Value,
    progress: Value,
    job: Option<String>,
    filter: &'static str,
    dir: &'static str,
    policy: &'static str,
    selected: BTreeSet<u64>,
    local: usize,
}
const LOCAL: usize = 100;
fn label(name: &str) -> &'static str {
    match name {
        "all" => t("全部", "All"),
        "left" => t("仅左侧", "Left only"),
        "right" => t("仅右侧", "Right only"),
        "different" => t("不同", "Different"),
        "pending" => t("待核对", "Unchecked"),
        "same" => t("相同", "Same"),
        "blocked" => t("无法同步", "Blocked"),
        "time" => t("时间不同", "Times differ"),
        "unverified" => t("未核对内容", "Not verified"),
        "conflict" => t("名称冲突", "Conflict"),
        "ltr" => t("左 → 右", "L → R"),
        "rtl" => t("右 → 左", "R → L"),
        "new" => t("仅补缺失项", "Missing only"),
        "keepBoth" => t("同名保留两份", "Keep both"),
        "update" => t("更新并保留旧版", "Update and keep old"),
        _ => "—",
    }
}
fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_default()
}
impl Comparison {
    pub(super) fn in_review(&self) -> bool {
        !self.plan.is_null()
    }

    pub(super) fn new(
        current: &str,
        other: Option<(String, bool)>,
        w: &mut Window,
        cx: &mut Context<Panel>,
    ) -> Self {
        let (other, right) = other.unwrap_or_default();
        let mut paths = [current.to_string(), other];
        if right {
            paths.swap(0, 1)
        }
        Self {
            folders: paths.map(|path| cx.new(|cx| InputState::new(w, cx).default_value(path))),
            query: field(w, cx, t("筛选相对路径", "Filter by path")),
            snapshot: Value::Null,
            page: Value::Null,
            plan: Value::Null,
            receipt: Value::Null,
            progress: Value::Null,
            job: None,
            local: 0,
            filter: "all",
            policy: "new",
            dir: if right { "rtl" } else { "ltr" },
            selected: Default::default(),
        }
    }
    pub(super) fn release(&mut self) {
        if let Some(id) = self.snapshot["session"].as_str() {
            let _ = request(&json!({"action":"release","session":id}));
        }
        self.snapshot = Value::Null;
        self.page = Value::Null;
        self.plan = Value::Null;
        self.receipt = Value::Null;
        self.selected.clear();
        self.filter = "all";
        self.policy = "new";
        self.local = 0;
    }
    fn criteria(&self) -> Value {
        json!({"session":self.snapshot["session"],"dir":self.dir,"policy":self.policy})
    }
    fn page_args(&self, offset: u64, cx: &App) -> Value {
        let mut args = self.criteria();
        args["action"] = "page".into();
        args["offset"] = offset.into();
        args["filter"] = self.filter.into();
        args["query"] = value(&self.query, cx).into();
        args
    }
    fn entries(&self) -> (&[Value], usize, usize, usize) {
        for data in [&self.receipt, &self.plan] {
            if !data.is_null() {
                let entries = array(data, "entries");
                let at = self.local.min(entries.len());
                return (
                    &entries[at..(at + LOCAL).min(entries.len())],
                    at,
                    entries.len(),
                    LOCAL,
                );
            }
        }
        (
            array(&self.page, "entries"),
            num(&self.page, "offset") as usize,
            num(&self.page, "total") as usize,
            num(&self.page, "size") as usize,
        )
    }
}
impl Drop for Comparison {
    fn drop(&mut self) {
        self.release()
    }
}
fn folder_label(i: usize) -> &'static str {
    if i == 0 {
        t("左侧文件夹", "Left folder")
    } else {
        t("右侧文件夹", "Right folder")
    }
}
fn meta(item: &Value, p: Palette) -> Div {
    let line = col().gap_0().w(px(137.)).flex_shrink_0();
    if item.is_null() {
        return line.child(note("—", p));
    }
    let size = if item["directory"] == true {
        t("文件夹", "Folder").to_owned()
    } else {
        bytes(num(item, "size"))
    };
    line.child(div().text_color(p.ink).child(size))
        .child(note(data::modified(item["modified"].as_i64()), p).text_size(px(12.)))
}
fn checked_roots(roots: &[String], args: &Value) -> Result<(), String> {
    if roots.is_empty() {
        return Ok(());
    }
    for key in ["left", "right"] {
        let path = std::fs::canonicalize(string(args, key)).map_err(|e| e.to_string())?;
        if !roots
            .iter()
            .any(|root| std::fs::canonicalize(root).is_ok_and(|r| path.starts_with(r)))
        {
            return Err(t("目录不在当前范围内。", "Folder outside the current scope.").into());
        }
    }
    Ok(())
}
fn operation(session: &Session, args: Value) -> Result<Value, String> {
    match string(&args, "action") {
        "choose" => pick_folder(session, string(&args, "folder")),
        "scan" => {
            checked_roots(&session.roots, &args)?;
            request(&args)
        }
        _ => request(&args),
    }
}
impl Panel {
    fn cancel_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = &self.comparison.job {
            let _ = request(&json!({"action":"cancel","job":job}));
            self.comparison.progress["cancelled"] = true.into();
            cx.notify()
        }
    }
    pub(super) fn comparison_escape(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if e.is_held {
            return true;
        }
        if self.pending {
            self.cancel_compare(cx);
            return true;
        }
        if !self.comparison.plan.is_null() {
            self.back_to_rows(cx);
            return true;
        }
        false
    }
    fn back_to_rows(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.comparison.plan = Value::Null;
        self.comparison.local = 0;
        self.error.clear();
        self.scroll = ScrollHandle::new();
        cx.notify()
    }
    fn compare_request(&mut self, mut args: Value, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.focus.focus(w, cx);
        self.pending = true;
        self.hint.clear();
        self.error.clear();
        let cmd = string(&args, "action").to_string();
        let side = num(&args, "side") as usize;
        if cmd == "scan" || cmd == "sync" {
            let token = format!("gpui-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            args["job"] = json!(token);
            self.comparison.job = Some(token.clone());
            self.comparison.progress = Value::Null;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    let Ok(continue_poll) = this.update(cx, |s, cx| {
                        if s.comparison.job.as_ref() != Some(&token) {
                            return false;
                        }
                        if let Ok(v) = request(&json!({"action":"status","job":token}))
                            && v["active"] == true
                        {
                            s.comparison.progress = v;
                            cx.notify()
                        }
                        true
                    }) else {
                        break;
                    };
                    if !continue_poll {
                        break;
                    }
                }
            })
            .detach();
        }
        self.scroll = ScrollHandle::new();
        cx.notify();
        let session = self.session.clone();
        let job = cx
            .background_executor()
            .spawn(async move { operation(&session, args) });
        cx.spawn_in(w, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.pending = false;
                s.comparison.job = None;
                cx.notify();
                let response = match result {
                    Err(e) => {
                        if matches!(cmd.as_str(), "scan" | "sync" | "page") {
                            s.comparison.release()
                        }
                        return s.fail(e, cx);
                    }
                    Ok(v) => v,
                };
                let c = &mut s.comparison;
                match cmd.as_str() {
                    "choose" => {
                        if let Some(path) = response.as_str() {
                            set(&c.folders[side], path, w, cx)
                        }
                    }
                    "scan" => {
                        c.snapshot = response;
                        let args = c.page_args(0, cx);
                        s.compare_request(args, w, cx)
                    }
                    "page" => c.page = response,
                    "plan" => {
                        c.plan = response;
                        c.local = 0;
                    }
                    "sync" => {
                        c.snapshot = Value::Null;
                        c.plan = Value::Null;
                        c.page = Value::Null;
                        c.selected.clear();
                        c.receipt = response;
                        c.local = 0;
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }
    fn start_scan(&mut self, content: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let c = &mut self.comparison;
        let [left, right] = c.folders.each_ref().map(|f| value(f, cx));
        if left.is_empty() || right.is_empty() {
            return self.fail(t("请选择两个文件夹。", "Choose two folders."), cx);
        }
        c.release();
        set(&c.query, "", w, cx);
        self.compare_request(json!({"action":"scan","left":left,"right":right,"content":content,"hidden":self.session.show_hidden,"system":self.session.options.protected}),w,cx)
    }
    fn turn_page(&mut self, offset: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let c = &mut self.comparison;
        if !c.plan.is_null() || !c.receipt.is_null() {
            c.local = offset;
            self.scroll = ScrollHandle::new();
            cx.notify()
        } else {
            let args = c.page_args(offset as u64, cx);
            self.compare_request(args, w, cx);
        }
    }
    fn compare_criteria(
        &self,
        keys: &[&'static str],
        selected: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = line().gap_1().flex_wrap();
        let c = &self.comparison;
        for &key in keys {
            let count = if key == "all" {
                c.snapshot["total"].as_u64()
            } else {
                c.snapshot["counts"][key].as_u64()
            };
            let name = match count {
                Some(n) => format!("{} {n}", label(key)),
                None => label(key).to_string(),
            };
            row = row.child(
                button(key, name, p, selected == key)
                    .px_2()
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.pending {
                            return;
                        }
                        let comp = &mut s.comparison;
                        match key {
                            "ltr" | "rtl" => comp.dir = key,
                            "new" | "keepBoth" | "update" => comp.policy = key,
                            _ => comp.filter = key,
                        }
                        comp.selected.clear();
                        let args = comp.page_args(0, cx);
                        s.compare_request(args, w, cx)
                    })),
            );
        }
        row
    }
    fn compare_roots(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let c = &self.comparison;
        let mut body = col();
        for (i, field) in c.folders.iter().enumerate() {
            body=body.child(line().child(input(field,folder_label(i),p))
        .child(button(("choose",i),t("浏览…","Browse…"),p,false).on_click(cx.listener(move |s,_,w,cx|{
           s.compare_request(json!({"action":"choose","side":i,"folder":value(&s.comparison.folders[i],cx)}),w,cx)
        }))));
        }
        body.child(
            card(p)
                .child(caption(t("快速比较", "Quick compare")))
                .child(note(
                    t(
                        "快速比较不会核对同大小文件的内容。",
                        "Quick compare skips the contents of equal-size files.",
                    ),
                    p,
                ))
                .child(caption(t("核对文件内容", "Compare contents")))
                .child(note(
                    t(
                        "已核对文件可在同步前预览清单，不会删除目标中的其他文件。",
                        "Preview the copy list before syncing. Other destination files are kept.",
                    ),
                    p,
                )),
        )
    }
    fn compare_controls(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let c = &self.comparison;
        let mut root = col().gap_2();
        let dir = self.compare_criteria(&["ltr", "rtl"], c.dir, p, cx);
        let policy = self.compare_criteria(&["new", "keepBoth", "update"], c.policy, p, cx);
        let filters = self.compare_criteria(
            &[
                "all",
                "left",
                "right",
                "different",
                "pending",
                "same",
                "blocked",
            ],
            c.filter,
            p,
            cx,
        );
        let query = line()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(input_field(Input::new(&c.query), p)),
            )
            .child(
                button("compare-filter", t("筛选", "Filter"), p, false).on_click(cx.listener(
                    |s, _, w, cx| {
                        if !s.pending {
                            s.comparison.selected.clear();
                            let args = s.comparison.page_args(0, cx);
                            s.compare_request(args, w, cx);
                        }
                    },
                )),
            );
        root = root
            .child(
                line()
                    .flex_wrap()
                    .child(dir)
                    .child(div().flex_1())
                    .child(policy),
            )
            .child(filters)
            .child(query);
        let all = array(&c.page, "selectable");
        let full = !all.is_empty()
            && all
                .iter()
                .filter_map(Value::as_u64)
                .all(|id| c.selected.contains(&id));
        let tools=line().child(button("eligible",if full{t("清除选择","Clear selection")}else{t("选中全部可同步项","Select eligible items")},p,full)
      .on_click(cx.listener(|s,_,_,cx|{
         if s.pending{return}
         let c=&mut s.comparison;
         let ids=array(&c.page,"selectable");
         if num(&c.page,"eligible")>num(&c.page,"maxSelection"){
            return s.fail(t("选择的项目过多，请筛选后分批同步。","Too many items selected. Filter the list and sync in smaller batches."),cx)
         }
         if ids.iter().filter_map(Value::as_u64).all(|id|c.selected.contains(&id)){c.selected.clear()}
         else{c.selected=ids.iter().filter_map(Value::as_u64).collect()}
         s.error.clear();cx.notify()
      })))
    .child(note(format!("{} / {}   ·   {}",c.selected.len(),num(&c.page,"eligible"),if c.snapshot["content"]==true{t("核对文件内容","Compare contents")}else{t("快速比较","Quick compare")}),p))
    .child(div().flex_1())
    .child(button("rescan",if c.snapshot["content"]==true{t("快速比较","Quick compare")}else{t("核对文件内容","Compare contents")},p,false).on_click(cx.listener(|s,_,w,cx|s.start_scan(s.comparison.snapshot["content"]!=true,w,cx))));
        root.child(tools)
    }

    fn paths_card(&self, p: Palette) -> Div {
        let c = &self.comparison;
        let [a, b] = if c.dir == "ltr" {
            ["left", "right"]
        } else {
            ["right", "left"]
        };
        card(p)
            .gap_1()
            .p_3()
            .child(
                line()
                    .child(note(t("来源", "Source"), p).w(px(72.)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(string(&c.snapshot, a).to_owned()),
                    ),
            )
            .child(
                line()
                    .child(note(t("目标", "Destination"), p).w(px(72.)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(string(&c.snapshot, b).to_owned()),
                    ),
            )
    }
    fn review_card(&self, p: Palette) -> Div {
        let c = &self.comparison;
        let plan = &c.plan;
        let n = num(plan, "existing");
        let text = if n == 0 {
            t(
                "仅添加缺失的项目，不修改目标目录中已有的文件。",
                "Add missing items only. Existing files stay in place.",
            )
            .to_owned()
        } else if c.policy == "keepBoth" {
            t(
                "保留原文件，同名副本自动编号。",
                "Originals stay in place. New copies get a number.",
            )
            .to_owned()
        } else {
            let mut msg = crate::i18n::fmt!("将更新 {n} 个同名文件，旧版以编号文件保留在原目录。","Update {n} files. Previous versions stay in the same folder with numbered names.";n);
            let n = num(plan, "newer");
            if n > 0 {
                msg.push(' ');
                msg.push_str(&crate::i18n::fmt!("其中 {n} 个目标文件较新。","{n} destination files are newer.";n))
            }
            msg
        };
        col()
            .child(caption(format!(
                "{}   ·   {}   ·   {}   ·   {}",
                t("预览同步", "Review sync"),
                label(c.policy),
                num(plan, "count"),
                bytes(num(plan, "bytes"))
            )))
            .child(self.paths_card(p))
            .child(note(text, p).text_color(if c.policy == "update" && n > 0 {
                p.danger
            } else {
                p.active
            }))
    }
    fn compare_rows(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let c = &self.comparison;
        let done = !c.receipt.is_null();
        let pick = c.plan.is_null() && !done;
        let (entries, _, _, _) = c.entries();
        if entries.is_empty() {
            return card(p).child(note(
                t(
                    "这两个文件夹中没有可比较的项目。",
                    "No items to compare in these folders.",
                ),
                p,
            ));
        }
        let mut table = card(p).p_2().gap_0();
        if !done {
            table = table.child(
                line()
                    .px_2()
                    .py_1()
                    .when(pick, |d| d.child(div().w(px(20.)).flex_none()))
                    .child(
                        note(t("名称和位置", "Name and location"), p)
                            .min_w_0()
                            .flex_1(),
                    )
                    .child(note(t("左侧", "Left"), p).w(px(137.)).flex_none())
                    .child(note(t("状态", "Status"), p).w(px(106.)).flex_none())
                    .child(note(t("右侧", "Right"), p).w(px(137.)).flex_none()),
            )
        }
        for (index, row) in entries.iter().enumerate() {
            let id = num(row, "id");
            let eligible = pick && row["eligible"] == true;
            let selected = pick && c.selected.contains(&id);
            let text = if done {
                if row["ok"] == true {
                    t("已完成", "Completed")
                } else {
                    t("失败", "Failed")
                }
            } else {
                label(string(row, "status"))
            };
            let mut detail = col()
                .gap_0()
                .flex_1()
                .child(div().child(string(row, "path").to_owned()));
            for key in ["reason", "error", "output", "retained"] {
                if !string(row, key).is_empty() {
                    detail = detail.child(note(string(row, key).to_owned(), p))
                }
            }
            let mut r = line()
                .id(("sync-row", index))
                .p_2()
                .border_t_1()
                .border_color(p.divider);
            if eligible {
                r=r.cursor_pointer().bg(if selected{p.selected}else{p.group}).hover(move|h|h.bg(if selected{p.soft}else{p.over}))
            .on_click(cx.listener(move|s,_,_,cx|{
               if s.pending{return;}
               let m=&mut s.comparison;
               if !m.selected.remove(&id){
                  if m.selected.len()>=num(&m.page,"maxSelection") as usize{return s.fail(t("选择的项目过多，请筛选后分批同步。","Too many items selected. Filter the list and sync in smaller batches."),cx)}
                  m.selected.insert(id);
               }
               s.error.clear();cx.notify()
            }));
            }
            if pick {
                r =
                    r.child(div().w(px(20.)).flex_none().child(if eligible {
                        glyph(if selected { "\u{e73d}" } else { "\u{e739}" })
                            .text_color(if selected { p.active } else { p.subtle })
                    } else {
                        div()
                    }));
            }
            r = r.child(detail);
            if !done {
                r = r.child(meta(&row["left"], p))
            }
            r = r.child(note(text, p).w(px(106.)).flex_shrink_0().text_color(
                if row["ok"] == false || matches!(string(row, "status"), "blocked" | "conflict") {
                    p.danger
                } else if eligible || row["ok"] == true {
                    p.active
                } else {
                    p.dim
                },
            ));
            if !done {
                r = r.child(meta(&row["right"], p))
            }
            table = table.child(r)
        }
        table
    }
    pub(super) fn compare_view(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        let c = &self.comparison;
        let mut tools = line();
        if c.job.is_some() {
            let v = &c.progress;
            let body = card(p)
                .child(caption(format!(
                    "{}   {}   ·   {}",
                    t("进行中", "In progress"),
                    num(v, "processed"),
                    bytes(num(v, "bytes"))
                )))
                .child(note(string(v, "current").to_owned(), p));
            tools = tools.child(
                action("cancel-compare", t("取消", "Cancel"), p, false)
                    .on_click(cx.listener(|s, _, _, cx| s.cancel_compare(cx))),
            );
            return (body, tools);
        }
        let done = !c.receipt.is_null();
        if c.snapshot.is_null() && !done {
            tools = tools
                .child(
                    action("quick", t("快速比较", "Quick compare"), p, false)
                        .on_click(cx.listener(|s, _, w, cx| s.start_scan(false, w, cx))),
                )
                .child(
                    action("content", t("核对文件内容", "Compare contents"), p, true)
                        .on_click(cx.listener(|s, _, w, cx| s.start_scan(true, w, cx))),
                );
            return (self.compare_roots(p, cx), tools);
        }
        let (entries, offset, total, step) = c.entries();
        if step > 0 && total > step {
            if offset > 0 {
                tools = tools.child(button("prev", "‹", p, false).on_click(
                    cx.listener(move |s, _, w, cx| s.turn_page(offset.saturating_sub(step), w, cx)),
                ))
            }
            tools = tools.child(note(
                format!("{}–{} / {total}", offset + 1, offset + entries.len()),
                p,
            ));
            if offset + step < total {
                tools =
                    tools.child(button("next", "›", p, false).on_click(
                        cx.listener(move |s, _, w, cx| s.turn_page(offset + step, w, cx)),
                    ))
            }
        }
        let mut body = col();
        if done {
            let result = &c.receipt;
            let count = num(result, "completed");
            let total = num(result, "total");
            let failed = num(result, "failed");
            let status = if result["cancelled"] == true {
                t("已取消", "Cancelled")
            } else {
                t("已完成", "Completed")
            };
            body = body
                .child(caption(format!(
                    "{}   {count} / {total}    ·   {}  {failed}",
                    status,
                    t("失败", "Failed")
                )))
                .child(note(
                    t(
                        "重新比较可查看最新差异。",
                        "Compare again to see the latest changes.",
                    ),
                    p,
                ));
            tools = tools
                .child(
                    button("again", t("重新比较", "Compare again"), p, false)
                        .on_click(cx.listener(|s, _, w, cx| s.start_scan(true, w, cx))),
                )
                .child(
                    action("finish", t("完成", "Done"), p, true)
                        .on_click(cx.listener(|s, _, _, cx| s.close(cx))),
                );
        } else if !c.plan.is_null() {
            body = body.child(self.review_card(p));
            tools=tools.child(button("go-back",t("返回选择","Back"),p,false).on_click(cx.listener(|s,_,_,cx|s.back_to_rows(cx))))
         .child(action("sync",t("开始同步","Start sync"),p,true).on_click(cx.listener(|s,ev:&ClickEvent,w,cx|{
            if ev.click_count()!=1{return;}
            let c=&s.comparison;
            if !c.plan["plan"].is_string(){return}
            // Only this explicit click may consume the backend's one-use token.
            let req=json!({"action":"sync","session":c.snapshot["session"],"plan":c.plan["plan"]});
            s.compare_request(req,w,cx)
         })));
        } else {
            body = body
                .child(self.paths_card(p))
                .child(self.compare_controls(p, cx));
            tools = tools.child(
                button("choose-again", t("更换目录", "Change folders"), p, false).on_click(
                    cx.listener(|s, _, _, cx| {
                        if !s.pending {
                            s.comparison.release();
                            s.error.clear();
                            s.scroll = ScrollHandle::new();
                            cx.notify()
                        }
                    }),
                ),
            );
            if !c.selected.is_empty() {
                tools = tools.child(
                    action("plan", t("预览同步", "Review sync"), p, true).on_click(cx.listener(
                        |s, _, w, cx| {
                            let mut req = s.comparison.criteria();
                            req["action"] = "plan".into();
                            req["ids"] = json!(s.comparison.selected);
                            s.compare_request(req, w, cx)
                        },
                    )),
                )
            }
        }
        (body.child(self.compare_rows(p, cx)), tools)
    }
}
