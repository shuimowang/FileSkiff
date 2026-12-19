use super::*;
use windows::Win32::{
    Foundation::HGLOBAL,
    Graphics::Gdi::ClientToScreen,
    System::{
        Com::{STGMEDIUM, STGMEDIUM_0},
        Ole::DROPEFFECT_MOVE,
    },
    UI::Shell::SHCreateDataObject,
};
use windows_sys::{
    Win32::{
        System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow},
    },
    core::w,
};

#[test]
fn only_filesystem_paths_are_accepted() {
    for valid in [
        r"C:\My Folder\资料 (2).txt",
        r"\\server\share\dir",
        r"\\?\C:\a.txt",
    ] {
        assert!(file_path(valid), "{valid}");
    }
    for invalid in [
        "",
        r"\no-drive",
        r"C:\",
        r"C:\a\..\b",
        r"C:file",
        r"\\.\COM1",
        "shell:RecycleBinFolder",
        "https://example.org",
    ] {
        assert!(!file_path(invalid), "{invalid}");
    }
}

// An in-memory CF_HDROP on a hidden, thread-owned HWND tests the real
// COM vtable and client-space conversion. Neither input nor disk is touched.
fn data(paths: &[&str]) -> IDataObject {
    let mut bytes = vec![0u8; 20];
    bytes[0] = 20;
    bytes[16] = 1;
    for path in paths {
        bytes.extend(path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    bytes.extend_from_slice(&[0, 0]);
    unsafe {
        let obj: IDataObject = SHCreateDataObject(None, None, None::<&IDataObject>).unwrap();
        let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        assert!(!block.is_null());
        let target = GlobalLock(block);
        assert!(!target.is_null());
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast(), bytes.len());
        GlobalUnlock(block);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 {
                hGlobal: HGLOBAL(block),
            },
            ..Default::default()
        };
        obj.SetData(&format(), &medium, true).unwrap();
        obj
    }
}

#[test]
fn ole_hover_cancel_and_shift_drop_never_request_source_deletion() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    unsafe {
        let h = CreateWindowExW(
            0,
            w!("STATIC"),
            w!(""),
            0,
            30,
            40,
            250,
            250,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        assert!(!h.is_null());
        attach(h, move |value| log.borrow_mut().push(value));
        assert_eq!(REGISTERED.get(), h);
        {
            let target: IDropTarget = Target::new(HWND(h)).into();
            let mut xy = POINT { x: 18, y: 23 };
            assert!(ClientToScreen(HWND(h), &mut xy).as_bool());
            let p = POINTL { x: xy.x, y: xy.y };
            let src = [r"C:\文档\测试 1.txt", r"D:\A\图标🖼.png"];
            let obj = data(&src);
            let mut effect = DROPEFFECT_MOVE;
            target.DragEnter(&obj, MK_SHIFT, p, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(events.borrow().is_empty());

            effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            target.DragEnter(&obj, MK_CONTROL, p, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            target.DragOver(MK_CONTROL, p, &mut effect).unwrap();
            target.DragLeave().unwrap();
            target.Drop(&obj, MK_SHIFT, p, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            {
                let log = events.borrow();
                assert_eq!(log.len(), 2);
                assert_eq!(log[0]["phase"], "over");
                assert_eq!(log[0]["x"], 18);
                assert_eq!(log[0]["y"], 23);
                assert_eq!(log[0]["ctrlKey"], true);
                assert_eq!(log[1]["phase"], "leave");
            }
            effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            target.DragEnter(&obj, MK_CONTROL, p, &mut effect).unwrap();
            target.DragOver(MK_SHIFT, p, &mut effect).unwrap();
            target.Drop(&obj, MK_SHIFT, p, &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            let log = events.borrow();
            assert_eq!(log.len(), 5);
            assert_eq!(log[3]["shiftKey"], true);
            assert_eq!(log[4]["phase"], "drop");
            assert_eq!(log[4]["shiftKey"], true);
            assert_eq!(log[4]["ctrlKey"], false);
            assert_eq!(log[4]["items"], json!([{"path":src[0]},{"path":src[1]}]));
            assert!(take_files(&data(&[src[0], "relative"])).is_none());
            assert!(take_files(&data(&[src[0]; 501])).is_none());
        }
        detach(h);
        assert!(REGISTERED.get().is_null());
        DestroyWindow(h);
    }
}
