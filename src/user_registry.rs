//! Minimal current-user registry access shared by the opt-in integrations.
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CommitTransaction, CreateTransaction, RollbackTransaction},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_OPEN_LINK, RegCloseKey,
        RegOpenKeyExW, RegOpenKeyTransactedW,
    },
};
type Result<T> = std::result::Result<T, String>;

pub(crate) fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

pub(crate) fn failure(error: io::Error) -> String {
    crate::i18n::fmt!(
        "无法访问用户注册表：{error}",
        "Unable to access the user registry: {error}"; error
    )
}

pub(crate) fn check(code: u32) -> Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(failure(io::Error::from_raw_os_error(code as i32)))
    }
}

pub(crate) struct Transaction(pub(crate) HANDLE);
impl Transaction {
    pub(crate) fn begin() -> Result<Self> {
        let handle = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(failure(io::Error::last_os_error()));
        }
        Ok(Self(handle))
    }

    pub(crate) fn commit(mut self) -> Result<()> {
        if unsafe { CommitTransaction(self.0) } == 0 {
            return Err(failure(io::Error::last_os_error()));
        }
        unsafe { CloseHandle(self.0) };
        self.0 = null_mut();
        Ok(())
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RollbackTransaction(self.0);
                CloseHandle(self.0);
            }
        }
    }
}

pub(crate) struct Key(pub(crate) HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    // No transaction is needed for read-only status calls. Never create keys
    // during inspection. Open links themselves, not the referenced verb.
    pub(crate) fn open(path: &str, transaction: Option<&Transaction>) -> Result<Option<Self>> {
        let mut key = null_mut();
        let path = wide(path);
        let result = unsafe {
            match transaction {
                Some(tx) => RegOpenKeyTransactedW(
                    HKEY_CURRENT_USER,
                    path.as_ptr(),
                    REG_OPTION_OPEN_LINK,
                    KEY_READ | KEY_WRITE,
                    &mut key,
                    tx.0,
                    null(),
                ),
                None => RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    path.as_ptr(),
                    REG_OPTION_OPEN_LINK,
                    KEY_READ,
                    &mut key,
                ),
            }
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(result)?;
        Ok(Some(Self(key)))
    }
}
