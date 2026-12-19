//! No-activate companion strip. It belongs to our own thread, never to the
//! application's window tree, so closing it cannot close the host dialog.
use super::target::Target;
use crate::{i18n::t, user_registry::wide};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_SELECTED},
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const CLASS: *const u16 = w!("FileSkiff.DialogAssist.1");
pub(super) const CLICK: u32 = WM_APP + 443;
pub(super) const FIRST: usize = 101;
pub(super) const LAST: usize = 108;
const BG: u32 = 0x002b231d;
const PRIMARY: u32 = 0x00646e00;
const HOVER: u32 = 0x00483e35;
const TEXT: u32 = 0x00f6f0eb;
const LABELS: usize = LAST - FIRST + 1;
fn labels() -> [&'static str; LABELS] {
    [
        t("当前目录", "Current folder"),
        t("青屿选择", "Choose with FileSkiff"),
        t("搜索", "Search"),
        t("暂存", "Shelf"),
        t("最近", "Recent"),
        t("常用位置", "Favorites"),
        t("标签页", "Folder tabs"),
        t("下载", "Downloads"),
    ]
}
fn fill(dc: HDC, rect: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, rect, brush);
        DeleteObject(brush);
    }
}
// A stock button sets keyboard focus on button-down, even under a
// WS_EX_NOACTIVATE parent. Keep the parent application's edit in focus.
// Only our own local child controls use this subclass.
unsafe extern "system" fn button_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(h);
                SendMessageW(h, BM_SETSTATE, 1, 0);
                return 0;
            }
            WM_CAPTURECHANGED => {
                SendMessageW(h, BM_SETSTATE, 0, 0);
                return 0;
            }
            WM_LBUTTONUP | BM_CLICK => {
                if msg == WM_LBUTTONUP {
                    if GetCapture() != h {
                        return 0;
                    }
                    ReleaseCapture();
                    let mut r = RECT::default();
                    let hit = POINT {
                        x: lp as i16 as i32,
                        y: (lp >> 16) as i16 as i32,
                    };
                    if GetClientRect(h, &mut r) == 0 || PtInRect(&r, hit) == 0 {
                        return 0;
                    }
                }
                if IsWindowVisible(h) != 0 {
                    PostMessageW(GetParent(h), CLICK, id, h as isize);
                }
                return 0;
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(h, Some(button_proc), id);
            }
            _ => (),
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}
unsafe extern "system" fn procedure(h: HWND, msg: u32, key: WPARAM, value: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                GetClientRect(h, &mut rect);
                fill(key as _, &rect, BG);
                1
            }
            WM_COMMAND
                if (FIRST..=LAST).contains(&key)
                    && value != 0
                    && GetDlgItem(h, key as i32) == value as HWND =>
            {
                PostMessageW(h, CLICK, key, value);
                0
            }
            WM_DRAWITEM if (FIRST..=LAST).contains(&key) && value != 0 => {
                let item = &*(value as *const DRAWITEMSTRUCT);
                if item.hwndItem != GetDlgItem(h, key as i32) {
                    return 0;
                }
                let mut rect = item.rcItem;
                let mut point = POINT::default();
                GetCursorPos(&mut point);
                let over = WindowFromPoint(point) == item.hwndItem;
                let color = if item.itemState & ODS_SELECTED != 0 {
                    0x00465300
                } else if key == 102 {
                    if over { 0x007d890d } else { PRIMARY }
                } else if over {
                    HOVER
                } else {
                    BG
                };
                let dc = item.hDC;
                fill(dc, &rect, color);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, TEXT);
                let font = SendMessageW(item.hwndItem, WM_GETFONT, 0, 0);
                let old = SelectObject(dc, font as _);
                let label = wide(labels()[key - FIRST]);
                DrawTextW(
                    dc,
                    label.as_ptr(),
                    -1,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(dc, old);
                1
            }
            _ => DefWindowProcW(h, msg, key, value),
        }
    }
}

