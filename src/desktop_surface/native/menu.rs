//! OS-owned popup menus. No command string, injected hotkey or foreign menu
//! extension is involved. Actions below always use the existing file backends.
use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, COLOR_MENUTEXT, ClientToScreen, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetSysColor, HBITMAP, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    },
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
    UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
};

#[derive(Clone, Copy)]
enum Action {
    Open,
    Preview,
    Locate,
    Cut,
    Copy,
    Path,
    Rename,
    Recycle,
    Properties,
    Map,
    Weather,
    Widget(&'static str),
    Deadline,
    Seconds,
    TimerNotify,
    ClearTimer,
    AllRules,
    Rule(usize),
    RuleEnabled(bool),
    Monitor,
    ActivityFolder,
    ShelfClear,
    ShelfRemove,
    ShelfPaste,
    Location,
    Source,
    Toggle,
    Previous,
    Next,
    New,
    Paste,
    OpenFolder,
    Refresh,
    Reset,
    Stop,
    Empty,
    Add,
    Retarget,
    Label,
    Title,
    MapChildren,
    Native,
    Back,
    Forward,
    Remove,
    Close,
    ToggleLock,
    AutoFold,
    HoverFolders,
    Arrivals,
    MarkRead,
    ToggleOrder,
    ResetWindow,
    Size(&'static str),
    View(&'static str),
    Density(&'static str),
    Opacity(u32),
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

impl Action {
    fn symbol(self) -> Option<&'static str> {
        Some(match self {
            Self::Open => "\u{e8e5}",
            Self::Preview => "\u{e890}",
            Self::Locate => "\u{e8da}",
            Self::Cut => "\u{e8c6}",
            Self::Copy => "\u{e8c8}",
            Self::Path => "\u{e71b}",
            Self::Rename | Self::Title | Self::Label => "\u{e8ac}",
            Self::Recycle | Self::Empty => "\u{e74d}",
            Self::Properties => "\u{e946}",
            Self::Map => "\u{e8b7}",
            Self::Weather => "\u{e706}",
            Self::Widget("countdown") => "\u{e916}",
            Self::Widget("activity") => "\u{e9d9}",
            Self::Widget(_) => "\u{e7b8}",
            Self::Deadline => "\u{e70f}",
            Self::ShelfRemove => "\u{e738}",
            Self::ShelfClear => "\u{e75c}",
            Self::ShelfPaste => "\u{e77f}",
            Self::ActivityFolder => "\u{e8b7}",
            Self::Monitor => "\u{e9d9}",
            Self::RuleEnabled(true) => "\u{e768}",
            Self::RuleEnabled(false) => "\u{e769}",
            Self::Rule(_) | Self::AllRules | Self::Seconds | Self::TimerNotify => return None,
            Self::ClearTimer => "\u{e711}",
            Self::Location => "\u{e707}",
            Self::Source => "\u{e774}",
            Self::Toggle => "\u{e7b3}",
            Self::Previous | Self::Back => "\u{e76b}",
            Self::Next | Self::Forward => "\u{e76c}",
            Self::New => "\u{e8f4}",
            Self::Paste => "\u{e77f}",
            Self::OpenFolder => "\u{e838}",
            Self::Refresh | Self::Reset | Self::ResetWindow => "\u{e72c}",
            Self::Stop => "\u{e7f4}",
            Self::Add => "\u{e710}",
            Self::Retarget => "\u{e70f}",
            Self::MapChildren => "\u{e8f1}",
            Self::Native => "\u{e8a7}",
            Self::Remove => "\u{e8bb}",
            Self::Close => "\u{e711}",
            // Leave Windows' checkmark column free for choices.
            Self::ToggleLock
            | Self::AutoFold
            | Self::HoverFolders
            | Self::Arrivals
            | Self::MarkRead
            | Self::ToggleOrder
            | Self::Size(_)
            | Self::View(_)
            | Self::Density(_)
            | Self::Opacity(_) => return None,
        })
    }
}

// TrackPopupMenu follows Windows' application theme. A classic COLORREF
// can still be black when Windows paints white text on a dark menu.
fn glyph_color(dark: bool, high_contrast: bool, text: u32) -> u32 {
    if dark && !high_contrast {
        return 0xfff1_f1f1;
    }
    // Preserve the user's menu text color, including custom contrast themes.
    let [r, g, b, _] = text.to_le_bytes();
    u32::from_be_bytes([255, r, g, b])
}

fn menu_color() -> u32 {
    // This owner is a child of the desktop. Theme broadcasts may only
    // reach the top-level shell window, so sample again for each popup.
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let mut light = 1u32;
    let mut len = size_of::<u32>() as u32;
    unsafe {
        let contrast =
            SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, (&raw mut hc).cast(), 0) != 0
                && hc.dwFlags & HCF_HIGHCONTRASTON != 0;
        let dark = RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            windows_sys::core::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut light).cast(),
            &mut len,
        ) == ERROR_SUCCESS
            && light == 0;
        glyph_color(dark, contrast, GetSysColor(COLOR_MENUTEXT))
    }
}

// Windows borrows menu bitmaps. Destroy the menu (including its submenus)
// first, then release all DIBs, even when the user dismissed the popup.
struct MenuGlyph(HBITMAP);
impl Drop for MenuGlyph {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}
impl MenuGlyph {
    fn draw(symbol: &str, edge: i32, color: u32) -> Option<Self> {
        let mut painter = Painter::new(edge, edge)?;
        painter.symbol(0, 0, edge, edge, edge * 7 / 8, color, symbol);
        let bitmap = painter.finish();
        if bitmap.pixels().len() != (edge * edge) as usize
            || !bitmap.pixels().iter().any(|v| *v != 0)
        {
            return None;
        }
        let mut info = BITMAPINFO::default();
        let h = &mut info.bmiHeader;
        h.biSize = std::mem::size_of_val(h) as u32;
        h.biWidth = edge;
        h.biHeight = -edge;
        h.biPlanes = 1;
        h.biBitCount = 32;
        h.biCompression = BI_RGB;
        let mut bits = null_mut();
        let handle = unsafe {
            CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0)
        };
        if handle.is_null() {
            return None;
        }
        let glyph = Self(handle);
        if bits.is_null() {
            return None;
        }
        // Top-down premultiplied BGRA. Both buffers are tightly packed.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bitmap.pixels().as_ptr(),
                bits.cast::<u32>(),
                bitmap.pixels().len(),
            );
        }
        Some(glyph)
    }
}

