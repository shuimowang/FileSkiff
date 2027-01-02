//! The wallpaper belongs to Windows or a live wallpaper provider. The host
//! window stays clipped. Its transparent sibling composites desktop icons,
//! mapped windows and selection on one reusable top-down DIB.
mod drop_target;
pub(crate) mod native;
mod pixels;
mod popup;
pub(crate) mod wallpaper;
use crate::i18n::t;
use pixels::{Box2, Frame};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};
pub const BLANK: u32 = WM_APP + 357;
// Read-only diagnostics. Zero until the first accepted frame, then one
// plus its visible icon count. No content, paths or pointers are exposed.
const FRAME_STATUS: u32 = WM_APP + 277;
const RESOLVED_ICONS: u32 = WM_APP + 278;
const GLASS_PARTS: u32 = WM_APP + 279;
const GLASS_ICONS: u32 = WM_APP + 280;
const ICON_COUNT: i32 = size_of::<isize>() as i32;
fn unavailable() -> String {
    t(
        "无法连接 Windows 桌面，请稍后重试。",
        "Cannot attach to the Windows desktop. Try again later.",
    )
    .into()
}
// The low word holds the Win32 message. The high word carries explicit
// modifiers so the consumer need not sample them after a queued event.
const CTRL: usize = 1;
const SHIFT: usize = 2;
const ALT: usize = 4;
const LEFT: usize = 8;
const REPEAT: usize = 16;
pub(crate) const FROM_BLANK: usize = 32;
thread_local! {
    static HELD:Cell<HWND>=const{ Cell::new(null_mut()) };
    static TRACKING:Cell<HWND>=const{ Cell::new(null_mut()) };
}
fn is_popup(h: HWND) -> bool {
    unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) == h as isize }
}
fn forward(h: HWND, msg: u32, payload: LPARAM, flags: usize) {
    unsafe {
        let target = GetWindowLongPtrW(h, GWLP_USERDATA) as HWND;
        if !target.is_null() && GetParent(h) == GetParent(target) {
            PostMessageW(target, BLANK, (msg as usize) | (flags << 16), payload);
        }
    }
}
fn desktop_key(key: usize, flags: usize) -> bool {
    matches!(
        key as u16,
        VK_TAB
            | VK_ESCAPE
            | VK_SPACE
            | VK_RETURN
            | VK_PRIOR
            | VK_NEXT
            | VK_HOME
            | VK_END
            | VK_LEFT
            | VK_UP
            | VK_RIGHT
            | VK_DOWN
            | VK_APPS
            | VK_BACK
            | VK_F5
            | VK_F2
            | VK_DELETE
    ) || (flags & CTRL != 0
        && matches!(
            key as u16,
            VK_A | VK_C | VK_X | VK_V | VK_N | VK_F | VK_1..=VK_9
        ))
}
fn modifiers() -> usize {
    unsafe {
        (usize::from(GetKeyState(VK_CONTROL as i32) < 0) * CTRL)
            | (usize::from(GetKeyState(VK_SHIFT as i32) < 0) * SHIFT)
            | (usize::from(GetKeyState(VK_MENU as i32) < 0) * ALT)
    }
}
unsafe extern "system" fn receive(h: HWND, msg: u32, key: WPARAM, point: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            wallpaper::GESTURE => {
                wallpaper::handle(h, key, point);
                0
            }
            FRAME_STATUS => GetWindowLongPtrW(h, 0),
            RESOLVED_ICONS => GetWindowLongPtrW(h, ICON_COUNT),
            GLASS_PARTS => GetWindowLongPtrW(h, 2 * ICON_COUNT),
            GLASS_ICONS => GetWindowLongPtrW(h, 3 * ICON_COUNT),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let mut pos = POINT {
                    x: point as i16 as i32,
                    y: (point >> 16) as i16 as i32,
                };
                if ScreenToClient(h, &mut pos) != 0 {
                    let payload = (pos.x as u16 as isize) | ((pos.y as u16 as isize) << 16);
                    forward(h, msg, payload, modifiers() | (key & 0xffff0000));
                }
                0
            }
            m if m == WM_APP + 291 => {
                // The receiver honours this read-only probe only in its
                // detached test host. No file path is accepted over messages.
                forward(h, m, point, 0);
                0
            }
            WM_CHAR => {
                forward(h, msg, key as isize, modifiers());
                0
            }
            WM_DROPFILES => {
                drop_target::legacy(key, modifiers());
                0
            }
            WM_DESTROY => {
                if !is_popup(h) {
                    drop_target::detach(h);
                }
                if TRACKING.get() == h {
                    TRACKING.set(null_mut())
                }
                if HELD.get() == h {
                    HELD.set(null_mut())
                }
                DefWindowProcW(h, msg, key, point)
            }
            WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED if is_popup(h) => {
                forward(h, WM_CLOSE, 0, 0);
                0
            }
            WM_ACTIVATE if is_popup(h) && key & 65535 == WA_INACTIVE as usize => {
                forward(h, WM_ACTIVATE, point, 0);
                DefWindowProcW(h, msg, key, point)
            }
            WM_MBUTTONUP => {
                forward(h, msg, point, modifiers());
                0
            }
            WM_RBUTTONDOWN => {
                SetFocus(h);
                0
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_MOUSEMOVE | WM_RBUTTONUP => {
                if msg == WM_MOUSEMOVE && TRACKING.get() != h {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut track) != 0 {
                        TRACKING.set(h);
                    }
                }
                if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONDBLCLK {
                    SetFocus(h);
                    SetCapture(h);
                    HELD.set(h);
                }
                let mut flags = modifiers() & ALT;
                if key & 8 != 0 {
                    flags |= CTRL
                }
                if key & 4 != 0 {
                    flags |= SHIFT
                }
                if key & 1 != 0 {
                    flags |= LEFT
                }
                forward(h, msg, point, flags);
                if msg == WM_LBUTTONUP {
                    if HELD.get() == h {
                        HELD.set(null_mut());
                    }
                    if GetCapture() == h {
                        ReleaseCapture();
                    }
                }
                0
            }
            WM_MOUSELEAVE => {
                if TRACKING.get() == h {
                    TRACKING.set(null_mut());
                }
                forward(h, msg, 0, 0);
                0
            }
            WM_CAPTURECHANGED => {
                if HELD.get() == h {
                    HELD.set(null_mut());
                    forward(h, WM_CANCELMODE, 0, 0);
                }
                0
            }
            WM_KILLFOCUS | WM_CANCELMODE => {
                if HELD.get() == h {
                    HELD.set(null_mut());
                }
                if GetCapture() == h {
                    ReleaseCapture();
                }
                forward(h, WM_CANCELMODE, 0, 0);
                DefWindowProcW(h, msg, key, point)
            }
            WM_GETDLGCODE => DLGC_WANTALLKEYS as isize,
            // Update the badge even when Ctrl changes with the pointer still.
            // The release message remains authoritative for the operation.
            WM_KEYDOWN | WM_KEYUP if key as u16 == VK_CONTROL && HELD.get() == h => {
                forward(h, msg, key as isize, modifiers());
                DefWindowProcW(h, msg, key, point)
            }
            WM_KEYDOWN => {
                let mut flags = modifiers();
                if point & (1 << 30) != 0 {
                    flags |= REPEAT
                }
                if desktop_key(key, flags) {
                    forward(h, msg, key as isize, flags);
                    return 0;
                }
                DefWindowProcW(h, msg, key, point)
            }
            WM_NCHITTEST => HTCLIENT as isize,
            WM_ERASEBKGND => 1,
            _ => DefWindowProcW(h, msg, key, point),
        }
    }
}

