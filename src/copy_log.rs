//! Private, per-transfer journals. The owner of the exclusive handle is the
//! only process allowed to append or retire a journal. Nothing in the payload
//! is interpreted as a path by this module, including during uninstall.
use crate::files::{self, identity};
use crate::profile_cleanup::{mark_deleted, plain_stream};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag, aead::AeadInPlace};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
    },
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};

const MAGIC: &[u8] = b"FileSkiff.CopyLog/1\0";
const PREFIX: &str = ".FileSkiff-Copy-";
const MAX_FILES: usize = 32;
const MAX_PLAN: usize = 1024 * 1024;
const MAX_EVENT: usize = 4096;
const MAX_LOG: usize = 3 * MAX_PLAN;
const KEY: usize = 32;
const FRAME: usize = 4 + 12 + 16; // length, random nonce, detached tag
const END: u32 = u32::MAX;
const UNSAFE_ATTRIBUTES: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_RECALL_ON_OPEN;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn random(bytes: &mut [u8]) -> io::Result<()> {
    getrandom::fill(bytes).map_err(|_| io::ErrorKind::Other.into())
}

pub(crate) fn is_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(".log"))
        .is_some_and(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

// Keep the directory ancestry in place just for discovery/creation. An
// active journal must not lock an entire profile for the lifetime of a job.
fn pin(storage: &Path) -> io::Result<(Vec<File>, identity::Identity)> {
    if !storage.is_absolute()
        || !identity::local(storage)
        || storage
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(invalid());
    }
    let mut guards = Vec::new();
    for path in storage.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let f = identity::open(path, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
        let meta = f.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & UNSAFE_ATTRIBUTES != 0 {
            return Err(invalid());
        }
        guards.push(f);
    }
    let id = guards
        .last()
        .and_then(identity::stable)
        .ok_or_else(invalid)?;
    Ok((guards, id))
}

// Only slot allocation needs serialization. Readers use share_mode(0), so
// no process can open a half-created or still active file.
struct Gate(OwnedHandle);

impl Gate {
    fn acquire(scope: identity::Identity) -> io::Result<Self> {
        let digest = Sha256::digest(scope.fingerprint());
        let name: Vec<_> = format!(r"Global\FileSkiff.CopySlots.{digest:x}")
            .encode_utf16()
            .chain([0])
            .collect();
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        match unsafe { WaitForSingleObject(handle, 1500) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(owned)),
            _ => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

fn candidates(storage: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(storage)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(is_name) {
            paths.push(entry.path());
            if paths.len() == MAX_FILES {
                break;
            }
        }
    }
    Ok(paths)
}

fn open(path: &Path, create: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .create_new(create)
        .open(path)
}

fn checked_id(file: &File) -> io::Result<identity::Identity> {
    let m = file.metadata()?;
    if !m.is_file() || m.file_attributes() & UNSAFE_ATTRIBUTES != 0 {
        return Err(invalid());
    }
    identity::stable(file).ok_or_else(invalid)
}

fn binding(path: &Path, dir: identity::Identity, id: identity::Identity) -> [u8; 32] {
    Sha256::new()
        .chain_update(MAGIC)
        .chain_update(dir.fingerprint())
        .chain_update(id.fingerprint())
        .chain_update(files::path_key(path).as_bytes())
        .finalize()
        .into()
}

// The unwrapped buffer starts with a random, per-file AEAD key.
struct Secret(Vec<u8>);

impl Drop for Secret {
    fn drop(&mut self) {
        for b in self.0.iter_mut().take(KEY) {
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

fn dpapi(bytes: &[u8], entropy: &[u8; 32], protect: bool) -> io::Result<Vec<u8>> {
    let blob = |input: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr().cast_mut(),
    };
    let input = blob(bytes);
    let salt = blob(entropy);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Both byte slices remain live during the synchronous call. No prompts
    // or machine-wide key are used, even when inspecting an unknown file.
    let result = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                &salt,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &salt,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if result == 0 || output.pbData.is_null() {
        return Err(io::Error::last_os_error());
    }
    // DPAPI owns this allocation until LocalFree.
    let plain = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
    let copy = plain.to_vec();
    if !protect {
        plain.fill(0);
    }
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(copy)
}

struct Chain {
    cipher: ChaCha20Poly1305,
    sequence: u64,
    previous: [u8; 16],
}

impl Chain {
    fn new(secret: &Secret, wrapped: &[u8]) -> io::Result<Self> {
        let key = secret.0.get(..KEY).ok_or_else(invalid)?;
        let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|_| invalid())?;
        let mut previous = [0; 16];
        previous.copy_from_slice(&Sha256::digest(wrapped)[..16]);
        Ok(Self {
            cipher,
            sequence: 0,
            previous,
        })
    }

    fn aad(&self, len: u32) -> [u8; 28] {
        let mut context = [0; 28];
        context[..8].copy_from_slice(&self.sequence.to_le_bytes());
        context[8..12].copy_from_slice(&len.to_le_bytes());
        context[12..].copy_from_slice(&self.previous);
        context
    }

    fn advance(&mut self, tag: &Tag) {
        self.previous.copy_from_slice(tag);
        self.sequence += 1;
    }

    fn seal(&mut self, data: Option<&[u8]>, output: &mut Vec<u8>) -> io::Result<()> {
        let len = data.map_or(END, |s| s.len() as u32);
        let mut nonce = Nonce::default();
        random(&mut nonce)?;
        output.extend_from_slice(&len.to_le_bytes());
        output.extend_from_slice(&nonce);
        let start = output.len();
        output.extend_from_slice(data.unwrap_or_default());
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce, &self.aad(len), &mut output[start..])
            .map_err(|_| invalid())?;
        output.extend_from_slice(&tag);
        if data.is_some() {
            self.advance(&tag);
        }
        Ok(())
    }