struct Popup {
    handle: HMENU,
    // A submenu header has no action ID. Record each glyph by menu and
    // position while building, then rasterize at the destination DPI.
    symbols: Vec<(HMENU, u32, &'static str)>,
    bitmaps: Vec<MenuGlyph>,
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                DestroyMenu(self.handle);
            }
        }
    }
}
impl Popup {
    fn new() -> Option<Self> {
        let h = unsafe { CreatePopupMenu() };
        (!h.is_null()).then(|| Self {
            handle: h,
            symbols: vec![],
            bitmaps: vec![],
        })
    }
    fn line(&self) {
        unsafe {
            AppendMenuW(self.handle, MF_SEPARATOR, 0, null());
        }
    }
    fn mark_last(&mut self, symbol: &'static str) {
        let count = unsafe { GetMenuItemCount(self.handle) };
        if count > 0 {
            self.symbols.push((self.handle, count as u32 - 1, symbol));
        }
    }
    fn add(&mut self, list: &mut Vec<Action>, title: &str, action: Action, checked: bool) {
        let flags = MF_STRING | if checked { MF_CHECKED } else { 0 };
        let text = wide(&title.replace('&', "&&"));
        if unsafe { AppendMenuW(self.handle, flags, list.len() + 1, text.as_ptr()) } != 0 {
            list.push(action);
            if let Some(symbol) = action.symbol() {
                self.mark_last(symbol);
            }
        }
    }
    fn group(&mut self, label: &str, symbol: &'static str, menu: Option<Popup>) {
        if let Some(mut menu) = menu
            && unsafe {
                AppendMenuW(
                    self.handle,
                    MF_POPUP,
                    menu.handle as usize,
                    wide(label).as_ptr(),
                )
            } != 0
        {
            // DestroyMenu on the parent now owns this submenu.
            menu.handle = null_mut();
            self.mark_last(symbol);
            self.symbols.append(&mut menu.symbols);
        }
    }
    fn decorate(&mut self, edge: i32, color: u32) {
        for (menu, pos, symbol) in self.symbols.drain(..) {
            let Some(glyph) = MenuGlyph::draw(symbol, edge, color) else {
                continue;
            };
            let item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                hbmpItem: glyph.0,
                ..Default::default()
            };
            if unsafe { SetMenuItemInfoW(menu, pos, 1, &item) } != 0 {
                self.bitmaps.push(glyph);
            }
        }
    }
    fn show(mut self, hwnd: isize, x: i32, y: i32, list: &[Action]) -> Option<Action> {
        let owner = hwnd as HWND;
        let mut pt = POINT { x, y };
        unsafe {
            if owner.is_null() || IsWindow(owner) == 0 || ClientToScreen(owner, &mut pt) == 0 {
                return None;
            }
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let (mut dpi, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            let edge = ((dpi.clamp(96, 480) * 16 + 48) / 96) as i32;
            self.decorate(edge, menu_color());
            let selected = TrackPopupMenu(
                self.handle,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                owner,
                null(),
            );
            if selected <= 0 || IsWindow(owner) == 0 {
                return None;
            }
            list.get((selected - 1) as usize).copied()
        }
    }
}

fn appearance(spec: &Value, list: &mut Vec<Action>) -> Option<Popup> {
    let mut menu = Popup::new()?;
    let mode = spec["view"].as_str().unwrap_or("large");
    for (name, value) in [
        (t("大图标", "Large icons"), "large"),
        (t("图标", "Icons"), "icons"),
        (t("列表", "List"), "list"),
    ] {
        menu.add(list, name, Action::View(value), value == mode);
    }
    if let Some(mut sub) = Popup::new() {
        let current = spec["density"].as_str().unwrap_or("standard");
        for (name, value) in [
            (t("紧凑", "Compact"), "compact"),
            (t("标准", "Standard"), "standard"),
            (t("宽松", "Comfortable"), "comfortable"),
        ] {
            sub.add(list, name, Action::Density(value), value == current);
        }
        menu.group(t("间距", "Spacing"), "\u{e8fd}", Some(sub));
    }
    opacity(&mut menu, spec, list);
    menu.line();
    menu.add(list, t("组件名称", "Widget name"), Action::Title, false);
    menu.add(
        list,
        t("锁定位置和大小", "Lock position and size"),
        Action::ToggleLock,
        spec["windowLocked"] == true,
    );
    menu.add(
        list,
        t("锁定图标顺序", "Lock icon order"),
        Action::ToggleOrder,
        spec["itemOrderLocked"] == true,
    );
    menu.line();
    menu.add(
        list,
        t("重置排列", "Reset layout"),
        Action::ResetWindow,
        false,
    );
    Some(menu)
}
fn opacity(menu: &mut Popup, spec: &Value, list: &mut Vec<Action>) {
    if let Some(mut sub) = Popup::new() {
        let current = (board::background_opacity(spec) * 100.).round() as u32;
        let mut options = vec![10, 20, 32, 40, 50, 60, 75, 90, 100];
        if !options.contains(&current) && (10..=100).contains(&current) {
            options.push(current);
            options.sort_unstable();
        }
        for n in options {
            sub.add(list, &format!("{n}%"), Action::Opacity(n), current == n);
        }
        menu.group(
            t("背景不透明度", "Background opacity"),
            "\u{e706}",
            Some(sub),
        );
    }
}

