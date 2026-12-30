//! Shortcut editor for the native browser. Keep bindings scoped to
//! their actual view: Delete, Ctrl+C and Escape do different things there.
use super::super::{
    keys::{self, Keymap, Scope},
    view::{Palette, action, glyph, hint},
};
use crate::i18n::t;
use gpui::{
    Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, KeyDownEvent, Role, ScrollHandle,
    Stateful, Window, div, prelude::*, px, relative,
};
use gpui_component::{
    ElementExt,
    input::{Input, InputEvent, InputState},
    scroll::Scrollbar,
};

struct Binding {
    scope: Scope,
    group: &'static str,
    label: &'static str,
    keys: &'static [&'static str],
}

fn bindings() -> Vec<Binding> {
    let tabs = t("窗口与标签页", "Windows and tabs");
    let nav = t("目录导航", "Folder navigation");
    let layout = t("视图", "View");
    let file = t("文件操作", "File operations");
    let review = t("空格预览", "Space preview");
    let bin = t("回收站", "Recycle Bin");
    let picker = t("文件选择窗口", "File dialogs");
    let mut out = Vec::new();
    let mut add = |scope, group, label, keys: &'static [&'static str]| {
        out.push(Binding {
            scope,
            group,
            label,
            keys,
        })
    };
    add(
        Scope::Main,
        tabs,
        t("打开设置", "Open settings"),
        &["Ctrl+,", "F10"],
    );
    add(Scope::Main, tabs, t("关闭设置", "Close settings"), &["Esc"]);
    add(
        Scope::Main,
        tabs,
        t("文件操作中心", "File operations"),
        &["F12"],
    );
    add(
        Scope::Main,
        nav,
        t("定位搜索结果", "Locate search result"),
        &["Ctrl+Enter"],
    );
    add(
        Scope::Main,
        nav,
        t("上一页搜索结果", "Previous page of search results"),
        &["Alt+PageUp"],
    );
    add(
        Scope::Main,
        nav,
        t("下一页搜索结果", "Next page of search results"),
        &["Alt+PageDown"],
    );
    add(Scope::Main, tabs, t("新建窗口", "New window"), &["Ctrl+N"]);
    add(Scope::Main, tabs, t("新建标签页", "New tab"), &["Ctrl+T"]);
    add(
        Scope::Main,
        tabs,
        t("关闭标签页", "Close tab"),
        &["Ctrl+W", "Ctrl+F4"],
    );
    add(
        Scope::Main,
        tabs,
        t("重新打开关闭的标签页", "Reopen closed tab"),
        &["Ctrl+Shift+T"],
    );
    add(
        Scope::Main,
        tabs,
        t("上一个标签页", "Previous tab"),
        &["Ctrl+Shift+Tab", "Ctrl+PageUp"],
    );
    add(
        Scope::Main,
        tabs,
        t("下一个标签页", "Next tab"),
        &["Ctrl+Tab", "Ctrl+PageDown"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 1 个标签页", "Switch to tab 1"),
        &["Ctrl+1"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 2 个标签页", "Switch to tab 2"),
        &["Ctrl+2"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 3 个标签页", "Switch to tab 3"),
        &["Ctrl+3"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 4 个标签页", "Switch to tab 4"),
        &["Ctrl+4"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 5 个标签页", "Switch to tab 5"),
        &["Ctrl+5"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 6 个标签页", "Switch to tab 6"),
        &["Ctrl+6"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 7 个标签页", "Switch to tab 7"),
        &["Ctrl+7"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到第 8 个标签页", "Switch to tab 8"),
        &["Ctrl+8"],
    );
    add(
        Scope::Main,
        tabs,
        t("切换到最后一个标签页", "Switch to the last tab"),
        &["Ctrl+9"],
    );
    add(
        Scope::Main,
        nav,
        t("编辑地址", "Edit address"),
        &["Ctrl+L", "Alt+D", "F4"],
    );
    add(
        Scope::Main,
        nav,
        t("筛选当前目录", "Filter this folder"),
        &["Ctrl+K"],
    );
    add(
        Scope::Main,
        nav,
        t("浏览记录", "Folder history"),
        &["Alt+↓"],
    );
    add(
        Scope::Main,
        nav,
        t("在新标签页中定位", "Locate in new tab"),
        &["Ctrl+Shift+Enter"],
    );
    add(Scope::Main, nav, t("后退", "Back"), &["Alt+←", "Backspace"]);
    add(Scope::Main, nav, t("前进", "Forward"), &["Alt+→"]);
    add(Scope::Main, nav, t("上一级", "Up"), &["Alt+↑"]);
    add(Scope::Main, nav, t("刷新", "Refresh"), &["Ctrl+R", "F5"]);
    add(
        Scope::Main,
        nav,
        t("全盘搜索", "Search all drives"),
        &["Ctrl+F"],
    );
    add(
        Scope::Main,
        nav,
        t("固定搜索到桌面", "Pin search to desktop"),
        &["Ctrl+Shift+P"],
    );
    add(
        Scope::Main,
        nav,
        t("收藏或取消收藏当前目录", "Toggle favorite"),
        &["Ctrl+D"],
    );
    add(
        Scope::Main,
        layout,
        t("显示或隐藏侧栏", "Toggle sidebar"),
        &["Ctrl+B"],
    );
    add(
        Scope::Main,
        layout,
        t("显示隐藏文件", "Show hidden files"),
        &["Ctrl+H"],
    );
    add(Scope::Main, layout, t("切换视图", "Change view"), &["F7"]);
    add(
        Scope::Main,
        layout,
        t("显示或隐藏预览栏", "Toggle preview pane"),
        &["F8", "Alt+P"],
    );
    add(Scope::Main, layout, t("双栏", "Split"), &["F9"]);
    add(
        Scope::Main,
        layout,
        t("切换活动栏", "Switch panes"),
        &["F6"],
    );
    add(Scope::Main, file, t("打开", "Open"), &["Enter"]);
    add(Scope::Main, file, t("全选", "Select all"), &["Ctrl+A"]);
    add(
        Scope::Main,
        file,
        t("向上扩展选区", "Extend selection up"),
        &["Shift+↑"],
    );
    add(
        Scope::Main,
        file,
        t("向下扩展选区", "Extend selection down"),
        &["Shift+↓"],
    );
    add(
        Scope::Main,
        file,
        t("选中第一项", "Select the first item"),
        &["Home"],
    );
    add(
        Scope::Main,
        file,
        t("选中最后一项", "Select the last item"),
        &["End"],
    );
    add(
        Scope::Main,
        file,
        t("新建文件夹", "New folder"),
        &["Ctrl+Shift+N"],
    );
    add(Scope::Main, file, t("剪切", "Cut"), &["Ctrl+X"]);
    add(Scope::Main, file, t("复制", "Copy"), &["Ctrl+C"]);
    add(Scope::Main, file, t("粘贴", "Paste"), &["Ctrl+V"]);
    add(
        Scope::Main,
        file,
        t("复制路径", "Copy path"),
        &["Ctrl+Shift+C"],
    );
    add(
        Scope::Main,
        file,
        t("重命名，多选时批量重命名", "Rename one or more items"),
        &["F2"],
    );
    add(
        Scope::Main,
        file,
        t("移入回收站", "Move to Recycle Bin"),
        &["Delete"],
    );
    add(
        Scope::Main,
        file,
        t("加入暂存清单", "Add to file shelf"),
        &["Alt+S"],
    );
    add(
        Scope::Main,
        file,
        t("切换焦点项选中状态", "Toggle focused item selection"),
        &["Ctrl+Space"],
    );
    add(Scope::Main, file, t("压缩", "Compress"), &["Ctrl+Shift+Z"]);
    add(Scope::Main, file, t("解压", "Extract"), &["Ctrl+Shift+E"]);
    add(Scope::Main, file, t("撤销", "Undo"), &["Ctrl+Z"]);
    add(Scope::Main, file, t("重做", "Redo"), &["Ctrl+Y"]);
    add(Scope::Main, file, t("属性", "Properties"), &["Alt+Enter"]);
    add(
        Scope::Main,
        file,
        t("打开右键菜单", "Open context menu"),
        &["Shift+F10"],
    );
    add(
        Scope::Main,
        layout,
        t("切换暂存栏", "Toggle shelf"),
        &["F3", "Ctrl+Shift+S"],
    );
    add(
        Scope::Shelf,
        file,
        t("从暂存移除", "Remove from shelf"),
        &["Delete"],
    );
    add(
        Scope::Main,
        review,
        t("打开或关闭预览", "Open or close the preview"),
        &["Space"],
    );
    add(
        Scope::Preview,
        review,
        t("上一个文件", "Previous file"),
        &["←", "↑"],
    );
    add(
        Scope::Preview,
        review,
        t("下一个文件", "Next file"),
        &["→", "↓"],
    );
    add(
        Scope::Preview,
        review,
        t("第一个文件", "First file"),
        &["Home"],
    );
    add(
        Scope::Preview,
        review,
        t("最后一个文件", "Last file"),
        &["End"],
    );
    add(
        Scope::Preview,
        review,
        t("最大化或还原预览", "Maximize or restore the preview"),
        &["F11"],
    );
    add(
        Scope::Preview,
        review,
        t("上一页", "Previous page"),
        &["PageUp"],
    );
    add(
        Scope::Preview,
        review,
        t("下一页", "Next page"),
        &["PageDown"],
    );
    add(
        Scope::Media,
        review,
        t("播放或暂停", "Play or pause"),
        &["K"],
    );
    add(
        Scope::Media,
        review,
        t("静音或取消静音", "Mute or unmute"),
        &["M"],
    );
    add(
        Scope::Media,
        review,
        t("后退 5 秒", "Back 5 seconds"),
        &["J"],
    );
    add(
        Scope::Media,
        review,
        t("前进 5 秒", "Forward 5 seconds"),
        &["L"],
    );
    add(
        Scope::Media,
        review,
        t("上一档播放速度", "Previous playback speed"),
        &["["],
    );
    add(
        Scope::Media,
        review,
        t("下一档播放速度", "Next playback speed"),
        &["]"],
    );
    add(Scope::Media, review, t("循环播放", "Repeat"), &["R"]);
    add(
        Scope::Preview,
        review,
        t("跳转到页、行或单元格", "Go to page, line or cell"),
        &["Ctrl+G"],
    );
    add(
        Scope::Preview,
        review,
        t("跳到文本首行", "Go to first line"),
        &["Ctrl+Home"],
    );
    add(
        Scope::Preview,
        review,
        t("跳到文本末行", "Go to last line"),
        &["Ctrl+End"],
    );
    add(
        Scope::Preview,
        review,
        t("向上扩展选区", "Extend selection up"),
        &["Shift+↑"],
    );
    add(
        Scope::Preview,
        review,
        t("向下扩展选区", "Extend selection down"),
        &["Shift+↓"],
    );
    add(
        Scope::Preview,
        review,
        t("上一组行", "Previous rows"),
        &["Alt+PageUp"],
    );
    add(
        Scope::Preview,
        review,
        t("下一组行", "Next rows"),
        &["Alt+PageDown"],
    );
    add(
        Scope::Preview,
        review,
        t("查找文本", "Find in text"),
        &["Ctrl+F"],
    );
    add(
        Scope::Preview,
        review,
        t("下一个匹配项", "Next match"),
        &["F3"],
    );
    add(
        Scope::Preview,
        review,
        t("上一个匹配项", "Previous match"),
        &["Shift+F3"],
    );
    add(
        Scope::Preview,
        review,
        t("复制文本或图片", "Copy text or image"),
        &["Ctrl+C"],
    );
    add(
        Scope::Preview,
        review,
        t("编辑文本", "Edit text"),
        &["Ctrl+E"],
    );
    add(Scope::Preview, review, t("保存", "Save"), &["Ctrl+S"]);
    add(
        Scope::Preview,
        review,
        t("另存 TXT 副本", "Save TXT copy"),
        &["Ctrl+Shift+S"],
    );
    add(Scope::Image, review, t("放大", "Zoom in"), &["+"]);
    add(
        Scope::Image,
        review,
        t("另存 PNG 副本", "Save PNG copy"),
        &["Ctrl+Shift+S"],
    );
    add(Scope::Image, review, t("缩小", "Zoom out"), &["−"]);
    add(
        Scope::Image,
        review,
        t("顺时针旋转", "Rotate right"),
        &["R"],
    );
    add(
        Scope::Image,
        review,
        t("逆时针旋转", "Rotate left"),
        &["Shift+R"],
    );
    add(
        Scope::Image,
        review,
        t("重置缩放和旋转", "Reset zoom and rotation"),
        &["0"],
    );
    add(
        Scope::Preview,
        review,
        t("关闭查找或退出预览", "Close Find or exit the preview"),
        &["Esc"],
    );
    add(
        Scope::Bin,
        bin,
        t("复制原路径", "Copy original path"),
        &["Ctrl+C"],
    );
    add(
        Scope::Bin,
        bin,
        t("永久删除前确认", "Confirm before deleting permanently"),
        &["Delete"],
    );
    add(
        Scope::Bin,
        bin,
        t("返回上一位置", "Back to the previous location"),
        &["Backspace"],
    );
    add(
        Scope::Picker,
        picker,
        t("选中文件名", "Select the file name"),
        &["Alt+N"],
    );
    add(
        Scope::Picker,
        picker,
        t("取用青屿已选文件", "Use the file selected in FileSkiff"),
        &["F8"],
    );
    add(
        Scope::Picker,
        picker,
        t("在系统窗口继续此目录", "Continue here in Windows"),
        &["F11"],
    );
    add(
        Scope::Picker,
        picker,
        t("在系统窗口继续", "Continue in Windows"),
        &["F12"],
    );
    add(
        Scope::Picker,
        picker,
        t("加入本次已选", "Add to this selection"),
        &["Alt+A"],
    );
    add(
        Scope::Picker,
        picker,
        t("查看本次已选", "Review this selection"),
        &["Alt+B"],
    );
    add(Scope::Picker, picker, t("取消", "Cancel"), &["Esc"]);
    let order = [tabs, nav, layout, file, review, bin, picker];
    out.sort_by_key(|b| order.iter().position(|s| *s == b.group));
    out
}

// Accept Ctrl+F, control f and the symbols used on keycaps without matching
// an unrelated single key (e.g. the R in Ctrl).
fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace('＋', "+")
        .replace('，', ",")
        .replace('−', "-")
        .replace("control", "ctrl")
        .replace("escape", "esc")
        .replace("空格", "space")
        .replace("方向左", "left")
        .replace("方向右", "right")
        .replace('←', "left")
        .replace('→', "right")
        .replace('↑', "up")
        .replace('↓', "down")
        .replace("pgup", "pageup")
        .replace("pgdn", "pagedown")
}
fn matches(binding: &Binding, query: &str, map: &Keymap) -> bool {
    if query.is_empty() {
        return true;
    }
    let data = normalize(&format!("{} {}", binding.group, binding.label));
    let keys = normalize(
        &binding
            .keys
            .iter()
            .map(|key| map.label(binding.scope, key))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let terms = normalize(query);
    let tokens: Vec<_> = terms.split_whitespace().collect();
    if tokens.len() > 1
        && keys
            .split_whitespace()
            .any(|entry| entry == tokens.join("+"))
    {
        return true;
    }
    tokens.iter().copied().all(|word| {
        if word == "+" {
            return tokens.len() > 1 || keys.split_whitespace().any(|key| key == "+");
        }
        if word.contains('+') && !word.ends_with('+') {
            return keys.split_whitespace().any(|key| key == word);
        }
        let function_key = word
            .strip_prefix('f')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
        if function_key || (word.len() == 1 && word.as_bytes()[0].is_ascii_alphanumeric()) {
            return keys.split([' ', '+']).any(|token| token == word);
        }
        keys.contains(word) || data.contains(word)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Slot {
    default: &'static str,
    index: usize,
}

#[derive(Clone, Copy)]
enum Prompt {
    Record { row: usize, slot: Option<Slot> },
    ResetAll,
}

pub(super) struct Shortcuts {
    input: Entity<InputState>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    dark: bool,
    bindings: Vec<Binding>,
    map: Keymap,
    pending: bool,
    prompt: Option<Prompt>,
    warning: Option<(usize, String)>,
    modifiers: String,
    reveal: Option<usize>,
}
impl EventEmitter<Keymap> for Shortcuts {}
impl Shortcuts {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(t("搜索命令、按键或分组", "Search commands, keys or groups"))
        });
        cx.subscribe_in(&input, w, |s, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                s.scroll.set_offset(Default::default());
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_activation(w, |s: &mut Self, w, cx| {
            if !w.is_window_active() {
                s.cancel_edit(cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        cx.on_blur(&focus, w, |s: &mut Self, _, cx| {
            if matches!(s.prompt, Some(Prompt::Record { .. })) {
                s.cancel_edit(cx);
            }
        })
        .detach();
        Self {
            input,
            focus,
            scroll: ScrollHandle::new(),
            dark: false,
            bindings: bindings(),
            map: Keymap::default(),
            pending: false,
            prompt: None,
            warning: None,
            modifiers: String::new(),
            reveal: None,
        }
    }
    pub(super) fn select(&mut self, dark: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.dark = dark;
        self.bindings = bindings();
        self.cancel_edit(cx);
        self.input.update(cx, |i, cx| {
            i.focus(w, cx);
            i.select_all(w, cx);
        });
        cx.notify();
    }
    pub(super) fn sync(&mut self, map: &Keymap, pending: bool, cx: &mut Context<Self>) {
        if self.pending == pending && self.map == *map {
            return;
        }
        self.pending = pending;
        self.map = map.clone();
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        if self.prompt.take().is_some() || self.warning.is_some() {
            self.warning = None;
            self.modifiers.clear();
            self.reveal = None;
            cx.notify();
        }
    }

    fn begin(&mut self, prompt: Prompt, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.cancel_edit(cx);
        self.prompt = Some(prompt);
        if let Prompt::Record { row, .. } = prompt {
            self.reveal = Some(row);
        }
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn finish(&mut self, next: Option<Keymap>, w: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit(cx);
        // Do not focus the search box here: GPUI would scroll it into view.
        self.focus.focus(w, cx);
        if let Some(map) = next
            && map != self.map
            && !self.pending
        {
            cx.emit(map);
        }
        cx.notify();
    }

    fn occupied(&self, slot: (Scope, String)) -> String {
        let title = t("已被占用", "Already in use");
        self.bindings
            .iter()
            .find(|b| b.scope == slot.0 && b.keys.contains(&slot.1.as_str()))
            .map(|b| format!("{title}  ·  {} / {}", b.group, b.label))
            .unwrap_or_else(|| title.into())
    }

    fn warn(&mut self, row: usize, text: String, cx: &mut Context<Self>) {
        self.warning = Some((row, text));
        self.reveal = Some(row);
        cx.notify();
    }

    fn restore(&mut self, row: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.cancel_edit(cx);
        let item = &self.bindings[row];
        match self.map.restore(item.scope, item.keys) {
            Ok(next) => self.finish(Some(next), w, cx),
            Err(taken) => self.warn(row, self.occupied(taken), cx),
        }
    }

    fn assign(
        &mut self,
        row: usize,
        slot: Option<Slot>,
        value: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        let binding = &self.bindings[row];
        let scope = binding.scope;
        // A new alias targets a real command, not a new dispatch action.
        let default = slot.map_or(binding.keys[0], |s| s.default);
        let previous = slot.and_then(|s| self.map.bindings(scope, default).nth(s.index));
        if slot.is_some() && previous.is_none() {
            self.cancel_edit(cx);
            return;
        }
        match self.map.assign(scope, default, previous, value) {
            Ok(next) => self.finish(Some(next), w, cx),
            Err(error) => {
                let reason = if self.map.bindings(scope, default).any(|key| key == value) {
                    t(
                        "此命令已经有这个快捷键。",
                        "This shortcut is already assigned to this command.",
                    )
                    .to_string()
                } else if let Some(taken) = self.map.conflict(scope, default, value) {
                    format!("{value}  ·  {}", self.occupied(taken))
                } else {
                    error
                };
                self.warn(row, reason, cx);
            }
        }
    }

    pub(super) fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(prompt) = self.prompt else {
            return false;
        };
        if e.is_held {
            return true;
        }
        if e.keystroke.key == "escape" {
            self.finish(None, w, cx);
            return true;
        }
        match prompt {
            Prompt::ResetAll if e.keystroke.key == "enter" => {
                self.finish(Some(Keymap::default()), w, cx)
            }
            Prompt::ResetAll => {}
            Prompt::Record { row, slot } => match keys::record(e) {
                Ok(Some(value)) => self.assign(row, slot, &value, w, cx),
                Ok(None) => {}
                Err(error) => self.warn(row, error, cx),
            },
        }
        true
    }

    fn modifiers_changed(
        &mut self,
        e: &gpui::ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.prompt, Some(Prompt::Record { .. })) {
            return;
        }
        let m = e.modifiers;
        let mut held = String::new();
        if m.control {
            held.push_str("Ctrl+")
        }
        if m.alt {
            held.push_str("Alt+")
        }
        if m.shift {
            held.push_str("Shift+")
        }
        if m.platform {
            held.push_str("Win+")
        }
        if held != self.modifiers {
            self.modifiers = held;
            cx.notify();
        }
    }

    fn recording(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let color = if self.warning.is_some() {
            p.danger
        } else {
            p.active
        };
        let text = if self.modifiers.is_empty() {
            t("请按键…", "Press keys…").to_owned()
        } else {
            format!("{}…", self.modifiers)
        };
        div()
            .id("listening-shortcut")
            .role(Role::Button)
            .aria_label(t(
                "请按新的组合键，Esc 取消。",
                "Press a new shortcut. Esc cancels.",
            ))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .h(px(27.))
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(color)
            .bg(p.soft)
            .text_color(color)
            .text_size(px(12.))
            .child(glyph("\u{e765}").text_size(px(13.)))
            .child(text)
            .child(glyph("\u{e711}").text_size(px(10.)))
            .cursor_pointer()
            .tooltip(hint(t("取消", "Cancel"), "Esc"))
            .on_click(cx.listener(|s, _, w, cx| s.finish(None, w, cx)))
    }

    fn keycap(
        &self,
        row: usize,
        slot: Slot,
        number: usize,
        text: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let binding = &self.bindings[row];
        let editable = self.map.editable(binding.scope, slot.default);
        let custom = text != slot.default;
        let caption = format!("{}  {}", binding.label, text);
        let mut trigger = div()
            .id(("shortcut-key", number))
            .role(Role::Button)
            .aria_label(caption.clone())
            .flex()
            .items_center()
            .h_full()
            .px_2()
            .gap_1()
            .text_size(px(12.))
            .text_color(if custom {
                p.active
            } else if editable {
                p.ink
            } else {
                p.dim
            })
            .when(!editable, |d| d.child(glyph("\u{e72e}").text_size(px(10.))))
            .child(text.to_owned());
        if editable {
            trigger = trigger
                .tooltip(hint(t("设置快捷键", "Set shortcut"), ""))
                .when(!self.pending, |d| {
                    d.tab_index(0)
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.over).text_color(p.active))
                        .focus_visible(move |d| d.bg(p.soft))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.begin(
                                Prompt::Record {
                                    row,
                                    slot: Some(slot),
                                },
                                w,
                                cx,
                            )
                        }))
                });
        } else {
            trigger = trigger.tooltip(hint(t("固定按键", "Fixed shortcut"), ""));
        }
        div()
            .flex_none()
            .flex()
            .items_center()
            .overflow_hidden()
            .h(px(27.))
            .rounded_md()
            .bg(if custom { p.soft } else { p.field })
            .child(trigger)
            .when(editable, |d| {
                let title = t("移除快捷键", "Remove shortcut");
                d.child(
                    div()
                        .id(("remove-key", number))
                        .role(Role::Button)
                        .aria_label(format!("{title}  {caption}"))
                        .tooltip(hint(format!("{title}  {text}"), ""))
                        .h_full()
                        .w(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.subtle)
                        .child(glyph("\u{e711}").text_size(px(9.)))
                        .when(!self.pending, |d| {
                            d.tab_index(0)
                                .cursor_pointer()
                                .focus_visible(move |d| d.bg(p.over).text_color(p.danger))
                                .hover(move |d| d.bg(p.over).text_color(p.danger))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.assign(row, Some(slot), "", w, cx)
                                }))
                        }),
                )
            })
    }

    fn command_row(&self, row: usize, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let item = &self.bindings[row];
        let editable = self.map.editable(item.scope, item.keys[0]);
        let changed = item
            .keys
            .iter()
            .any(|key| self.map.changed(item.scope, key));
        let active = match self.prompt {
            Some(Prompt::Record { row: i, slot }) if i == row => Some(slot),
            _ => None,
        };
        let warning = self.warning.as_ref().filter(|(i, _)| *i == row);
        let mut chips = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_1()
            .max_w(relative(0.68))
            .min_w_0();
        let mut number = 0;
        let mut assigned = Vec::new();
        for &default in item.keys {
            for (index, text) in self.map.bindings(item.scope, default).enumerate() {
                assigned.push((Slot { default, index }, text));
            }
        }
        // Preserve the order of factory slots; append extra keys after them.
        assigned.sort_by_key(|(slot, _)| slot.index > 0);
        for (slot, text) in assigned {
            chips = if active == Some(Some(slot)) {
                chips.child(self.recording(p, cx))
            } else {
                chips.child(self.keycap(row, slot, number, text, p, cx))
            };
            number += 1;
        }
        if number == 0 && active.is_none() {
            chips = chips.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(t("未设置", "Not set")),
            );
        }
        let mut controls = div().flex().items_center().flex_none().gap_1();
        if editable {
            // Keep '+' at the same right edge, independent of how many keys wrap.
            if active == Some(None) {
                controls = controls.child(self.recording(p, cx));
            } else {
                let add = t("添加快捷键", "Add shortcut");
                controls = controls.child(
                    self.icon(
                        "add-shortcut",
                        "\u{e710}",
                        format!("{add}  ·  {}", item.label),
                        p,
                    )
                    .when(!self.pending, |d| {
                        d.on_click(cx.listener(move |s, _, w, cx| {
                            s.begin(Prompt::Record { row, slot: None }, w, cx)
                        }))
                    }),
                );
            }
        }
        let mut name = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(13.))
            .child(div().min_w_0().child(item.label));
        if changed {
            let title = format!(
                "{}  ·  {}",
                t("恢复默认", "Restore defaults"),
                item.keys.join(" / ")
            );
            name = name.child(
                self.icon("restore-shortcut", "\u{e777}", title, p)
                    .when(!self.pending, |d| {
                        d.on_click(cx.listener(move |s, _, w, cx| s.restore(row, w, cx)))
                    }),
            );
        }

        div()
            .id(("shortcut-row", row))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .py_2()
            .min_h(px(42.))
            .when(active.is_some(), |d| d.text_color(p.active))
            .when(self.pending, |d| d.opacity(0.7))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(name)
                    .child(chips)
                    .child(controls),
            )
            .when_some(warning, |d, (_, error)| {
                d.child(
                    div()
                        .pt_1()
                        .text_size(px(12.))
                        .text_color(p.danger)
                        .child(error.clone()),
                )
            })
            .when(active.is_some(), |d| {
                d.on_mouse_down_out(cx.listener(|s, _, _, cx| s.cancel_edit(cx)))
            })
    }

    fn icon(
        &self,
        id: &'static str,
        sym: &'static str,
        title: String,
        p: Palette,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(title.clone())
            .tooltip(hint(title, ""))
            .flex_none()
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .text_color(if id == "add-shortcut" { p.ink } else { p.dim })
            .child(glyph(sym).text_size(px(12.)))
            .when(!self.pending, |d| {
                d.tab_index(0)
                    .cursor_pointer()
                    .focus_visible(move |d| d.bg(p.soft).text_color(p.active))
                    .hover(move |d| d.bg(p.soft).text_color(p.active))
            })
    }
    fn reset_confirmation(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let block = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_none()
            .px_3()
            .py_2()
            .bg(p.group)
            .rounded_lg()
            .border_1()
            .border_color(p.active);
        let cancel = action("cancel-shortcut", t("取消", "Cancel"), p, false)
            .tooltip(hint(t("取消", "Cancel"), "Esc"))
            .on_click(cx.listener(|s, _, w, cx| s.finish(None, w, cx)));
        block
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("恢复全部默认快捷键？", "Reset all keyboard shortcuts?")),
            )
            .child(div().text_size(px(12.)).text_color(p.dim).child(t(
                "所有自定义快捷键都会被移除。",
                "All custom shortcuts will be removed.",
            )))
            .child(
                div().flex().justify_end().gap_2().child(cancel).child(
                    action("confirm-shortcuts", t("恢复全部默认", "Reset all"), p, true)
                        .tooltip(hint(
                            format!("{}  Enter", t("恢复全部默认", "Reset all")),
                            "",
                        ))
                        .on_click(
                            cx.listener(|s, _, w, cx| s.finish(Some(Keymap::default()), w, cx)),
                        ),
                ),
            )
    }
    fn header(&self, count: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        if matches!(self.prompt, Some(Prompt::ResetAll)) {
            return self.reset_confirmation(p, cx);
        }
        let enabled = !self.pending && !self.map.is_default();
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(
                div().flex_1().min_w_0().child(
                    super::super::view::field(
                        Input::new(&self.input)
                            .prefix(glyph("\u{e721}").text_size(px(13.)).text_color(p.subtle)),
                        p,
                    )
                    .cleanable(true),
                ),
            )
            .child(
                div()
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(format!("{count} / {}", self.bindings.len())),
            )
            .child(
                action("reset-shortcuts", t("恢复全部默认", "Reset all"), p, false)
                    .when(!enabled, |d| d.opacity(0.45).cursor_default())
                    .when(enabled, |d| {
                        d.tab_index(0)
                            .focus_visible(move |d| d.border_color(p.active))
                            .on_click(cx.listener(|s, _, w, cx| s.begin(Prompt::ResetAll, w, cx)))
                    }),
            )
    }
}
impl Render for Shortcuts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let query = self.input.read(cx).value().to_owned();
        let mut count = 0;
        let mut list = div()
            .id("shortcut-rows")
            .size_full()
            .pr_2()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(px(12.));
        let reveal = self.reveal.take();
        let mut group = "";
        let mut card: Option<Div> = None;
        for (row, binding) in self.bindings.iter().enumerate() {
            if !matches(binding, query.trim(), &self.map) {
                continue;
            }
            let mut entry = self.command_row(row, p, cx);
            if reveal == Some(row) {
                let scroll = self.scroll.clone();
                entry = entry.relative().on_prepaint(move |bounds, w, _| {
                    // Only move the minimum distance if the edited row has
                    // grown past the bottom of the viewport.
                    let area = scroll.bounds();
                    let overflow = bounds.bottom() - area.bottom();
                    if area.size.height > px(0.) && overflow > px(0.) && bounds.top() >= area.top()
                    {
                        let before = scroll.offset();
                        w.on_next_frame(move |w, _| {
                            if scroll.offset() == before {
                                scroll.set_offset(gpui::point(
                                    before.x,
                                    before.y - overflow - px(3.),
                                ));
                                w.refresh();
                            }
                        });
                    }
                });
            }
            if binding.group != group {
                if let Some(rendered) = card.take() {
                    list = list.child(rendered);
                }
                group = binding.group;
                list = list.child(super::section_title(group, p));
                card = Some(super::card(p));
            } else {
                entry = entry.border_t_1().border_color(p.divider);
            }
            card = card.map(|c| c.child(entry));
            count += 1;
        }
        if let Some(rendered) = card {
            list = list.child(rendered);
        }
        if count == 0 {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .pt_8()
                    .text_color(p.dim)
                    .child(t("没有符合条件的项目", "No matching items")),
            );
        }
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .text_color(p.ink)
            .gap_3()
            .track_focus(&self.focus)
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .child(self.header(count, p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(list)
                    .child(Scrollbar::vertical(&self.scroll).viewport_from_layout()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Binding, Keymap, Scope, bindings};
    fn matches(binding: &Binding, query: &str) -> bool {
        super::matches(binding, query, &Keymap::default())
    }

    #[test]
    fn search_matches_added_keys_and_hides_removed_ones() {
        let binding = Binding {
            scope: Scope::Main,
            group: "Tabs",
            label: "New tab",
            keys: &["Ctrl+T"],
        };
        let added = Keymap::default()
            .assign(Scope::Main, "Ctrl+T", None, "F1")
            .unwrap();
        assert!(super::matches(&binding, "Ctrl+T", &added));
        assert!(super::matches(&binding, "F1", &added));
        let removed = added
            .assign(Scope::Main, "Ctrl+T", Some("Ctrl+T"), "")
            .unwrap();
        assert!(!super::matches(&binding, "Ctrl+T", &removed));
        assert!(super::matches(&binding, "F1", &removed));
    }

    #[test]
    fn changes_are_searchable_and_respect_scope() {
        let items = bindings();
        let new_tab = items
            .iter()
            .find(|b| b.keys.contains(&"Ctrl+T") && b.scope == Scope::Main)
            .unwrap();
        let map = Keymap::default()
            .edit(Scope::Main, "Ctrl+T", Some("Ctrl+Shift+U"))
            .unwrap();
        assert!(super::matches(new_tab, "Ctrl+Shift+U", &map));
        assert!(!super::matches(new_tab, "Ctrl+T", &map));
        for (i, item) in items.iter().enumerate() {
            for key in item.keys {
                assert_eq!(map.editable(item.scope, key), *key != "Esc", "{}", key);
                assert!(
                    !items[..i]
                        .iter()
                        .any(|prev| prev.scope == item.scope && prev.keys.contains(key)),
                    "duplicate shortcut {key}"
                );
            }
        }
    }
    #[test]
    fn search_groups_labels_and_shortcut_spellings() {
        let b = Binding {
            scope: Scope::Main,
            group: "文件操作",
            label: "复制路径",
            keys: &["Ctrl+Shift+C"],
        };
        for hit in [
            "文件操作 复制",
            "路径",
            "control shift c",
            "Ctrl＋Shift＋C",
            "ctrl + shift + c",
            "C",
            "",
        ] {
            assert!(matches(&b, hit), "{hit}");
        }
        for miss in ["Ctrl+Shift+X", "R", "删除"] {
            assert!(!matches(&b, miss));
        }
        let zoom = Binding {
            scope: Scope::Main,
            group: "预览",
            label: "放大",
            keys: &["+"],
        };
        assert!(matches(&zoom, "+"));
        assert!(!matches(&b, "+"));
        let close = Binding {
            scope: Scope::Main,
            group: "Tabs",
            label: "Close tab",
            keys: &["Ctrl+F4"],
        };
        assert!(matches(&close, "F4"));
        assert!(!matches(&close, "Ctrl+F"));
    }
}
