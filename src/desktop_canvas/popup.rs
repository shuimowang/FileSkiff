//! A temporary native tool window. Never reparent the Explorer canvas or
//! detach its drop target. The backing bitmap lives only for this visit.
use super::*;

impl Canvas {
    pub(crate) fn popup(x: i32, y: i32, w: i32, h: i32) -> Result<Self, String> {
        let buffer = Buffer::allocate(SIZE { cx: w, cy: h })?;
        unsafe {
            let name = w!("FileSkiff.WidgetPopup.1");
            let instance = GetModuleHandleW(null());
            let mut prior = WNDCLASSW::default();
            if GetClassInfoW(instance, name, &mut prior) == 0 {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(receive),
                    style: CS_DBLCLKS,
                    cbWndExtra: 4 * ICON_COUNT,
                    hInstance: instance,
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    lpszClassName: name,
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 {
                    return Err(unavailable());
                }
            }
            let title: Vec<u16> = t("青屿桌面组件", "FileSkiff widgets")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let handle = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                name,
                title.as_ptr(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if handle.is_null() {
                return Err(unavailable());
            }
            SetWindowLongPtrW(handle, GWLP_USERDATA, handle as isize);
            let panel = Canvas {
                input: handle,
                content: handle,
                drawing: RefCell::new(Drawing {
                    buffer: Some(buffer),
                    frame: Frame::default(),
                }),
            };
            if !is_popup(handle) {
                return Err(unavailable());
            }
            Ok(panel)
        }
    }

    // Called only after the first complete frame. There is no blank Win32
    // window or taskbar button between pressing the shortcut and seeing files.
    pub(crate) fn show_popup(&self) -> bool {
        debug_assert_eq!(self.input, self.content);
        unsafe {
            if SetWindowPos(
                self.input,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            ) == 0
            {
                return false;
            }
            SetForegroundWindow(self.input);
            if GetForegroundWindow() == self.input {
                SetFocus(self.input);
            }
            IsWindowVisible(self.input) != 0
        }
    }
    pub(crate) fn hide_popup(&self) {
        debug_assert_eq!(self.input, self.content);
        unsafe {
            ShowWindow(self.input, SW_HIDE);
        }
    }
}