fn desktop_menu(s: &Scene, list: &mut Vec<Action>) -> Option<Popup> {
    let mut menu = Popup::new()?;
    let mut widgets = Popup::new()?;
    widgets.add(
        list,
        &format!("{}…", t("映射文件夹", "Map folder")),
        Action::Map,
        false,
    );
    widgets.add(list, t("天气…", "Weather…"), Action::Weather, false);
    for kind in ["activity", "shelf", "countdown"] {
        widgets.add(list, widgets::label(kind), Action::Widget(kind), false);
    }
    menu.group(t("添加组件", "Add widget"), "\u{e710}", Some(widgets));
    menu.add(
        list,
        if s.hidden() {
            t("显示桌面图标", "Show desktop icons")
        } else {
            t("隐藏桌面图标", "Hide desktop icons")
        },
        Action::Toggle,
        false,
    );
    if !s.hidden() && s.grid.page > 0 {
        menu.add(list, t("上一页", "Previous page"), Action::Previous, false);
    }
    if !s.hidden() && s.grid.page + 1 < s.grid.pages {
        menu.add(list, t("下一页", "Next page"), Action::Next, false);
    }
    menu.line();
    menu.add(list, t("新建文件夹", "New folder"), Action::New, false);
    menu.add(list, t("粘贴", "Paste"), Action::Paste, false);
    menu.add(
        list,
        t("打开桌面文件夹", "Open Desktop folder"),
        Action::OpenFolder,
        false,
    );
    menu.add(list, t("刷新", "Refresh"), Action::Refresh, false);
    if let Some(mut view) = Popup::new() {
        let selected = s.data["layout"]["desktopSize"].as_str().unwrap_or("medium");
        for (label, value) in [
            (t("大图标", "Large icons"), "large"),
            (t("中图标", "Medium icons"), "medium"),
            (t("小图标", "Small icons"), "small"),
        ] {
            view.add(list, label, Action::Size(value), value == selected);
        }
        view.line();
        view.add(list, t("重置排列", "Reset layout"), Action::Reset, false);
        menu.group(t("视图", "View"), "\u{eca5}", Some(view));
    }
    menu.line();
    menu.add(
        list,
        t("恢复 Windows 桌面", "Restore Windows desktop"),
        Action::Stop,
        false,
    );
    Some(menu)
}

fn rule_menu(s: &Scene, id: &str, list: &mut Vec<Action>) -> Option<Popup> {
    let mut menu = Popup::new()?;
    for (index, rule) in s.feed.rules().iter().enumerate() {
        let suffix = if rule["enabled"] == true {
            ""
        } else {
            t("（已暂停）", " (paused)")
        };
        let path = strval(rule, "folder");
        menu.add(
            list,
            &format!("{path}{suffix}"),
            Action::Rule(index),
            s.spec(id)["ruleId"] == rule["ruleId"],
        );
    }
    Some(menu)
}

fn window_menu(
    s: &Scene,
    id: &str,
    group: &str,
    tab: bool,
    list: &mut Vec<Action>,
) -> Option<Popup> {
    let spec = s.spec(id);
    let ids = array(&spec["ids"]);
    let mut menu = Popup::new()?;
    if desktop_data::utility_card(spec) {
        match strval(spec, "kind") {
            "activity" => {
                menu.add(
                    list,
                    t("文件夹监控", "Folder monitor"),
                    Action::Monitor,
                    false,
                );
                menu.line();
                menu.add(
                    list,
                    t("全部监控规则", "All monitor rules"),
                    Action::AllRules,
                    strval(spec, "path").is_empty() && strval(spec, "ruleId").is_empty(),
                );
                if !s.feed.rules().is_empty() {
                    menu.group(
                        t("监控规则", "Monitor rules"),
                        "\u{e8fd}",
                        rule_menu(s, id, list),
                    );
                }
                menu.add(
                    list,
                    t("选择文件夹…", "Choose folder…"),
                    Action::ActivityFolder,
                    false,
                );
                if let Some(rule) = s.feed.single_rule(id) {
                    let enabled = rule["enabled"] == true;
                    menu.add(
                        list,
                        if enabled {
                            t("暂停监控", "Pause monitoring")
                        } else {
                            t("恢复监控", "Resume monitoring")
                        },
                        Action::RuleEnabled(!enabled),
                        false,
                    );
                }
            }
            "shelf" => {
                menu.add(
                    list,
                    t("从剪贴板添加", "Add from clipboard"),
                    Action::ShelfPaste,
                    false,
                );
                if !s.stash.rows().is_empty() {
                    menu.add(
                        list,
                        t("清空暂存…", "Clear shelf…"),
                        Action::ShelfClear,
                        false,
                    );
                }
            }
            _ => {
                if spec["kind"] == "countdown" {
                    menu.add(
                        list,
                        t("设置倒计时…", "Set countdown…"),
                        Action::Deadline,
                        false,
                    );
                }
                menu.add(
                    list,
                    t("显示秒数", "Show seconds"),
                    Action::Seconds,
                    spec["seconds"] == true,
                );
                menu.add(
                    list,
                    t("到时提醒", "Notify when finished"),
                    Action::TimerNotify,
                    spec["notify"] != false,
                );
                if spec["deadline"].is_string() {
                    menu.add(
                        list,
                        t("清除倒计时", "Clear countdown"),
                        Action::ClearTimer,
                        false,
                    );
                }
            }
        }
        menu.line();
        menu.add(list, t("组件名称…", "Widget name…"), Action::Title, false);
        menu.add(
            list,
            t("自动折叠", "Auto-collapse"),
            Action::AutoFold,
            spec["autoFold"] == true,
        );
        menu.add(
            list,
            t("锁定位置和大小", "Lock position and size"),
            Action::ToggleLock,
            spec["windowLocked"] == true,
        );
        opacity(&mut menu, spec, list);
        menu.add(
            list,
            t("重置排列", "Reset layout"),
            Action::ResetWindow,
            false,
        );
        menu.line();
        menu.add(list, t("移除组件", "Remove widget"), Action::Close, false);
        return Some(menu);
    }
    if crate::weather::is_widget(spec) {
        menu.add(
            list,
            t("更换城市…", "Change location…"),
            Action::Location,
            false,
        );
        menu.add(
            list,
            &format!("{}\tF5", t("刷新", "Refresh")),
            Action::Refresh,
            false,
        );
        menu.line();
        menu.add(
            list,
            t("自动折叠", "Auto-collapse"),
            Action::AutoFold,
            spec["autoFold"] == true,
        );
        menu.add(
            list,
            t("锁定位置和大小", "Lock position and size"),
            Action::ToggleLock,
            spec["windowLocked"] == true,
        );
        opacity(&mut menu, &s.effective_spec(spec), list);
        menu.add(
            list,
            t("重置排列", "Reset layout"),
            Action::ResetWindow,
            false,
        );
        menu.line();
        menu.add(list, crate::weather::PROVIDER.name(), Action::Source, false);
        menu.add(
            list,
            t("移除天气组件", "Remove weather widget"),
            Action::Close,
            false,
        );
        return Some(menu);
    }
    menu.add(
        list,
        t("自动折叠", "Auto-collapse"),
        Action::AutoFold,
        spec["autoFold"] == true,
    );
    menu.add(
        list,
        t("悬停展开文件夹", "Expand folders on hover"),
        Action::HoverFolders,
        spec["expandFolders"] != false,
    );
    if s.pin(group) {
        menu.add(list, t("刷新", "Refresh"), Action::Refresh, false);
        menu.add(list, t("组件名称", "Widget name"), Action::Title, false);
        menu.group(
            t("布局与外观", "Layout and appearance"),
            "\u{e713}",
            appearance(&s.effective_spec(spec), list),
        );
        menu.line();
        menu.add(
            list,
            t("取消固定搜索", "Unpin search"),
            Action::Close,
            false,
        );
        return Some(menu);
    }
    menu.add(
        list,
        t("标记新文件", "Highlight new items"),
        Action::Arrivals,
        spec["showArrivals"] != false,
    );
    if ids
        .iter()
        .filter_map(Value::as_str)
        .any(|k| s.activity.count(k) > 0)
    {
        menu.add(
            list,
            t("全部标为已读", "Mark all as read"),
            Action::MarkRead,
            false,
        );
    }
    menu.line();
    menu.add(
        list,
        t("用青屿打开此目录", "Open in FileSkiff"),
        Action::OpenFolder,
        false,
    );
    menu.add(
        list,
        t("打开原生映射窗口", "Open native folder board"),
        Action::Native,
        false,
    );
    menu.add(list, t("复制路径", "Copy path"), Action::Path, false);
    menu.add(list, t("刷新", "Refresh"), Action::Refresh, false);
    menu.line();
    if !tab {
        menu.add(list, t("新建文件夹", "New folder"), Action::New, false);
        menu.add(list, t("粘贴", "Paste"), Action::Paste, false);
        menu.line();
    }
    menu.add(
        list,
        t("添加文件夹标签页", "Add folder tab"),
        Action::Add,
        false,
    );
    menu.add(list, t("编辑映射", "Edit mapping"), Action::Retarget, false);
    menu.add(list, t("标签页名称", "Tab name"), Action::Label, false);
    if ids.len() == 1
        && array(&s.group(group)["items"])
            .iter()
            .any(|v| v["isDir"] == true)
    {
        menu.add(
            list,
            t("子文件夹分标签显示", "Show subfolders as tabs"),
            Action::MapChildren,
            false,
        );
    }
    if tab && let Some(at) = ids.iter().position(|v| v == group) {
        if at > 0 {
            menu.add(list, t("向左移动", "Move left"), Action::Back, false);
        }
        if at + 1 < ids.len() {
            menu.add(list, t("向右移动", "Move right"), Action::Forward, false);
        }
    }
    menu.group(
        t("布局与外观", "Layout and appearance"),
        "\u{e713}",
        appearance(&s.effective_spec(spec), list),
    );
    menu.line();
    if ids.len() > 1 {
        menu.add(list, t("关闭标签页", "Close tab"), Action::Remove, false);
    }
    menu.add(list, t("关闭组件", "Close widget"), Action::Close, false);
    Some(menu)
}