    fn read(&mut self, input: &mut &[u8]) -> io::Result<Option<Vec<u8>>> {
        let len = number(input)?;
        if len != END && len as usize > MAX_EVENT {
            return Err(invalid());
        }
        let mut nonce = Nonce::default();
        nonce.copy_from_slice(take(input, 12)?);
        let mut data = take(input, if len == END { 0 } else { len as usize })?.to_vec();
        let mut tag = Tag::default();
        tag.copy_from_slice(take(input, 16)?);
        self.cipher
            .decrypt_in_place_detached(&nonce, &self.aad(len), &mut data, &tag)
            .map_err(|_| invalid())?;
        if len == END {
            if !input.is_empty() {
                return Err(invalid());
            }
            return Ok(None);
        }
        self.advance(&tag);
        Ok(Some(data))
    }
}

fn take<'a>(input: &mut &'a [u8], count: usize) -> io::Result<&'a [u8]> {
    let (head, rest) = input.split_at_checked(count).ok_or_else(invalid)?;
    *input = rest;
    Ok(head)
}

fn number(input: &mut &[u8]) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        take(input, 4)?.try_into().map_err(|_| invalid())?,
    ))
}

struct Decoded {
    chain: Chain,
    plan: Vec<u8>,
    events: Vec<Vec<u8>>,
}

fn decode(mut file: &File, entropy: &[u8; 32]) -> io::Result<Decoded> {
    let size = file.metadata()?.len();
    if size > MAX_LOG as u64 || size < (MAGIC.len() + 4 + FRAME) as u64 {
        return Err(invalid());
    }
    file.rewind()?;
    let mut data = vec![0; size as usize];
    file.read_exact(&mut data)?;
    let mut input = data.strip_prefix(MAGIC).ok_or_else(invalid)?;
    let length = number(&mut input)? as usize;
    if length < KEY || length > input.len().saturating_sub(FRAME) {
        return Err(invalid());
    }
    let wrapped = take(&mut input, length)?;
    let secret = Secret(dpapi(wrapped, entropy, false)?);
    if !(KEY..=KEY + MAX_PLAN).contains(&secret.0.len()) {
        return Err(invalid());
    }
    let mut chain = Chain::new(&secret, wrapped)?;
    let mut events = Vec::new();
    // EOF is not a valid terminator: missing even part of a receipt must
    // never turn an interrupted write into a retry of a shorter log.
    while let Some(event) = chain.read(&mut input)? {
        events.push(event);
    }
    Ok(Decoded {
        chain,
        plan: secret.0[KEY..].to_vec(),
        events,
    })
}

