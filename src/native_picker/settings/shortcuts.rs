//! Keyboard reference for the native browser. Keep shortcuts scoped to
//! their actual view: Delete, Ctrl+C and Escape do different things there.
use super::super::view::{Palette, glyph};
use crate::i18n::t;
use gpui::{Context, Div, Entity, FontWeight, ScrollHandle, Window, div, prelude::*, px};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    scroll::Scrollbar,
};

struct Binding {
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
    let mut add =
        |group, label, keys: &'static [&'static str]| out.push(Binding { group, label, keys });
    add(tabs, t("打开设置", "Open settings"), &["Ctrl+,", "F10"]);
    add(tabs, t("关闭设置", "Close settings"), &["Esc"]);
    add(tabs, t("文件操作中心", "File operations"), &["F12"]);
    add(
        nav,
        t("定位搜索结果", "Locate search result"),
        &["Ctrl+Enter"],
    );
    add(
        nav,
        t("切换搜索结果页", "Change search results page"),
        &["Alt+PageUp", "Alt+PageDown"],
    );
    add(tabs, t("新建窗口", "New window"), &["Ctrl+N"]);
    add(tabs, t("新建标签页", "New tab"), &["Ctrl+T"]);
    add(tabs, t("关闭标签页", "Close tab"), &["Ctrl+W", "Ctrl+F4"]);
    add(
        tabs,
        t("重新打开关闭的标签页", "Reopen closed tab"),
        &["Ctrl+Shift+T"],
    );
    add(
        tabs,
        t("上一个标签页", "Previous tab"),
        &["Ctrl+Shift+Tab", "Ctrl+PageUp"],
    );
    add(
        tabs,
        t("下一个标签页", "Next tab"),
        &["Ctrl+Tab", "Ctrl+PageDown"],
    );
    add(
        tabs,
        t(
            "按序号切换到前八个标签页",
            "Switch to one of the first eight tabs",
        ),
        &["Ctrl+1 … Ctrl+8"],
    );
    add(
        tabs,
        t("切换到最后一个标签页", "Switch to the last tab"),
        &["Ctrl+9"],
    );
    add(
        nav,
        t("编辑地址", "Edit address"),
        &["Ctrl+L", "Alt+D", "F4"],
    );
    add(nav, t("后退", "Back"), &["Alt+←"]);
    add(nav, t("前进", "Forward"), &["Alt+→"]);
    add(nav, t("上一级", "Up"), &["Alt+↑", "Backspace"]);
    add(nav, t("刷新", "Refresh"), &["Ctrl+R", "F5"]);
    add(nav, t("全盘搜索", "Search all drives"), &["Ctrl+F"]);
    add(
        nav,
        t("收藏或取消收藏当前目录", "Toggle favorite"),
        &["Ctrl+D"],
    );
    add(layout, t("显示或隐藏侧栏", "Toggle sidebar"), &["Ctrl+B"]);
    add(layout, t("显示隐藏文件", "Show hidden files"), &["Ctrl+H"]);
    add(layout, t("切换视图", "Change view"), &["F7"]);
    add(
        layout,
        t("显示或隐藏预览栏", "Toggle preview pane"),
        &["F8", "Alt+P"],
    );
    add(layout, t("双栏", "Split"), &["F9"]);
    add(layout, t("切换活动栏", "Switch panes"), &["F6"]);
    add(file, t("打开", "Open"), &["Enter"]);
    add(file, t("全选", "Select all"), &["Ctrl+A"]);
    add(
        file,
        t("选择连续项目", "Extend the selection"),
        &["Shift+↑", "Shift+↓"],
    );
    add(
        file,
        t("选中首项或末项", "Select the first or last item"),
        &["Home", "End"],
    );
    add(file, t("新建文件夹", "New folder"), &["Ctrl+Shift+N"]);
    add(file, t("剪切", "Cut"), &["Ctrl+X"]);
    add(file, t("复制", "Copy"), &["Ctrl+C"]);
    add(file, t("粘贴", "Paste"), &["Ctrl+V"]);
    add(file, t("复制路径", "Copy path"), &["Ctrl+Shift+C"]);
    add(
        file,
        t("重命名，多选时批量重命名", "Rename one or more items"),
        &["F2"],
    );
    add(file, t("移入回收站", "Move to Recycle Bin"), &["Delete"]);
    add(file, t("压缩", "Compress"), &["Ctrl+Shift+Z"]);
    add(file, t("解压", "Extract"), &["Ctrl+Shift+E"]);
    add(file, t("撤销", "Undo"), &["Ctrl+Z"]);
    add(file, t("重做", "Redo"), &["Ctrl+Y"]);
    add(file, t("属性", "Properties"), &["Alt+Enter"]);
    add(file, t("打开右键菜单", "Open context menu"), &["Shift+F10"]);
    add(layout, t("切换暂存栏", "Toggle shelf"), &["F3"]);
    add(file, t("从暂存移除", "Remove from shelf"), &["Delete"]);
    add(
        review,
        t("打开或关闭预览", "Open or close the preview"),
        &["Space"],
    );
    add(
        review,
        t("上一个或下一个文件", "Previous or next file"),
        &["←", "→"],
    );
    add(
        review,
        t("第一个或最后一个文件", "First or last file"),
        &["Home", "End"],
    );
    add(
        review,
        t("最大化或还原预览", "Maximize or restore the preview"),
        &["F11"],
    );
    add(
        review,
        t("上一页或下一页", "Previous or next page"),
        &["PageUp", "PageDown"],
    );
    add(review, t("播放或暂停", "Play or pause"), &["K"]);
    add(review, t("静音或取消静音", "Mute or unmute"), &["M"]);
    add(review, t("后退 5 秒", "Back 5 seconds"), &["J"]);
    add(review, t("前进 5 秒", "Forward 5 seconds"), &["L"]);
    add(
        review,
        t("切换播放速度", "Change playback speed"),
        &["[", "]"],
    );
    add(review, t("循环播放", "Repeat"), &["R"]);
    add(review, t("查找文本", "Find in text"), &["Ctrl+F"]);
    add(
        review,
        t("下一个或上一个匹配项", "Next or previous match"),
        &["F3", "Shift+F3"],
    );
    add(review, t("复制文本", "Copy text"), &["Ctrl+C"]);
    add(review, t("编辑文本", "Edit text"), &["Ctrl+E"]);
    add(review, t("保存", "Save"), &["Ctrl+S"]);
    add(review, t("放大", "Zoom in"), &["+"]);
    add(review, t("缩小", "Zoom out"), &["−"]);
    add(review, t("顺时针旋转", "Rotate right"), &["R"]);
    add(review, t("逆时针旋转", "Rotate left"), &["Shift+R"]);
    add(
        review,
        t("重置缩放和旋转", "Reset zoom and rotation"),
        &["0"],
    );
    add(
        review,
        t("关闭查找或退出预览", "Close Find or exit the preview"),
        &["Esc"],
    );
    add(bin, t("复制原路径", "Copy original path"), &["Ctrl+C"]);
    add(
        bin,
        t("永久删除前确认", "Confirm before deleting permanently"),
        &["Delete"],
    );
    add(
        bin,
        t("返回上一位置", "Back to the previous location"),
        &["Backspace"],
    );
    add(picker, t("选中文件名", "Select the file name"), &["Alt+N"]);
    add(picker, t("使用系统窗口", "Use system dialog"), &["F12"]);
    add(picker, t("取消", "Cancel"), &["Esc"]);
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
fn matches(binding: &Binding, query: &str) -> bool {
    let data = normalize(&format!("{} {}", binding.group, binding.label));
    let mut keys = normalize(&binding.keys.join(" "));
    if keys.contains("ctrl+1 … ctrl+8") {
        keys.push_str(" ctrl+2 ctrl+3 ctrl+4 ctrl+5 ctrl+6 ctrl+7");
    }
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
            return tokens.len() > 1 || binding.keys.contains(&"+");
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

pub(super) struct Shortcuts {
    input: Entity<InputState>,
    scroll: ScrollHandle,
    dark: bool,
    bindings: Vec<Binding>,
}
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
        Self {
            input,
            scroll: ScrollHandle::new(),
            dark: false,
            bindings: bindings(),
        }
    }
    pub(super) fn select(&mut self, dark: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.dark = dark;
        self.bindings = bindings();
        self.input.update(cx, |i, cx| {
            i.focus(w, cx);
            i.select_all(w, cx);
        });
        cx.notify();
    }
}
fn keycap(key: &'static str, p: Palette) -> Div {
    div()
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded(px(5.))
        .bg(p.bg)
        .border_1()
        .border_color(p.edge)
        .text_size(px(12.))
        .text_color(p.ink)
        .child(key)
}
impl Render for Shortcuts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let query = self.input.read(cx).value();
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
        let mut group = "";
        let mut card: Option<Div> = None;
        for binding in self.bindings.iter().filter(|b| matches(b, query.trim())) {
            let mut entry = div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .py(px(10.))
                .min_h(px(40.))
                .flex_none()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.))
                        .child(binding.label),
                );
            let caps = div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap_1()
                .children(binding.keys.iter().map(|key| keycap(key, p)));
            if binding.group != group {
                if let Some(rendered) = card.take() {
                    list = list.child(rendered);
                }
                group = binding.group;
                list = list.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.dim)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(group),
                );
                card = Some(
                    div()
                        .w_full()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .rounded(px(10.))
                        .bg(p.panel)
                        .border_1()
                        .border_color(p.edge)
                        .px_3(),
                );
            } else {
                entry = entry.border_t_1().border_color(p.edge);
            }
            card = card.map(|c| c.child(entry.child(caps)));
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
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(glyph("\u{e721}").text_color(p.dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.input).cleanable(true)),
            )
            .child(
                div()
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(format!("{count} / {}", self.bindings.len())),
            );
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .text_color(p.ink)
            .gap_3()
            .child(header)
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
    use super::{Binding, matches};
    #[test]
    fn search_groups_labels_and_shortcut_spellings() {
        let b = Binding {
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
            group: "预览",
            label: "放大",
            keys: &["+"],
        };
        assert!(matches(&zoom, "+"));
        assert!(!matches(&b, "+"));
        let close = Binding {
            group: "Tabs",
            label: "Close tab",
            keys: &["Ctrl+F4"],
        };
        assert!(matches(&close, "F4"));
        assert!(!matches(&close, "Ctrl+F"));
    }
}