fn item_menu(s: &Scene, key: &str, list: &mut Vec<Action>) -> Option<Popup> {
    let mut menu = Popup::new()?;
    if key == BIN {
        menu.add(
            list,
            t("打开回收站", "Open Recycle Bin"),
            Action::Open,
            false,
        );
        if !s.scoped && !s.bin_busy {
            menu.add(
                list,
                t("清空回收站", "Empty Recycle Bin"),
                Action::Empty,
                false,
            );
        }
        menu.line();
        menu.add(list, t("刷新", "Refresh"), Action::Refresh, false);
        return Some(menu);
    }
    if widgets::collection_key(key) {
        if widgets::usable(s.item(key)) {
            menu.add(
                list,
                t("打开所在位置", "Open file location"),
                Action::Locate,
                false,
            );
            menu.add(list, t("打开", "Open"), Action::Open, false);
            menu.add(list, t("快速预览", "Quick Look"), Action::Preview, false);
            menu.line();
            menu.add(list, t("复制", "Copy"), Action::Copy, false);
            menu.add(list, t("复制路径", "Copy path"), Action::Path, false);
            menu.add(list, t("属性", "Properties"), Action::Properties, false);
        } else if key.starts_with("activity-") {
            menu.add(list, t("复制路径", "Copy path"), Action::Path, false);
        }
        if key.starts_with("stash:") {
            if widgets::usable(s.item(key)) {
                menu.line();
            }
            menu.add(
                list,
                t("移出暂存", "Remove from shelf"),
                Action::ShelfRemove,
                false,
            );
        }
        return Some(menu);
    }
    menu.add(list, t("打开", "Open"), Action::Open, false);
    menu.add(list, t("快速预览", "Quick Look"), Action::Preview, false);
    menu.add(
        list,
        t("打开所在位置", "Open file location"),
        Action::Locate,
        false,
    );
    menu.line();
    let pinned = s.focus.as_ref().is_some_and(|h| s.pin(h.group()));
    if !pinned {
        menu.add(list, t("剪切", "Cut"), Action::Cut, false);
    }
    menu.add(list, t("复制", "Copy"), Action::Copy, false);
    menu.add(list, t("复制路径", "Copy path"), Action::Path, false);
    if !pinned && s.selected.len() == 1 {
        menu.add(list, t("重命名", "Rename"), Action::Rename, false);
    }
    if !pinned {
        menu.add(
            list,
            t("移到回收站", "Move to Recycle Bin"),
            Action::Recycle,
            false,
        );
    }
    menu.line();
    menu.add(list, t("属性", "Properties"), Action::Properties, false);
    Some(menu)
}
fn remove_tab(spec: &mut Value, group: &str) -> bool {
    let selected = spec["selectedGroupId"] == group;
    if let Some(ids) = spec["ids"].as_array_mut()
        && let Some(at) = ids.iter().position(|v| v == group)
    {
        ids.remove(at);
        if ids.is_empty() {
            return true;
        }
        if selected {
            spec["selectedGroupId"] = ids[at.min(ids.len() - 1)].clone();
        }
    }
    false
}

