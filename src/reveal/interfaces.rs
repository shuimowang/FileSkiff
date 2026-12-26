//! The per-request STA publishes one COM identity for a FileSkiff directory.
//! Shell clients reach this view via Document and IServiceProvider. Only
//! PIDL-based selection requests can contribute to the current batch.
#![allow(non_snake_case)]

use std::{ffi::c_void, ptr::null_mut, rc::Rc};
use windows::{
    Win32::{
        Foundation::{
            E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, LPARAM, POINT, RECT, S_FALSE, SHANDLE_PTR,
            VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE,
        },
        System::{
            Com::{
                DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch, IDispatch_Impl, IServiceProvider,
                IServiceProvider_Impl, ITypeInfo,
            },
            Ole::{IOleWindow, IOleWindow_Impl},
            Variant::VARIANT,
        },
        UI::{
            Controls::LPFNSVADDPROPSHEETPAGE,
            Shell::{
                _SVGIO, Common::ITEMIDLIST, FOLDERSETTINGS, IFolderView, IFolderView_Impl,
                IShellBrowser, IShellView, IShellView_Impl, IWebBrowser, IWebBrowser_Impl,
                IWebBrowserApp, IWebBrowserApp_Impl,
            },
            WindowsAndMessaging::MSG,
        },
    },
    core::{
        BOOL, BSTR, GUID, HRESULT, IUnknown, IUnknownImpl, Interface, PCWSTR, Ref, Result,
        implement,
    },
};

use super::Selection;

pub(super) fn create(hwnd: HWND, state: Rc<Selection>) -> IDispatch {
    let app: IWebBrowserApp = DirectoryView { hwnd, state }.into();
    app.into()
}

#[implement(
    IWebBrowserApp,
    IServiceProvider,
    IShellView,
    IFolderView,
    Agile = false
)]
struct DirectoryView {
    hwnd: HWND,
    state: Rc<Selection>,
}

impl IServiceProvider_Impl for DirectoryView_Impl {
    fn QueryService(
        &self,
        service: *const GUID,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        // COM supplies storage for exactly one interface pointer. Keep it null on failure.
        unsafe { out.write(null_mut()) };
        if service.is_null() || riid.is_null() {
            return Err(E_POINTER.into());
        }
        // Service IDs vary by caller. Only expose the public Shell interfaces of
        // this object, never any implementation-specific QueryInterface IDs.
        const INTERFACES: &[GUID] = &[
            IUnknown::IID,
            IServiceProvider::IID,
            IDispatch::IID,
            IWebBrowser::IID,
            IWebBrowserApp::IID,
            IOleWindow::IID,
            IShellView::IID,
            IFolderView::IID,
        ];
        if !INTERFACES.contains(unsafe { &*riid }) {
            return Err(E_NOINTERFACE.into());
        }
        // The controlling unknown returns an owned reference on success.
        unsafe { self.QueryInterface(riid, out).ok() }
    }
}

// Keep the unused automation, chrome and navigation methods explicit. A client
// must never infer a successful file operation from one of these methods.
macro_rules! unsupported {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        $(fn $name(&self, $(_: $arg),*) -> Result<$ret> { Err(E_NOTIMPL.into()) })*
    };
}

unsafe fn unavailable(out: *mut *mut c_void) -> Result<()> {
    if out.is_null() {
        return Err(E_POINTER.into());
    }
    // Called only with the interface out-parameters supplied by COM.
    unsafe { out.write(null_mut()) };
    Err(E_NOTIMPL.into())
}

impl IShellView_Impl for DirectoryView_Impl {
    fn SelectItem(&self, item: *const ITEMIDLIST, flags: u32) -> Result<()> {
        // The caller owns this relative PIDL for the duration of the call.
        unsafe { self.state.select(item, flags) }
    }

    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        S_FALSE
    }

    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, out: *mut *mut c_void) -> Result<()> {
        unsafe { unavailable(out) }
    }

    unsupported! {
        EnableModeless(BOOL) -> ();
        UIActivate(u32) -> ();
        Refresh() -> ();
        CreateViewWindow(Ref<'_, IShellView>, *const FOLDERSETTINGS, Ref<'_, IShellBrowser>, *const RECT) -> HWND;
        DestroyViewWindow() -> ();
        GetCurrentInfo() -> FOLDERSETTINGS;
        AddPropertySheetPages(u32, LPFNSVADDPROPSHEETPAGE, LPARAM) -> ();
        SaveViewState() -> ();
    }
}

