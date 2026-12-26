//! Minimal current-user registry access shared by the opt-in integrations.
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, HANDLE,
        INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CommitTransaction, CreateTransaction, RollbackTransaction},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_CREATED_NEW_KEY, REG_OPTION_NON_VOLATILE,
        REG_OPTION_OPEN_LINK, REG_SZ, RegCloseKey, RegCreateKeyTransactedW, RegOpenKeyExW,
        RegOpenKeyTransactedW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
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
    // REG_SZ only. Recheck both the type and size after allocating: another
    // process may replace a value between the two reads.
    pub(crate) fn read(&self, name: &str) -> Result<Option<String>> {
        let name = wide(name);
        let invalid = || failure(io::Error::from(io::ErrorKind::InvalidData));
        let mut kind = 0;
        let mut size = 0;
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                null_mut(),
                &mut size,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(rc)?;
        if kind != REG_SZ || !(2..=65536).contains(&size) || size % 2 != 0 {
            return Err(invalid());
        }
        let mut data = vec![0u16; size as usize / 2];
        check(unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        })?;
        if kind != REG_SZ
            || size as usize != data.len() * 2
            || data.pop() != Some(0)
            || data.contains(&0)
        {
            return Err(invalid());
        }
        String::from_utf16(&data).map(Some).map_err(|_| invalid())
    }

    /// (subkeys, values), including the default value if present.
    pub(crate) fn counts(&self) -> Result<(u32, u32)> {
        let (mut children, mut values) = (0, 0);
        check(unsafe {
            RegQueryInfoKeyW(
                self.0,
                null_mut(),
                null_mut(),
                null(),
                &mut children,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        Ok((children, values))
    }

    // If another owner created the key since inspection, leave it as-is.
    pub(crate) fn create_new(path: &str, tx: &Transaction) -> Result<Option<Self>> {
        let mut key = null_mut();
        let mut disposition = 0;
        check(unsafe {
            RegCreateKeyTransactedW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                null(),
                &mut key,
                &mut disposition,
                tx.0,
                null(),
            )
        })?;
        let key = Self(key);
        Ok((disposition == REG_CREATED_NEW_KEY).then_some(key))
    }

    pub(crate) fn set(&self, name: &str, value: &str) -> Result<()> {
        let data = wide(value);
        check(unsafe {
            RegSetValueExW(
                self.0,
                wide(name).as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        })
    }

    // Compare typed, NUL-terminated bytes without allocating a buffer sized
    // by an unknown registry value. None means the value does not exist.
    pub(crate) fn matches(&self, name: &str, value: &str) -> Result<Option<bool>> {
        let expected = wide(value);
        let mut data = vec![0u16; expected.len()];
        let mut size = (data.len() * 2) as u32;
        let mut kind = 0;
        let result = unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match result {
            ERROR_FILE_NOT_FOUND => Ok(None),
            ERROR_MORE_DATA => Ok(Some(false)),
            ERROR_SUCCESS => Ok(Some(
                kind == REG_SZ && size as usize == expected.len() * 2 && data == expected,
            )),
            _ => Err(failure(io::Error::from_raw_os_error(result as i32))),
        }
    }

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
