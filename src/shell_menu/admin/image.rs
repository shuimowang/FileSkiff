//! Protected, per-installation copy used by the optional folder integration.
//! No path, account, bytes or digest originate from an installer argument.
//! The ordinary user can verify the copy, but cannot provision or remove it.
use crate::{enhanced::install::identity, i18n::t};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, PathBuf, Prefix},
    ptr::null,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetFileInformationByHandle,
        GetFinalPathNameByHandleW, VOLUME_NAME_NT,
    },
    System::{
        LibraryLoader::GetModuleHandleW, ProcessStatus::K32GetMappedFileNameW,
        Threading::GetCurrentProcess,
    },
};

type Result<T> = std::result::Result<T, String>;
const FOLDER: &str = "FileSkiffFolderBridge";
const FILE: &str = "FileSkiffFolderBridge.exe";
const RECEIPT: &str = "owner.v1";
const MAX_BYTES: u64 = 128 * 1024 * 1024;

fn conflict() -> String {
    t(
        "无法确认青屿文件夹桥接程序或其归属。",
        "Could not verify the FileSkiff folder bridge or its owner.",
    )
    .to_owned()
}

pub(super) fn path() -> Result<PathBuf> {
    Ok(identity::program_files()
        .map_err(|_| conflict())?
        .join(FOLDER)
        .join(FILE))
}

pub(super) fn owner() -> Result<String> {
    identity::desktop_user()
}

fn receipt(sid: &str, image: &[u8]) -> Vec<u8> {
    encode_receipt(sid, Sha256::digest(image).into())
}

fn encode_receipt(sid: &str, digest: [u8; 32]) -> Vec<u8> {
    let hex = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    format!("FileSkiffFolderBridge/1\n{sid}\n{hex}\n").into_bytes()
}

// Status and COM startup do not need to retain a complete executable.
// Hash the same locked handle whose owner, ACL, size and links were checked.
fn check_stream(mut input: impl Read, sid: &str, proof: &[u8]) -> Result<()> {
    let mut signature = [0u8; 2];
    input.read_exact(&mut signature).map_err(|_| conflict())?;
    if signature != *b"MZ" {
        return Err(conflict());
    }
    let mut digest = Sha256::new();
    digest.update(signature);
    let mut chunk = vec![0; 128 * 1024];
    loop {
        match input.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => digest.update(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(conflict()),
        }
    }
    if proof != encode_receipt(sid, digest.finalize().into()) {
        return Err(conflict());
    }
    Ok(())
}

// Compare the NT path of the locked, non-reparse source handle with the
// executable really mapped into this process. Never copy a caller-selected
// program or resolve a relative executable through PATH.
fn current_image() -> Result<Vec<u8>> {
    let source = std::env::current_exe().map_err(|_| conflict())?;
    if !source.is_absolute()
        || !matches!(source.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    {
        return Err(conflict());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source)
        .map_err(|_| conflict())?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut mapped = vec![0u16; 32768];
    let mut actual = vec![0u16; mapped.len()];
    // SAFETY: Handles belong to this process. The buffers are disjoint,
    // contain the specified number of WCHARs, and live until both calls end.
    unsafe {
        let module = GetModuleHandleW(null());
        if module.is_null()
            || GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0
            || info.nNumberOfLinks != 1
            || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
                != 0
        {
            return Err(conflict());
        }
        let n = K32GetMappedFileNameW(
            GetCurrentProcess(),
            module.cast(),
            mapped.as_mut_ptr(),
            mapped.len() as _,
        ) as usize;
        let m = GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            actual.as_mut_ptr(),
            actual.len() as _,
            VOLUME_NAME_NT,
        ) as usize;
        if n == 0 || n >= mapped.len() || n != m || mapped[..n] != actual[..m] {
            return Err(conflict());
        }
    }
    let len = file.metadata().map_err(|_| conflict())?.len();
    if len == 0 || len > MAX_BYTES {
        return Err(conflict());
    }
    let mut data = Vec::with_capacity(len as usize);
    file.read_to_end(&mut data).map_err(|_| conflict())?;
    if data.len() as u64 != len || !data.starts_with(b"MZ") {
        return Err(conflict());
    }
    Ok(data)
}

struct Location {
    _parent: File,
    folder: PathBuf,
    sid: String,
}

impl Location {
    fn open(sid: String) -> Result<Self> {
        let base = identity::program_files().map_err(|_| conflict())?;
        let parent = identity::directory(&base).map_err(|_| conflict())?;
        Ok(Self {
            _parent: parent,
            folder: base.join(FOLDER),
            sid,
        })
    }