impl IFolderView_Impl for DirectoryView_Impl {
    fn SelectAndPositionItems(
        &self,
        count: u32,
        items: *const *const ITEMIDLIST,
        _: *const POINT,
        flags: u32,
    ) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        if items.is_null() || count > 20_000 {
            return Err(E_POINTER.into());
        }
        // The caller owns the array and child IDs for this COM invocation.
        for i in 0..count {
            unsafe {
                self.state.select(*items.add(i as usize), flags)?;
            }
        }
        Ok(())
    }
    fn GetFolder(&self, _: *const GUID, out: *mut *mut c_void) -> Result<()> {
        unsafe { unavailable(out) }
    }

    fn Items(&self, _: &_SVGIO, _: *const GUID, out: *mut *mut c_void) -> Result<()> {
        unsafe { unavailable(out) }
    }

    unsupported! {
        GetCurrentViewMode() -> u32;
        SetCurrentViewMode(u32) -> ();
        Item(i32) -> *mut ITEMIDLIST;
        ItemCount(&_SVGIO) -> i32;
        GetSelectionMarkedItem() -> i32;
        GetFocusedItem() -> i32;
        GetItemPosition(*const ITEMIDLIST) -> POINT;
        GetSpacing(*mut POINT) -> ();
        GetDefaultSpacing() -> POINT;
        GetAutoArrange() -> ();
        SelectItem(i32, u32) -> ();
    }
}

impl IOleWindow_Impl for DirectoryView_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.hwnd)
    }

    unsupported! {
        ContextSensitiveHelp(BOOL) -> ();
    }
}

impl IDispatch_Impl for DirectoryView_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }

    unsupported! {
        GetTypeInfo(u32, u32) -> ITypeInfo;
        GetIDsOfNames(*const GUID, *const PCWSTR, u32, u32, *mut i32) -> ();
        Invoke(i32, *const GUID, u32, DISPATCH_FLAGS, *const DISPPARAMS, *mut VARIANT, *mut EXCEPINFO, *mut u32) -> ();
    }
}

impl IWebBrowser_Impl for DirectoryView_Impl {
    // SHOpenFolderAndSelectItems requests the service from the document.
    // Returning E_NOTIMPL here loses the child list even for a registered HWND.
    fn Document(&self) -> Result<IDispatch> {
        self.Application()
    }
    fn Parent(&self) -> Result<IDispatch> {
        self.Application()
    }
    fn Container(&self) -> Result<IDispatch> {
        self.Application()
    }
    fn Application(&self) -> Result<IDispatch> {
        Ok(self.to_interface::<IWebBrowserApp>().into())
    }

    fn TopLevelContainer(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }

    fn Busy(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }

    unsupported! {
        GoBack() -> ();
        GoForward() -> ();
        GoHome() -> ();
        GoSearch() -> ();
        Navigate(&BSTR, *const VARIANT, *const VARIANT, *const VARIANT, *const VARIANT) -> ();
        Refresh() -> ();
        Refresh2(*const VARIANT) -> ();
        Stop() -> ();
        Type() -> BSTR;
        Left() -> i32;
        SetLeft(i32) -> ();
        Top() -> i32;
        SetTop(i32) -> ();
        Width() -> i32;
        SetWidth(i32) -> ();
        Height() -> i32;
        SetHeight(i32) -> ();
        LocationName() -> BSTR;
        LocationURL() -> BSTR;
    }
}

impl IWebBrowserApp_Impl for DirectoryView_Impl {
    fn HWND(&self) -> Result<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.hwnd.0 as isize))
    }

    fn Name(&self) -> Result<BSTR> {
        Ok("FileSkiff".into())
    }

    fn Visible(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }

    unsupported! {
        Quit() -> ();
        ClientToWindow(*mut i32, *mut i32) -> ();
        PutProperty(&BSTR, &VARIANT) -> ();
        GetProperty(&BSTR) -> VARIANT;
        FullName() -> BSTR;
        Path() -> BSTR;
        SetVisible(VARIANT_BOOL) -> ();
        StatusBar() -> VARIANT_BOOL;
        SetStatusBar(VARIANT_BOOL) -> ();
        StatusText() -> BSTR;
        SetStatusText(&BSTR) -> ();
        ToolBar() -> i32;
        SetToolBar(i32) -> ();
        MenuBar() -> VARIANT_BOOL;
        SetMenuBar(VARIANT_BOOL) -> ();
        FullScreen() -> VARIANT_BOOL;
        SetFullScreen(VARIANT_BOOL) -> ();
    }
}
