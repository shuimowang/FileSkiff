use crate::i18n::t;
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Media::Multimedia::{
        MCI_PLAY, MCIWNDF_NOERRORDLG, MCIWNDF_NOMENU, MCIWNDF_NOOPEN, MCIWNDM_GET_SOURCE,
        MCIWNDM_GETDEVICEID, MCIWNDM_OPENW, MCIWndCreateW,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        DestroyWindow, GetPropW, GetWindowRect, RemovePropW, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER,
        SendMessageW, SetForegroundWindow, SetPropW, SetWindowPos, SetWindowTextW, ShowWindow,
        WS_CAPTION, WS_CLIPCHILDREN, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    },
};

const OWNED: *mut std::ffi::c_void = 1_usize as _;

pub fn supports(extension: &str) -> bool {
    matches!(extension, "mpg" | "mpeg" | "mpe")
}

pub struct CompatPlayer(HWND);

impl CompatPlayer {
    pub fn run(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, IsWindow, MSG, TranslateMessage,
        };
        let mut msg = MSG::default();
        unsafe {
            while IsWindow(self.0) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn open(owner: isize, name: &str) -> Result<Self, String> {
        let path = Path::new(name);
        if !path.is_absolute() || !path.is_file() || !supports(&super::extension(path)) {
            return Err(t(
                "请选择可用 Windows 兼容播放的 MPEG 文件。",
                "Choose an MPEG file supported by the Windows compatibility player.",
            )
            .into());
        }
        let path_wide = wide(path.as_os_str());
        let title = format!(
            "{} · {}",
            t("兼容预览", "Compatibility player"),
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        );
        let owner = owner as HWND;
        let property = wide(OsStr::new("Qingyu.CompatPlayer"));
        unsafe {
            // Keep MCI on its own process and message loop. The parent
            // HWND is only used to read coordinates, never as a window owner.
            let player = MCIWndCreateW(
                null_mut(),
                GetModuleHandleW(std::ptr::null()),
                WS_POPUP
                    | WS_CAPTION
                    | WS_SYSMENU
                    | WS_THICKFRAME
                    | WS_CLIPCHILDREN
                    | MCIWNDF_NOERRORDLG
                    | MCIWNDF_NOMENU
                    | MCIWNDF_NOOPEN,
                std::ptr::null(),
            );
            if player.is_null() {
                return Err(t(
                    "Windows 未能创建兼容预览窗口。",
                    "Windows could not open the compatibility player window.",
                )
                .into());
            }
            if SetPropW(player, property.as_ptr(), OWNED) == 0 {
                DestroyWindow(player);
                return Err(t(
                    "Windows 未能创建兼容预览会话。",
                    "Windows could not start the compatibility player.",
                )
                .into());
            }
            let window = Self(player);
            let opened = SendMessageW(player, MCIWNDM_OPENW, 0, path_wide.as_ptr() as isize);
            if opened != 0 || SendMessageW(player, MCIWNDM_GETDEVICEID, 0, 0) == 0 {
                return Err(t(
                    "Windows 兼容播放器无法解码此文件，请用默认程序打开。",
                    "The compatibility player cannot decode this file. Open it in its default app.",
                )
                .into());
            }
            let mut source = RECT::default();
            SendMessageW(
                player,
                MCIWNDM_GET_SOURCE,
                0,
                &mut source as *mut RECT as isize,
            );
            let natural_width = (source.right - source.left).max(1);
            let natural_height = (source.bottom - source.top).max(1);
            let scale = (540.0 / f64::from(natural_width)).min(360.0 / f64::from(natural_height));
            let width = (f64::from(natural_width) * scale).round().max(270.0) as i32 + 16;
            let height = (f64::from(natural_height) * scale).round().max(145.0) as i32 + 70;
            let mut owner_rect = RECT::default();
            if GetWindowRect(owner, &mut owner_rect) != 0 {
                let x = owner_rect.left + (owner_rect.right - owner_rect.left - width) / 2;
                let y = owner_rect.top + (owner_rect.bottom - owner_rect.top - height) / 2;
                SetWindowPos(
                    player,
                    null_mut(),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            SetWindowTextW(player, wide(OsStr::new(&title)).as_ptr());
            ShowWindow(player, SW_SHOW);
            SetForegroundWindow(player);
            if SendMessageW(player, MCI_PLAY, 0, 0) != 0 {
                return Err(t(
                    "Windows 打开了此视频，但无法开始播放。",
                    "Windows opened the video but could not start playback.",
                )
                .into());
            }
            Ok(window)
        }
    }
}

impl Drop for CompatPlayer {
    fn drop(&mut self) {
        let property = wide(OsStr::new("Qingyu.CompatPlayer"));
        unsafe {
            if GetPropW(self.0, property.as_ptr()) == OWNED {
                RemovePropW(self.0, property.as_ptr());
                DestroyWindow(self.0);
            }
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}