impl Scene {
    pub(super) fn menu(&mut self, hit: Option<Hit>, x: i32, y: i32) {
        let mut actions = vec![];
        let popup = match &hit {
            None => desktop_menu(self, &mut actions),
            Some(Hit::Item(_, _, key)) => {
                if !self.selected.contains(key) || key == BIN {
                    self.selected.clear();
                    self.selected.insert(key.clone());
                }
                self.focus = hit.clone();
                self.invalidate_all();
                item_menu(self, key, &mut actions)
            }
            Some(Hit::Tab(win, group)) => window_menu(self, win, group, true, &mut actions),
            Some(other) => {
                let win = other.window();
                window_menu(self, win, self.active(win), false, &mut actions)
            }
        };
        if let Some(op) = popup.and_then(|p| p.show(self.hwnd, x, y, &actions)) {
            self.menu_action(op, hit.as_ref());
        }
    }

    fn menu_action(&mut self, op: Action, hit: Option<&Hit>) {
        let win = hit.map_or("", Hit::window);
        let key = hit.map_or("", Hit::key);
        let group = if win.is_empty() {
            DESK.to_owned()
        } else if let Some(g) = hit.map(Hit::group).filter(|g| !g.is_empty()) {
            g.to_owned()
        } else {
            self.active(win).to_owned()
        };
        let path = strval(self.group(&group), "path").to_owned();
        let spec = self.spec(win);
        match op {
            Action::Deadline => {
                let value = spec["durationMinutes"]
                    .as_u64()
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| strval(spec, "deadline").to_owned());
                self.ask(TextAction::Deadline(win.into()), &value, false);
            }
            Action::Widget(kind) => self.add_widget(kind, self.mouse),
            Action::ClearTimer => self.clear_countdown(win),
            Action::Seconds | Action::TimerNotify => {
                if let Some(w) = self.spec_mut(win).filter(|s| widgets::time_card(s)) {
                    match op {
                        Action::Seconds => w["seconds"] = json!(w["seconds"] != true),
                        _ => w["notify"] = json!(w["notify"] == false),
                    }
                    self.invalidate(win);
                    self.save();
                }
            }
            Action::ActivityFolder => self.choose_dir(
                strval(spec, "path").to_owned(),
                Reply::ActivityFolder(win.to_owned()),
            ),
            Action::AllRules => self.select_activity(win, None),
            Action::Rule(index) => {
                if let Some(rule) = self.feed.rules().get(index).cloned() {
                    self.select_activity(win, Some(rule));
                }
            }
            Action::RuleEnabled(enabled) => {
                if let Some(rule) = self.feed.single_rule(win).cloned() {
                    self.feed.toggle(rule, enabled);
                    self.reschedule_widgets();
                }
            }
            Action::Monitor => self.feed.open(),
            Action::ShelfRemove => self.remove_from_shelf(),
            Action::ShelfPaste => self.stash.paste(),
            Action::ShelfClear => {
                let question = t(
                    "清空暂存清单？原文件会保留。",
                    "Clear the shelf? Original files will be kept.",
                );
                if unsafe {
                    MessageBoxW(
                        self.hwnd as HWND,
                        wide(question).as_ptr(),
                        wide(widgets::label("shelf")).as_ptr(),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                    )
                } == IDYES
                {
                    self.stash.clear();
                }
            }
            Action::Path if widgets::collection_key(key) => {
                let paths = self
                    .collection_selection()
                    .unwrap_or_default()
                    .iter()
                    .map(|r| strval(r, "path"))
                    .collect::<Vec<_>>()
                    .join("\r\n");
                if !paths.is_empty() {
                    let args = json!({"op":"run","kind":"text","data":paths});
                    if key.starts_with("stash:") {
                        self.send_paths(args, Reply::Action);
                    } else {
                        self.send(args, Reply::Action);
                    }
                }
            }
            Action::Open | Action::Properties | Action::Locate if widgets::collection_key(key) => {
                self.collection_action(
                    key,
                    match op {
                        Action::Properties => "properties",
                        Action::Locate => "locate",
                        _ if self.item(key)["isDir"] == true => "folder",
                        _ => "file",
                    },
                );
            }
            Action::Open => {
                if let Some(h) = hit {
                    self.open(h);
                }
            }
            Action::Preview => {
                if let Some(h) = hit {
                    self.preview(h);
                }
            }
            Action::Cut | Action::Copy => {
                self.copy(matches!(op, Action::Cut));
            }
            Action::Path | Action::Properties | Action::OpenFolder | Action::Locate => {
                let (kind, data) = match op {
                    Action::Path => (
                        "text",
                        if key.is_empty() {
                            path
                        } else {
                            self.list_paths().join("\r\n")
                        },
                    ),
                    Action::Properties => ("properties", strval(self.item(key), "path").to_owned()),
                    Action::Locate => ("locate", strval(self.item(key), "path").to_owned()),
                    _ => ("folder", path),
                };
                if !data.is_empty() {
                    self.send(json!({"op":"run","kind":kind,"data":data}), Reply::Action);
                }
            }
            Action::Rename => {
                let row = self.item(key);
                let name = strval(row, "name").to_owned();
                let path = strval(row, "path").to_owned();
                let file = row["isDir"] != true;
                if !path.is_empty() {
                    self.ask(TextAction::Rename(path), &name, file);
                }
            }
            Action::Recycle => {
                self.recycle();
            }
            Action::New => self.ask(TextAction::New(path), t("新建文件夹", "New folder"), false),
            Action::Paste => {
                self.paste(&path);
            }
            Action::Weather => self.choose_weather(""),
            Action::Location => self.choose_weather(win),
            Action::Source => {
                self.weather_tool(win, "source");
            }
            Action::Refresh if crate::weather::is_widget(spec) => {
                self.weather_tool(win, "refresh");
            }
            Action::Refresh => {
                self.refresh_icons();
            }
            Action::Toggle => {
                self.toggle();
            }
            Action::Previous => self.desktop_page(self.page.saturating_sub(1)),
            Action::Next => self.desktop_page(self.page.saturating_add(1)),
            Action::Size(value) => {
                self.data["layout"]["desktopSize"] = value.into();
                self.desktop_page(0);
                self.invalidate_all();
                self.save();
            }
            Action::Reset => {
                self.data["layout"]["spots"] = json!({});
                self.invalidate_all();
                self.save();
            }
            Action::Stop => self.stop_requested = true,
            Action::Empty => {
                if !self.scoped && !self.bin_busy {
                    self.bin_busy = self.send(json!({"op":"binPrepare"}), Reply::PrepareBin);
                }
            }
            Action::Map | Action::Add | Action::Retarget => {
                let reply = match op {
                    Action::Map => Reply::Folder(None),
                    Action::Add => Reply::Folder(Some(win.to_owned())),
                    _ => Reply::Retarget(group),
                };
                self.choose_dir(path, reply);
            }
            Action::Title => {
                let label = strval(spec, "title").to_owned();
                self.ask(TextAction::Title(win.to_owned()), &label, false);
            }
            Action::Label => {
                let label = strval(self.group(&group), "title").to_owned();
                self.ask(TextAction::Label(group), &label, false);
            }
            Action::MapChildren => self.edit(
                json!({"action":"mapChildren","windowId":win,"groupId":group}),
                Reply::Edit,
            ),
            Action::Native => {
                self.send(json!({"op":"mappingTrial","windowId":win}), Reply::Action);
            }
            Action::Remove => self.close_tab(win, &group),
            Action::Close => self.close_board(win),
            Action::AutoFold => self.toggle_fold(win),
            Action::MarkRead | Action::Arrivals => {
                let ids = spec["ids"].clone();
                self.activity.clear(array(&ids));
                if matches!(op, Action::Arrivals)
                    && let Some(s) = self.spec_mut(win)
                {
                    s["showArrivals"] = json!(s["showArrivals"] == false);
                    self.save();
                }
                self.invalidate(win)
            }
            _ => {
                let effective = self.effective_spec(self.spec(win));
                let Some(board) = self.spec_mut(win) else {
                    return;
                };
                match op {
                    Action::Back | Action::Forward => {
                        let Some(ids) = board["ids"].as_array_mut() else {
                            return;
                        };
                        let Some(i) = ids.iter().position(|id| id == &group) else {
                            return;
                        };
                        let to = if matches!(op, Action::Back) {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(ids.len() - 1)
                        };
                        ids.swap(i, to);
                    }
                    Action::ToggleLock => {
                        board["windowLocked"] = json!(effective["windowLocked"] != true)
                    }
                    Action::ToggleOrder => {
                        board["itemOrderLocked"] = json!(effective["itemOrderLocked"] != true)
                    }
                    Action::HoverFolders => {
                        board["expandFolders"] = json!(effective["expandFolders"] == false)
                    }
                    Action::Density(v) => board["density"] = v.into(),
                    Action::Opacity(v) => board["opacity"] = json!(f64::from(v) / 100.),
                    Action::View(v) => board["view"] = v.into(),
                    Action::ResetWindow => board["board"] = Value::Null,
                    _ => return,
                }
                self.invalidate(win);
                self.save();
            }
        }
    }
    fn choose_dir(&mut self, path: String, reply: Reply) {
        if !self.waiting.values().any(|v| {
            matches!(
                v,
                Reply::Folder(_) | Reply::Retarget(_) | Reply::ActivityFolder(_)
            )
        }) {
            self.send(json!({"op":"choose","path":path}), reply);
        }
    }
    pub(super) fn tool(&mut self, win: &str, name: &str) {
        if self.weather_tool(win, name) {
            return;
        }
        if self.visit.is_some() {
            match name {
                "close" => return self.dismiss_visit(true),
                "back-widget" | "next-widget" => return self.switch_widget(name == "next-widget"),
                "search" | "clear" | "prev" | "next" | "refresh" | "next-page" | "prev-page" => {}
                _ => return,
            }
        }
        if let Some(m) = widgets::preset(name) {
            self.set_deadline(win, &m.to_string());
            return;
        }
        match name {
            "monitor" => self.feed.open(),
            "rule-source" => self.menu(Some(Hit::Body(win.into())), self.mouse.0, self.mouse.1),
            "deadline" | "timer-reset" => {
                self.menu_action(Action::Deadline, Some(&Hit::Body(win.into())))
            }
            "timer-repeat" => {
                if let Some(m) = self.spec(win)["durationMinutes"]
                    .as_u64()
                    .filter(|m| *m > 0)
                {
                    self.set_deadline(win, &m.to_string());
                }
            }
            "activity-folder" => {
                self.menu_action(Action::ActivityFolder, Some(&Hit::Body(win.into())))
            }
            "shelf-paste" => self.stash.paste(),
            "fold" => self.toggle_fold(win),
            "refresh" => self.refresh_icons(),
            "next-page" | "prev-page" => self.turn_search(win, name == "next-page"),
            "search" | "clear" => {
                if self.folded(win) {
                    self.reveal_for_key(win);
                }
                if let Some(view) = self.views.get_mut(win) {
                    view.query = if name == "search" && view.query.is_empty() {
                        " ".into()
                    } else {
                        String::new()
                    };
                    view.scroll = 0;
                }
                self.reset_query_selection(win);
            }
            "up" => {
                let active = self.active(win).to_owned();
                let group = self.group(&active);
                let path = Path::new(strval(group, "path"));
                if path != Path::new(strval(group, "root"))
                    && let Some(parent) = path.parent().and_then(Path::to_str).map(str::to_owned)
                {
                    self.browse(&active, &parent);
                }
            }
            "prev" | "next" => {
                let spec = self.spec(win);
                let ids = array(&spec["ids"]);
                if let Some(i) = ids.iter().position(|v| v == self.active(win)) {
                    let n = ids.len();
                    let j = (i + if name == "prev" { n - 1 } else { 1 }) % n;
                    if let Some(group) = ids[j].as_str().map(str::to_owned) {
                        self.switch(win, &group, true);
                    }
                }
            }
            "settings" => {
                let mut actions = vec![];
                if let Some(op) = appearance(&self.effective_spec(self.spec(win)), &mut actions)
                    .and_then(|m| m.show(self.hwnd, self.mouse.0, self.mouse.1, &actions))
                {
                    self.menu_action(op, Some(&Hit::Body(win.to_owned())));
                }
            }
            "more" => self.menu(Some(Hit::Body(win.to_owned())), self.mouse.0, self.mouse.1),
            "close" => self.close_board(win),
            "open" => self.menu_action(Action::OpenFolder, Some(&Hit::Body(win.to_owned()))),
            "add" => self.menu_action(Action::Add, Some(&Hit::Body(win.to_owned()))),
            _ => {}
        }
    }
    pub(super) fn ask(&mut self, action: TextAction, initial: &str, file: bool) {
        if self.waiting.values().any(|v| matches!(v, Reply::Text(_))) {
            return;
        }
        let (title, label) = match &action {
            TextAction::Deadline(..) => (
                t("设置倒计时", "Set countdown"),
                t(
                    "输入分钟数，或日期和时间",
                    "Enter minutes or a date and time",
                ),
            ),
            TextAction::New(path) if !path.is_empty() => (
                t("新建文件夹", "New folder"),
                t("文件夹名称", "Folder name"),
            ),
            TextAction::Rename(path) if !path.is_empty() => {
                (t("重命名", "Rename"), t("名称", "Name"))
            }
            TextAction::Title(_) => (
                t("布局与外观", "Layout and appearance"),
                t("组件名称", "Widget name"),
            ),
            TextAction::Label(_) => (t("编辑映射", "Edit mapping"), t("标签页名称", "Tab name")),
            _ => return,
        };
        let placeholder = if matches!(&action, TextAction::Deadline(..)) {
            t(
                "例如 25 或 2027-05-01 09:00",
                "For example, 25 or 2027-05-01 09:00",
            )
        } else if let TextAction::Title(win) = &action {
            let single = match array(&self.spec(win)["ids"]) {
                [id] => self.group(id.as_str().unwrap_or_default())["title"].as_str(),
                _ => None,
            };
            if desktop_data::utility_card(self.spec(win)) {
                widgets::label(strval(self.spec(win), "kind"))
            } else {
                desktop_data::widget_title(None, single)
            }
        } else {
            ""
        };
        self.send(
            json!({"op":"prompt","title":title,"label":label,"initial":initial,
                "placeholder":placeholder,"file":file,"language":crate::i18n::tag(),"dark":null}),
            Reply::Text(action),
        );
    }
    pub(super) fn submit_text(&mut self, action: TextAction, value: &str) {
        match action {
            TextAction::Deadline(id) => self.set_deadline(&id, value),
            TextAction::New(path) | TextAction::Rename(path)
                if value.is_empty() || path.is_empty() => {}
            TextAction::Rename(path) => {
                self.send(
                    json!({"op":"rename","path":path,"name":value}),
                    Reply::Files,
                );
            }
            TextAction::New(path) => {
                self.send(
                    json!({"op":"newFolder","path":path,"name":value}),
                    Reply::Files,
                );
            }
            TextAction::Title(win) => {
                if let Some(b) = self.spec_mut(&win) {
                    b["title"] = value.into();
                    self.invalidate(&win);
                    self.save();
                }
            }
            TextAction::Label(group) => {
                let title = if value.is_empty() {
                    let root = strval(self.group(&group), "root");
                    Path::new(root)
                        .file_name()
                        .and_then(|v| v.to_str())
                        .unwrap_or(root)
                } else {
                    value
                };
                self.edit(
                    json!({"action":"editGroup","id":group,"title":title}),
                    Reply::Edit,
                );
            }
        }
    }
    fn close_board(&mut self, id: &str) {
        if let Some(rows) = self.data["layout"]["windows"].as_array_mut() {
            rows.retain(|row| row["id"] != id);
        }
        self.views.remove(id);
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
        self.hover = None;
        self.invalidate_all();
        self.save();
    }
    pub(super) fn close_tab(&mut self, win: &str, group: &str) {
        let Some(spec) = self.spec_mut(win) else {
            return;
        };
        if remove_tab(spec, group) {
            self.close_board(win);
            return;
        }
        self.selected.clear();
        self.focus = Some(Hit::Body(win.to_owned()));
        self.anchor = None;
        if let Some(v) = self.views.get_mut(win) {
            v.query.clear();
            v.scroll = 0;
        }
        self.invalidate(win);
        self.save();
        self.load();
    }
    pub(super) fn add_tab(&mut self, win: Option<String>, key: String) {
        if let Some(id) = win
            && let Some(spec) = self.spec_mut(&id)
        {
            let Some(ids) = spec["ids"].as_array_mut() else {
                return;
            };
            if !ids.iter().any(|k| k == &key) {
                ids.push(key.clone().into());
            }
            spec["selectedGroupId"] = key.into();

            if let Some(v) = self.views.get_mut(&id) {
                v.query.clear();
                v.scroll = 0;
            }
        } else {
            let Some(list) = self.data["layout"]["windows"].as_array_mut() else {
                return;
            };
            let at = self
                .screens
                .iter()
                .position(|v| v.area.contains(self.mouse.0, self.mouse.1))
                .unwrap_or_default();
            let Some(mon) = self.screens.get(at) else {
                return;
            };
            let m = mon.area;
            let width = (m.w * 2 / 5).max(mon.px(390)).min(m.w);
            let height = (m.h * 2 / 5).max(mon.px(210)).min(m.h);
            let r = Rect {
                x: self.mouse.0 - mon.px(24),
                y: self.mouse.1 - mon.px(16),
                w: width,
                h: height,
            }
            .clip(m);
            list.push(json!({"id":format!("desk-{}",crate::automation::unique()),"ids":[key],"selectedGroupId":key,
                "board":mon.fractions(r,at),"view":"large","opacity":board::DEFAULT_BACKGROUND_OPACITY}));
        }
        self.invalidate_all();
        // A formerly hidden mapping has no listing until the new window
        // membership is committed. Re-read through the regular watcher path.
        self.save();
        self.load();
    }
    pub(super) fn confirm_bin(&mut self, data: Value) {
        if self.scoped {
            return;
        }
        let count = data["count"].as_u64().unwrap_or(0);
        if count == 0 {
            self.note(t("回收站为空", "The Recycle Bin is empty"));
            return;
        }
        let Some(token) = data["token"].as_str().filter(|v| !v.is_empty()) else {
            return;
        };
        let n = count;
        let question = crate::i18n::fmt!("确定永久删除回收站中的全部 {n} 项吗？","Permanently delete all {n} items in the Recycle Bin?";n);
        let title = t("清空回收站", "Empty Recycle Bin");
        let body = format!(
            "{}\n\n{}",
            question,
            t("此操作无法撤销。", "This cannot be undone.")
        );
        // Do not disable the shell's top-level desktop window. A close,
        // timeout or API failure is never interpreted as confirmation.
        let accepted = unsafe {
            MessageBoxW(
                null_mut(),
                wide(&body).as_ptr(),
                wide(title).as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
            ) == IDYES
        };
        if !accepted {
            self.send(json!({"op":"binDiscard","token":token}), Reply::Action);
            return;
        }
        self.bin_busy=self.send(json!({"op":"binCommit","acknowledged":true,"token":token,"job":self.seq+1,"owner":self.hwnd}),Reply::EmptyBin);
    }
}
#[cfg(test)]
mod tests {
    use super::{Action, Scene, desktop_menu, glyph_color, json, remove_tab};
    #[test]
    fn desktop_paging_via_menu_resets_keyboard_and_range_selection() {
        let (tx, _rx) = std::sync::mpsc::sync_channel(8);
        let mut s = Scene::new(tx, true, 0, None);
        s.grid.pages = 2;
        let item = super::Hit::Item(String::new(), super::DESK.to_owned(), "first".into());
        s.select(item.clone(), 0);
        s.menu_action(Action::Previous, None);
        assert_eq!(s.selected.len(), 1);
        s.menu_action(Action::Next, None);
        assert!(s.selected.is_empty() && s.anchor.is_none() && s.focus.is_none());
        s.select(item, 0);
        s.menu_action(Action::Previous, None);
        assert!(s.selected.is_empty() && s.anchor.is_none() && s.focus.is_none());
    }
    #[test]
    fn menu_palette_follows_windows_and_preserves_contrast_text() {
        // The same black legacy COLORREF is returned under both app themes.
        assert_eq!(glyph_color(false, false, 0), 0xff00_0000);
        assert_eq!(glyph_color(true, false, 0), 0xfff1_f1f1);
        for dark in [false, true] {
            assert_eq!(glyph_color(dark, true, 0x0033_ccff), 0xffff_cc33);
        }
    }