pub(super) struct Bar {
    pub hwnd: HWND,
    font: HFONT,
    dpi: u32,
    sizes: [i32; LABELS],
    coords: Option<(i32, i32, i32, i32)>,
    over: HWND,
}
impl Bar {
    pub fn create() -> Option<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                style: CS_DROPSHADOW,
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                w!("FileSkiff"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let bar = Self {
                hwnd,
                font: null_mut(),
                dpi: 0,
                sizes: [0; LABELS],
                coords: None,
                over: null_mut(),
            };
            for (i, title) in labels().into_iter().enumerate() {
                let control = CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("BUTTON"),
                    wide(title).as_ptr(),
                    WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    (FIRST + i) as _,
                    instance,
                    null(),
                );
                if control.is_null()
                    || SetWindowSubclass(control, Some(button_proc), FIRST + i, 0) == 0
                {
                    return None;
                }
            }
            Some(bar)
        }
    }
    pub fn pressed(&self, msg: &MSG) -> bool {
        self.coords.is_some()
            && msg.message == CLICK
            && msg.hwnd == self.hwnd
            && (FIRST..=LAST).contains(&msg.wParam)
            && msg.lParam != 0
            && unsafe { GetDlgItem(self.hwnd, msg.wParam as i32) == msg.lParam as HWND }
    }
    pub fn hide(&mut self) {
        if self.coords.take().is_some() {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
    pub fn follow(&mut self, target: Target) {
        unsafe {
            let h = target.window();
            let mut rect = RECT::default();
            let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetWindowRect(h, &mut rect) == 0 || GetMonitorInfoW(mon, &mut info) == 0 {
                self.hide();
                return;
            }
            let dpi = GetDpiForWindow(h).clamp(96, 480);
            let scaled = |n: i32| (n * dpi as i32 + 48) / 96;
            let area = info.rcWork;
            let reset = self.dpi != dpi;
            if reset {
                self.dpi = dpi;
                let font = CreateFontW(
                    -scaled(13),
                    0,
                    0,
                    0,
                    500,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as _,
                    0,
                    0,
                    CLEARTYPE_QUALITY as _,
                    0,
                    w!("Segoe UI"),
                );
                for id in FIRST..=LAST {
                    SendDlgItemMessageW(self.hwnd, id as i32, WM_SETFONT, font as usize, 0);
                }
                if !self.font.is_null() {
                    DeleteObject(self.font);
                }
                self.font = font;
                let dc = GetDC(self.hwnd);
                let old = SelectObject(dc, self.font);
                self.sizes = labels().map(|name| {
                    let text = wide(name);
                    let mut size = SIZE::default();
                    GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
                    size.cx + scaled(22)
                });
                SelectObject(dc, old);
                ReleaseDC(self.hwnd, dc);
            }
            let Some(layout) = Layout::new(rect, area, dpi, &self.sizes) else {
                self.hide();
                return;
            };
            let place = layout.placement;
            if reset || self.coords != Some(place) {
                let (left, top, width, height) = place;
                for (i, box_) in layout.buttons.into_iter().enumerate() {
                    MoveWindow(
                        GetDlgItem(self.hwnd, (FIRST + i) as i32),
                        box_.left,
                        box_.top,
                        box_.right - box_.left,
                        box_.bottom - box_.top,
                        1,
                    );
                }
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    left,
                    top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                self.coords = Some(place);
            }
            let mut mouse = POINT::default();
            GetCursorPos(&mut mouse);
            let hovered = WindowFromPoint(mouse);
            let hovered = if IsChild(self.hwnd, hovered) != 0 {
                hovered
            } else {
                null_mut()
            };
            if hovered != self.over {
                for item in [hovered, self.over] {
                    if !item.is_null() {
                        InvalidateRect(item, null(), 0);
                    }
                }
                self.over = hovered;
            }
        }
    }
}
impl Drop for Bar {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

struct Layout {
    placement: (i32, i32, i32, i32),
    buttons: [RECT; LABELS],
}
impl Layout {
    fn new(owner: RECT, work: RECT, dpi: u32, sizes: &[i32; LABELS]) -> Option<Self> {
        let scale = |v: i32| (v * dpi as i32 + 48) / 96;
        let gap = scale(4);
        let row = scale(28);
        let room = work.right - work.left;
        let limit = room.min((owner.right - owner.left).max(scale(470)));
        if limit < scale(260) {
            return None;
        }
        // Let the strip be a little wider than a very narrow host before
        // falling back to balanced rows. Never shrink translated labels.
        let total = sizes.iter().sum::<i32>() + 2 * gap;
        let available = if total <= limit + scale(144) {
            total.min(room)
        } else {
            limit
        };
        let mut buttons = [RECT::default(); LABELS];
        let mut start = 0;
        let mut y = gap;
        let mut width = 0;
        while start < LABELS {
            let mut x = gap;
            let mut end = start;
            while end < LABELS && x + sizes[end] + gap <= available {
                buttons[end] = RECT {
                    left: x,
                    right: x + sizes[end],
                    top: y,
                    bottom: y + row,
                };
                x += sizes[end];
                end += 1;
            }
            if start == end {
                return None;
            }
            width = width.max(x + gap);
            y += row;
            start = end;
        }
        let height = y + gap;
        if height > work.bottom - work.top {
            return None;
        }
        let center = (owner.left + (owner.right - owner.left - width) / 2)
            .clamp(work.left, work.right - width);
        let below = owner.bottom + scale(1);
        let above = owner.top - height - scale(2);
        let (left, top) = if below + height <= work.bottom && below >= work.top {
            (center, below)
        } else if above >= work.top && above + height <= work.bottom {
            (center, above)
        } else if owner.right + width + gap <= work.right && owner.right >= work.left {
            (
                owner.right + gap,
                owner.top.clamp(work.top, work.bottom - height),
            )
        } else if owner.left - width - gap >= work.left && owner.left <= work.right {
            (
                owner.left - width - gap,
                owner.top.clamp(work.top, work.bottom - height),
            )
        } else {
            // Maximized dialogs have no exterior space. Prefer their title
            // area, keeping the filename and confirm/cancel row unobstructed.
            (center, work.top)
        };
        Some(Self {
            placement: (left, top, width, height),
            buttons,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strip_respects_negative_coordinates_dpi_and_full_length_labels() {
        let widths = [160, 195, 112, 92, 105, 156, 140, 132];
        let owner = RECT {
            left: -1120,
            top: 460,
            right: -390,
            bottom: 962,
        };
        let monitor = RECT {
            left: -1350,
            top: 0,
            right: 0,
            bottom: 980,
        };
        let bar = Layout::new(owner, monitor, 144, &widths).unwrap();
        let (left, top, width, height) = bar.placement;
        assert!(left >= monitor.left && left + width <= monitor.right);
        assert!(top >= monitor.top && top + height <= owner.top);
        for (b, size) in bar.buttons.iter().zip(widths) {
            assert_eq!(b.right - b.left, size);
            assert!(b.left >= 0 && b.right <= width && b.top >= 0 && b.bottom <= height);
        }
        let full = Layout::new(monitor, monitor, 144, &widths).unwrap();
        assert_eq!(full.placement.1, monitor.top);
    }
}