/// Used only on the pinned, read-only file supplied by the uninstall plan.
pub(crate) fn owns(path: &Path, file: &File) -> bool {
    let verify = || -> io::Result<()> {
        let dir = path.parent().ok_or_else(invalid)?;
        let directory = identity::open(
            dir,
            FILE_TRAVERSE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )?;
        let scope = identity::stable(&directory).ok_or_else(invalid)?;
        let entropy = binding(path, scope, checked_id(file)?);
        decode(file, &entropy)?;
        Ok(())
    };
    verify().is_ok()
}

pub(crate) struct Log {
    file: Option<File>,
    id: identity::Identity,
    len: u64,
    chain: Chain,
    failed: bool,
}

impl std::fmt::Debug for Log {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Log").finish_non_exhaustive()
    }
}

impl Log {
    pub(crate) fn create(storage: &Path, plan: &[u8]) -> io::Result<Self> {
        if plan.len() > MAX_PLAN {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (_guards, scope) = pin(storage)?;
        let (path, mut file) = {
            let _gate = Gate::acquire(scope)?;
            if candidates(storage)?.len() >= MAX_FILES {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let mut random_id = [0; 16];
            random(&mut random_id)?;
            let path = storage.join(format!(
                "{PREFIX}{:032x}.log",
                u128::from_le_bytes(random_id)
            ));
            let file = open(&path, true)?;
            (path, file)
        };
        let mut create = || -> io::Result<Self> {
            let id = checked_id(&file)?;
            let mut secret = Secret(vec![0; KEY + plan.len()]);
            random(&mut secret.0[..KEY])?;
            secret.0[KEY..].copy_from_slice(plan);
            let wrapped = dpapi(&secret.0, &binding(&path, scope, id), true)?;
            let mut chain = Chain::new(&secret, &wrapped)?;
            let mut initial = Vec::with_capacity(MAGIC.len() + 4 + wrapped.len() + FRAME);
            initial.extend_from_slice(MAGIC);
            initial.extend_from_slice(&(wrapped.len() as u32).to_le_bytes());
            initial.extend_from_slice(&wrapped);
            chain.seal(None, &mut initial)?;
            if initial.len() > MAX_LOG {
                return Err(invalid());
            }
            file.write_all(&initial)?;
            file.sync_data()?;
            if !plain_stream(&file, false) {
                return Err(invalid());
            }
            Ok(Self {
                file: None,
                id,
                len: initial.len() as u64,
                chain,
                failed: false,
            })
        };
        match create() {
            Ok(mut log) => {
                log.file = Some(file);
                Ok(log)
            }
            Err(error) => {
                // Leave an unexpected link or alternate stream untouched,
                // even if the initial write itself failed.
                if checked_id(&file).is_ok() && plain_stream(&file, false) {
                    let _ = mark_deleted(&file);
                }
                Err(error)
            }
        }
    }

    pub(crate) fn append(&mut self, event: &[u8]) -> io::Result<()> {
        if self.failed {
            return Err(invalid());
        }
        self.failed = true;
        let file = self.file.as_mut().ok_or_else(invalid)?;
        if event.len() > MAX_EVENT || self.len + (FRAME + event.len()) as u64 > MAX_LOG as u64 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Replace the authenticated end frame and append its successor in
        // one unbuffered File write. Only the initial record requires a flush.
        let mut bytes = Vec::with_capacity(2 * FRAME + event.len());
        self.chain.seal(Some(event), &mut bytes)?;
        self.chain.seal(None, &mut bytes)?;
        file.seek(SeekFrom::Start(self.len - FRAME as u64))?;
        file.write_all(&bytes)?;
        self.len += (FRAME + event.len()) as u64;
        self.failed = false;
        Ok(())
    }

    pub(crate) fn remove(&mut self) -> io::Result<()> {
        if let Some(file) = &self.file {
            if checked_id(file)? != self.id || !plain_stream(file, false) {
                return Err(invalid());
            }
            mark_deleted(file)?;
            self.file.take();
        }
        Ok(())
    }
}

pub(crate) fn scan(storage: &Path) -> Vec<(Log, Vec<u8>, Vec<Vec<u8>>)> {
    let Ok((_guards, scope)) = pin(storage) else {
        return Vec::new();
    };
    let claim = |path: PathBuf| -> io::Result<_> {
        let file = open(&path, false)?;
        let id = checked_id(&file)?;
        if !plain_stream(&file, false) {
            return Err(invalid());
        }
        let len = file.metadata()?.len();
        let parsed = decode(&file, &binding(&path, scope, id))?;
        let log = Log {
            file: Some(file),
            id,
            len,
            chain: parsed.chain,
            failed: false,
        };
        Ok((log, parsed.plan, parsed.events))
    };
    candidates(storage)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| claim(path).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::windows::fs::symlink_dir, sync::Barrier, thread};

    fn only(dir: &Path) -> PathBuf {
        let mut paths = candidates(dir).unwrap();
        assert_eq!(paths.len(), 1);
        paths.pop().unwrap()
    }

    #[test]
    fn exclusive_encrypted_log_can_be_claimed_once_and_extended() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let plan = "计划 C:\\临时文件\\测试文件.txt".as_bytes();
        let event = b"publishing message with a sentinel";
        let mut log = Log::create(dir, plan).unwrap();
        let path = only(dir);
        assert!(fs::read(&path).is_err());
        log.append(event).unwrap();
        assert!(scan(dir).is_empty());
        drop(log);

        let bytes = fs::read(&path).unwrap();
        assert!(bytes.starts_with(MAGIC));
        assert!(!bytes.windows(plan.len()).any(|v| v == plan));
        assert!(!bytes.windows(event.len()).any(|v| v == event));
        let gate = Barrier::new(2);
        let mut claims = thread::scope(|s| {
            let claim = || {
                gate.wait();
                scan(dir)
            };
            let t = s.spawn(claim);
            let mut ours = claim();
            ours.extend(t.join().unwrap());
            ours
        });
        assert_eq!(claims.len(), 1);
        let (mut log, restored, events) = claims.pop().unwrap();
        assert_eq!(restored, plan);
        assert_eq!(events, vec![event.to_vec()]);
        assert!(scan(dir).is_empty());
        log.append(b"copied").unwrap();
        drop(log);
        let (mut claimed, _, events) = scan(dir).pop().unwrap();
        assert_eq!(events, vec![event.to_vec(), b"copied".to_vec()]);
        claimed.remove().unwrap();
        assert!(!path.exists());
        assert!(claimed.append(event).is_err());
        claimed.remove().unwrap();
    }