// Keep one DIB selected in a private DC on the window thread. A mouse hover
// replaces only the pixels under its old and new tiles.
struct Buffer {
    dc: HDC,
    image: HBITMAP,
    previous: HGDIOBJ,
    ptr: *mut u32,
    size: SIZE,
}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.image);
            DeleteDC(self.dc);
        }
    }
}
impl Buffer {
    fn allocate(size: SIZE) -> Result<Self, String> {
        if size.cx < 1 || size.cy < 1 || i64::from(size.cx) * i64::from(size.cy) > 80_000_000 {
            return Err(unavailable());
        }
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(unavailable());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let image = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let previous = if image.is_null() || bits.is_null() {
                null_mut()
            } else {
                SelectObject(dc, image)
            };
            if previous.is_null() || previous as isize == -1 {
                if !image.is_null() {
                    DeleteObject(image);
                }
                DeleteDC(dc);
                return Err(unavailable());
            }
            Ok(Self {
                dc,
                image,
                previous,
                ptr: bits.cast(),
                size,
            })
        }
    }
    fn screen(&self) -> Box2 {
        Box2::screen(self.size.cx, self.size.cy)
    }
    fn present(&mut self, h: HWND, frame: &Frame, damage: Option<Box2>) -> Result<(), String> {
        let clip = damage.unwrap_or_else(|| self.screen());
        let dirty = clip.rect();
        let origin = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &self.size,
            hdcSrc: self.dc,
            pptSrc: &origin,
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: if damage.is_some() { &dirty } else { null() },
            ..Default::default()
        };
        unsafe {
            // The DIB is 32-bit, top-down, tightly packed. The screen size
            // was bounded at creation and all dirty rectangles are clipped.
            let pixels = std::slice::from_raw_parts_mut(
                self.ptr,
                self.size.cx as usize * self.size.cy as usize,
            );
            if is_popup(h) {
                frame.render_on(pixels, self.size.cx, clip, 0);
            } else if wallpaper::active(h) {
                frame.render_wallpaper(pixels, self.size.cx, clip);
            } else {
                frame.render(pixels, self.size.cx, clip);
            }
            if UpdateLayeredWindowIndirect(h, &info) == 0
                && UpdateLayeredWindow(
                    h,
                    null_mut(),
                    null(),
                    &self.size,
                    self.dc,
                    &origin,
                    0,
                    &blend,
                    ULW_ALPHA,
                ) == 0
            {
                return Err(unavailable());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Drawing {
    buffer: Option<Buffer>,
    frame: Frame,
}
pub struct Canvas {
    input: HWND,
    content: HWND,
    drawing: RefCell<Drawing>,
}
impl Canvas {
    pub fn attach(content: isize, on_files: impl Fn(Value) + 'static) -> Result<Self, String> {
        let content = content as HWND;
        unsafe {
            let parent = GetParent(content);
            if parent.is_null() {
                return Err(unavailable());
            }
            let name = w!("FileSkiff.Canvas.1");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(receive),
                style: CS_DBLCLKS,
                cbWndExtra: 4 * ICON_COUNT,
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(unavailable());
            }
            let h = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                name,
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                parent,
                null_mut(),
                instance,
                null(),
            );
            if h.is_null() {
                return Err(unavailable());
            }
            SetWindowLongPtrW(h, GWLP_USERDATA, content as isize);
            drop_target::attach(h, on_files);
            let layer = Self {
                input: h,
                content,
                drawing: Default::default(),
            };
            layer.region(&Value::Null)?;
            layer.fit(false)?;
            Ok(layer)
        }
    }
    pub fn fit(&self, show: bool) -> Result<(), String> {
        unsafe {
            let mut r = RECT::default();
            let parent = GetParent(self.content);
            if parent.is_null()
                || GetParent(self.input) != parent
                || GetClientRect(parent, &mut r) == 0
            {
                return Err(unavailable());
            }
            let size = SIZE {
                cx: r.right,
                cy: r.bottom,
            };
            let mut state = self.drawing.try_borrow_mut().map_err(|_| unavailable())?;
            if state
                .buffer
                .as_ref()
                .is_none_or(|buf| buf.size.cx != size.cx || buf.size.cy != size.cy)
            {
                let mut buffer = Buffer::allocate(size)?;
                buffer.present(self.input, &state.frame, None)?;
                if state.buffer.is_some() && GetWindowLongPtrW(self.input, 0) != 0 {
                    SetWindowLongPtrW(self.input, 0, 1 + state.frame.count(buffer.screen()));
                }
                state.buffer = Some(buffer);
            }
            drop(state);
            if show
                && (IsWindowVisible(self.input) == 0
                    || GetWindow(self.content, GW_HWNDNEXT) != self.input)
                && SetWindowPos(
                    self.input,
                    self.content,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
                ) == 0
            {
                return Err(unavailable());
            }
            Ok(())
        }
    }
    fn present_frame(
        &self,
        drawing: &mut Drawing,
        next: Frame,
        board_items: usize,
        board_resolved: usize,
        desktop_resolved: usize,
    ) -> Result<(), String> {
        let Drawing { buffer, frame } = drawing;
        let buffer = buffer.as_mut().ok_or_else(unavailable)?;
        if let Some(changed) = frame.damage(&next, buffer.screen()) {
            buffer.present(self.input, &next, Some(changed))?;
        }
        unsafe {
            SetWindowLongPtrW(self.input, 0, 1 + next.count(buffer.screen()));
            SetWindowLongPtrW(self.input, ICON_COUNT, desktop_resolved.min(65535) as isize);
            SetWindowLongPtrW(self.input, 2 * ICON_COUNT, next.glass_count());
            SetWindowLongPtrW(
                self.input,
                3 * ICON_COUNT,
                ((board_items.min(65535) << 16) | board_resolved.min(65535)) as isize,
            );
        }
        *frame = next;
        Ok(())
    }
    pub fn region(&self, rectangles: &Value) -> Result<(), String> {
        unsafe {
            let area = CreateRectRgn(0, 0, 0, 0);
            if area.is_null() {
                return Err(unavailable());
            }
            if let Some(parts) = rectangles.as_array() {
                for rect in parts.iter().take(256) {
                    let num =
                        |n: usize| rect[n].as_i64().unwrap_or_default().clamp(-32000, 64000) as i32;
                    let (l, y, r, b, round) = (num(0), num(1), num(2), num(3), num(4));
                    if r <= l || b <= y {
                        continue;
                    }
                    let part = CreateRoundRectRgn(l, y, r + 1, b + 1, round, round);
                    if part.is_null() {
                        DeleteObject(area);
                        return Err(unavailable());
                    }
                    let merged = CombineRgn(area, area, part, RGN_OR);
                    DeleteObject(part);
                    if merged == 0 {
                        DeleteObject(area);
                        return Err(unavailable());
                    }
                }
            }
            // A successful call transfers ownership, including the empty HRGN.
            if SetWindowRgn(self.content, area, 1) == 0 {
                DeleteObject(area);
                return Err(unavailable());
            }
            Ok(())
        }
    }
    pub fn hide(&self) {
        unsafe {
            if IsWindow(self.input) != 0 {
                ShowWindow(self.input, SW_HIDE);
            }
            if IsWindow(self.content) != 0 {
                ShowWindow(self.content, SW_HIDE);
            }
        }
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.input) != 0 {
                if self.content != self.input {
                    drop_target::detach(self.input);
                }
                DestroyWindow(self.input);
            }
        }
    }
}