    #[test]
    fn desktop_icons_and_view_header_have_visible_ink_at_each_dpi() {
        use windows_sys::Win32::Graphics::Gdi::{BITMAP, GetObjectW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetSubMenu};
        let (tx, _rx) = std::sync::mpsc::sync_channel(4);
        let scene = Scene::new(tx, true, 0, None);
        for edge in [16, 20, 24, 32] {
            for dark in [false, true] {
                let mut commands = vec![];
                let mut menu = desktop_menu(&scene, &mut commands).unwrap();
                assert_eq!(
                    menu.symbols
                        .iter()
                        .filter(|(h, _, _)| *h == menu.handle)
                        .count(),
                    8
                );
                let widgets = unsafe { GetSubMenu(menu.handle, 0) };
                assert!(!widgets.is_null());
                assert_eq!(unsafe { GetMenuItemCount(widgets) }, 5);
                assert!(matches!(
                    commands.as_slice(),
                    [
                        Action::Map,
                        Action::Weather,
                        Action::Widget("activity"),
                        Action::Widget("shelf"),
                        Action::Widget("countdown"),
                        ..
                    ]
                ));
                assert_eq!(
                    menu.symbols
                        .iter()
                        .filter(|(h, _, _)| *h == widgets)
                        .count(),
                    5
                );
                menu.decorate(edge, glyph_color(dark, false, 0));
                // Eight desktop entries, five widget types, plus Reset.
                assert_eq!(menu.bitmaps.len(), 14);
                for glyph in &menu.bitmaps {
                    let mut bitmap = BITMAP::default();
                    let n = size_of::<BITMAP>() as i32;
                    // The menu owns a top-down 32-bit DIB until this loop ends.
                    assert_eq!(
                        unsafe { GetObjectW(glyph.0, n, (&raw mut bitmap).cast()) },
                        n
                    );
                    assert_eq!(
                        (bitmap.bmWidth, bitmap.bmHeight, bitmap.bmWidthBytes),
                        (edge, edge, 4 * edge)
                    );
                    assert!(!bitmap.bmBits.is_null());
                    let pixels = unsafe {
                        std::slice::from_raw_parts(
                            bitmap.bmBits.cast::<u32>(),
                            (edge * edge) as usize,
                        )
                    };
                    let bg = if dark { 44u32 } else { 255u32 };
                    let strong = pixels
                        .iter()
                        .filter(|&&v| {
                            let alpha = v >> 24;
                            let channel = (v & 255) + (bg * (255 - alpha) + 127) / 255;
                            channel.abs_diff(bg) > 90
                        })
                        .count();
                    assert!(
                        strong >= 8,
                        "edge {edge}, dark {dark}, visible pixels {strong}"
                    );
                }
            }
        }
    }
    #[test]
    fn menu_actions_preserve_native_checkmarks() {
        assert!(Action::Preview.symbol().is_some());
        assert!(Action::View("large").symbol().is_none());
        assert!(Action::Opacity(32).symbol().is_none());
        assert!(Action::ToggleLock.symbol().is_none());
    }
    #[test]
    fn closing_a_tab_keeps_neighbours_and_window_preferences() {
        let mut spec =
            json!({"title":"自定义","opacity":0.38,"ids":["a","b","c"],"selectedGroupId":"b"});
        assert!(!remove_tab(&mut spec, "b"));
        assert_eq!(spec["ids"], json!(["a", "c"]));
        assert_eq!(spec["selectedGroupId"], "c");
        assert_eq!(spec["title"], "自定义");
        assert_eq!(spec["opacity"], 0.38);
        assert!(!remove_tab(&mut spec, "a"));
        assert_eq!(spec["selectedGroupId"], "c");
        assert!(remove_tab(&mut spec, "c"));
    }
}