    #[test]
    fn truncated_reordered_and_damaged_records_are_never_replayed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut log = Log::create(dir, b"header").unwrap();
        let path = only(dir);
        let first = log.len as usize - FRAME;
        log.append(b"alpha").unwrap();
        log.append(b"bravo").unwrap();
        drop(log);
        let original = fs::read(&path).unwrap();
        let second = first + FRAME + 5;
        let end = second + FRAME + 5;
        let corrupt = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            assert!(scan(dir).is_empty());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        };
        for n in [
            0,
            MAGIC.len(),
            first - 1,
            first,
            first + 1,
            first + FRAME,
            second,
            second + 2,
            end,
            original.len() - 1,
        ] {
            corrupt(&original[..n]);
        }
        for i in [
            0,
            MAGIC.len() + 3,
            first - 1,
            first + 6,
            second + 18,
            end + 25,
        ] {
            let mut damaged = original.clone();
            damaged[i] ^= 1;
            corrupt(&damaged);
        }
        let mut swapped = original.clone();
        swapped[first..end].rotate_left(FRAME + 5);
        corrupt(&swapped);
        let mut duplicated = original.clone();
        duplicated[second..end].copy_from_slice(&original[first..second]);
        corrupt(&duplicated);
        corrupt(&[&original[..], b"tail"].concat());
        fs::write(&path, original).unwrap();
        assert_eq!(scan(dir).len(), 1);
    }

    #[test]
    fn transplanted_files_aliases_and_streams_are_not_claimed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("one");
        let other = temp.path().join("two");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&other).unwrap();
        drop(Log::create(&dir, b"private plan").unwrap());
        let path = only(&dir);
        let bytes = fs::read(&path).unwrap();
        let moved = other.join(path.file_name().unwrap());
        fs::rename(&path, &moved).unwrap();
        assert!(scan(&other).is_empty());
        fs::write(&path, &bytes).unwrap();
        assert!(scan(&dir).is_empty());
        fs::remove_file(&path).unwrap();
        let renamed = dir.join(format!("{PREFIX}{:032x}.log", 1));
        fs::rename(&moved, &renamed).unwrap();
        assert!(scan(&dir).is_empty());
        fs::rename(&renamed, &path).unwrap();
        assert_eq!(scan(&dir).len(), 1);

        let alias = temp.path().join("alias");
        if symlink_dir(&dir, &alias).is_ok() {
            assert!(Log::create(&alias, b"plan").is_err());
            assert!(scan(&alias).is_empty());
        }
        let linked = other.join("held.txt");
        fs::hard_link(&path, &linked).unwrap();
        assert!(scan(&dir).is_empty());
        assert_eq!(fs::read(&linked).unwrap(), bytes);
        fs::remove_file(&linked).unwrap();
        let stream = path.with_file_name(format!(
            "{}:notes",
            path.file_name().unwrap().to_str().unwrap()
        ));
        fs::write(&stream, b"keep").unwrap();
        assert!(scan(&dir).is_empty());
        assert_eq!(fs::read(stream).unwrap(), b"keep");
    }

    #[test]
    fn last_slot_is_serialized_and_reusable_after_removal() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut logs: Vec<_> = (0..MAX_FILES - 1)
            .map(|_| Log::create(dir, b"plan").unwrap())
            .collect();
        let gate = Barrier::new(2);
        thread::scope(|s| {
            let create = || {
                gate.wait();
                Log::create(dir, b"last slot")
            };
            let other = s.spawn(create);
            let ours = create();
            let theirs = other.join().unwrap();
            assert_ne!(ours.is_ok(), theirs.is_ok());
            logs.push(ours.or(theirs).unwrap());
        });
        assert_eq!(candidates(dir).unwrap().len(), MAX_FILES);
        assert!(Log::create(dir, b"too many").is_err());
        assert!(scan(dir).is_empty());
        logs[0].remove().unwrap();
        logs.push(Log::create(dir, b"new").unwrap());
        for mut log in logs {
            log.remove().unwrap();
        }
        assert!(candidates(dir).unwrap().is_empty());
    }

    #[test]
    fn bounds_poison_failed_writes_but_allow_handle_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(Log::create(dir, &vec![1; MAX_PLAN + 1]).is_err());
        assert!(candidates(dir).unwrap().is_empty());
        let mut log = Log::create(dir, &vec![2; MAX_PLAN]).unwrap();
        log.append(&[3; MAX_EVENT]).unwrap();
        drop(log);
        let (mut log, plan, events) = scan(dir).pop().unwrap();
        assert_eq!(plan.len(), MAX_PLAN);
        assert_eq!(events[0].len(), MAX_EVENT);
        assert!(log.append(&[4; MAX_EVENT + 1]).is_err());
        assert!(log.append(b"uncertain").is_err());
        log.remove().unwrap();
        assert!(candidates(dir).unwrap().is_empty());

        let mut max = Log::create(dir, b"capacity").unwrap();
        let n = (MAX_LOG - max.len as usize) / (MAX_EVENT + FRAME);
        for _ in 0..n {
            max.append(&[5; MAX_EVENT]).unwrap();
        }
        assert!(max.append(&[5; MAX_EVENT]).is_err());
        assert!(max.file.as_ref().unwrap().metadata().unwrap().len() <= MAX_LOG as u64);
        max.remove().unwrap();
        assert!(candidates(dir).unwrap().is_empty());
    }
}