    // Only absence of the dedicated directory counts as "not installed".
    // A link, an incomplete installation or extra entries require review.
    fn existing(&self) -> Result<Option<File>> {
        match fs::symlink_metadata(&self.folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(conflict()),
            Ok(_) => {}
        }
        let guard = identity::directory(&self.folder).map_err(|_| conflict())?;
        let mut seen = (false, false);
        for entry in fs::read_dir(&self.folder).map_err(|_| conflict())? {
            let file = entry.map_err(|_| conflict())?.file_name();
            match file.to_str() {
                Some(FILE) if !seen.0 => seen.0 = true,
                Some(RECEIPT) if !seen.1 => seen.1 = true,
                _ => return Err(conflict()),
            }
        }
        if seen != (true, true) {
            return Err(conflict());
        }
        Ok(Some(guard))
    }

    fn verify(&self, _guard: &File) -> Result<Vec<u8>> {
        let proof = identity::read(&self.folder.join(RECEIPT), 512).map_err(|_| conflict())?;
        let image = identity::read(&self.folder.join(FILE), MAX_BYTES).map_err(|_| conflict())?;
        if !image.starts_with(b"MZ") || proof != receipt(&self.sid, &image) {
            return Err(conflict());
        }
        Ok(image)
    }

    fn create(&self, bytes: &[u8]) -> Result<()> {
        identity::create(&self.folder, None)?;
        let mut made_image = false;
        let mut made_receipt = false;
        let install = (|| {
            let guard = identity::directory(&self.folder).map_err(|_| conflict())?;
            identity::create(&self.folder.join(FILE), Some(bytes))?;
            made_image = true;
            identity::create(&self.folder.join(RECEIPT), Some(&receipt(&self.sid, bytes)))?;
            made_receipt = true;
            if self.verify(&guard)? != bytes {
                return Err(conflict());
            }
            Ok(())
        })();
        if install.is_err() {
            // Only names successfully created above can be removed. Never
            // traverse into an unrecognised directory or perform a tree delete.
            if let Ok(guard) = identity::directory(&self.folder) {
                if made_receipt {
                    let _ = fs::remove_file(self.folder.join(RECEIPT));
                }
                if made_image {
                    let _ = fs::remove_file(self.folder.join(FILE));
                }
                drop(guard);
                let _ = fs::remove_dir(&self.folder);
            }
        }
        install
    }
}

pub(super) fn validate() -> Result<bool> {
    let location = Location::open(owner()?)?;
    let Some(_guard) = location.existing()? else {
        return Ok(false);
    };
    let proof = identity::read(&location.folder.join(RECEIPT), 512).map_err(|_| conflict())?;
    let file =
        identity::open_verified(&location.folder.join(FILE), MAX_BYTES).map_err(|_| conflict())?;
    check_stream(file, &location.sid, &proof)?;
    Ok(true)
}

pub(super) fn install() -> Result<bool> {
    let location = Location::open(identity::installer_user()?)?;
    if let Some(guard) = location.existing()? {
        location.verify(&guard)?;
        return Ok(false);
    }
    location.create(&current_image()?)?;
    Ok(true)
}

pub(super) fn remove() -> Result<()> {
    let location = Location::open(identity::installer_user()?)?;
    let Some(guard) = location.existing()? else {
        return Ok(());
    };
    let image = location.verify(&guard)?;
    let exe = location.folder.join(FILE);
    let proof = location.folder.join(RECEIPT);
    // A busy image must leave a complete installation. Restore only bytes
    // just verified in memory. CREATE_NEW never overwrites a replacement.
    fs::remove_file(&exe).map_err(|e| e.to_string())?;
    if let Err(err) = fs::remove_file(&proof) {
        identity::create(&exe, Some(&image))?;
        return Err(err.to_string());
    }
    drop(guard);
    if let Err(err) = fs::remove_dir(&location.folder) {
        let _guard = identity::directory(&location.folder).map_err(|_| conflict())?;
        identity::create(&exe, Some(&image))?;
        identity::create(&proof, Some(&receipt(&location.sid, &image)))?;
        return Err(err.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_status_checks_cover_every_byte_and_reject_short_reads() {
        let mut bytes = vec![b'A'; 300_003];
        bytes[..2].copy_from_slice(b"MZ");
        let proof = receipt("S-1-5-21-1", &bytes);
        assert!(check_stream(bytes.as_slice(), "S-1-5-21-1", &proof).is_ok());
        for n in [0, 1, 2, 131_074, 300_002] {
            assert!(check_stream(&bytes[..n], "S-1-5-21-1", &proof).is_err());
        }
        assert!(check_stream(bytes.as_slice(), "S-1-5-21-2", &proof).is_err());
        bytes[250_000] ^= 1;
        assert!(check_stream(bytes.as_slice(), "S-1-5-21-1", &proof).is_err());
        assert!(check_stream(&b"zz"[..], "u", &receipt("u", b"zz")).is_err());
    }
    #[test]
    fn proof_is_bound_to_protocol_owner_and_binary() {
        let expected = receipt("S-1-5-21-1", b"MZ1");
        assert!(expected.starts_with(b"FileSkiffFolderBridge/1\nS-1-5-21-1\n"));
        assert_ne!(expected, receipt("S-1-5-21-2", b"MZ1"));
        assert_ne!(expected, receipt("S-1-5-21-1", b"MZ2"));
    }
}
