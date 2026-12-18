//! The shell needs a permanent GUI path even when PATH integration is off.
//! Scope it to the action, never to whichever portable build happened to run.
use super::*;
use crate::taskbar_shell::{self, APP_ID};
use windows_sys::Win32::UI::Shell::FOLDERID_StartMenu;

const BINARY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fileskiff_desktop.exe"));
const DIRECTORY: &str = "FileSkiff";
const NAME: &str = "FileSkiff.exe";
const RECORD: &str = "FileSkiff.target";
const MAGIC: &str = "FileSkiff.Desktop/1";

struct Entry {
    target: PathBuf,
    version: Version,
    sha: String,
    binary: String,
}
impl Entry {
    fn read(root: &Path) -> io::Result<Self> {
        let record = regular(&root.join(DIRECTORY).join(RECORD), false)?;
        if record.metadata()?.len() > 8192 {
            return Err(denied());
        }
        let mut raw = Vec::new();
        record.take(8193).read_to_end(&mut raw)?;
        let data = String::from_utf8(protect(&raw, false)?).map_err(|_| denied())?;
        let lines = data.lines().collect::<Vec<_>>();
        let [MAGIC, base, name, sha, binary] = lines.as_slice() else {
            return Err(denied());
        };
        let (version, Some(id)) = package_name(name).ok_or_else(denied)? else {
            return Err(denied());
        };
        if !root.to_str().is_some_and(|s| s.eq_ignore_ascii_case(base))
            || [sha, binary]
                .iter()
                .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            || !id.eq_ignore_ascii_case(&sha[..8])
        {
            return Err(denied());
        }
        Ok(Self {
            target: root.join(name),
            version,
            sha: sha.to_string(),
            binary: binary.to_string(),
        })
    }
    fn matches(&self, cache: &Cache) -> bool {
        self.target == cache.exe && self.sha == cache.sha
    }
}
fn write(path: &Path, data: &[u8], prior: Option<&str>) -> io::Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(denied)?)?;
    staged.write_all(data)?;
    staged.as_file().sync_all()?;
    if let Some(expected) = prior {
        if hash_exe(&regular(path, false)?)? != expected {
            return Err(denied());
        }
        staged.persist(path).map_err(|e| e.error)?;
    } else {
        staged.persist_noclobber(path).map_err(|e| e.error)?;
    }
    Ok(())
}

impl Cache {
    fn install_desktop(&self) -> io::Result<PathBuf> {
        let dir = self.folder.join(DIRECTORY);
        if !dir.try_exists()? {
            fs::create_dir(&dir)?
        }
        let _pin = pin_dir(&dir)?;
        let exe = dir.join(NAME);
        let record = dir.join(RECORD);
        let own = digest(BINARY);
        let existing = if exe.try_exists()? {
            Some(hash_exe(&regular(&exe, false)?)?)
        } else {
            None
        };
        let mut before = None;
        if record.try_exists()? {
            let hash = hash_exe(&regular(&record, false)?)?;
            let old = Entry::read(&self.folder)?;
            if old.version.cmp_precedence(&self.version).is_gt()
                || (old.version == self.version && !old.matches(self))
                || existing
                    .as_ref()
                    .is_some_and(|s| *s != own && *s != old.binary)
            {
                return Err(denied());
            }
            if old.matches(self) && old.binary == own && existing.as_ref() == Some(&own) {
                return Ok(exe);
            }
            before = Some(hash);
        } else if existing.as_ref().is_some_and(|s| *s != own) {
            return Err(denied());
        }
        // Replace the compatible helper first. Either version understands
        // the previous target until the single atomic record switch.
        if existing.as_ref() != Some(&own) {
            write(&exe, BINARY, existing.as_deref())?;
        }
        let _verified = regular(&exe, false)?;
        if hash_exe(&_verified)? != own {
            return Err(denied());
        }
        let name = self
            .exe
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(denied)?;
        let info = format!(
            "{MAGIC}\n{}\n{name}\n{}\n{own}",
            self.folder.to_str().ok_or_else(denied)?,
            self.sha
        );
        write(&record, &protect(info.as_bytes(), true)?, before.as_deref())?;
        if !Entry::read(&self.folder)?.matches(self) {
            return Err(denied());
        }
        Ok(exe)
    }
    fn migrate_links(&self, launcher: &Path, roots: &[PathBuf]) -> io::Result<usize> {
        // Verify a previous package only if a matching shortcut exists.
        let candidates = self.candidates()?;
        let mut count = 0;
        for root in roots {
            let Ok(_dir) = pin_dir(root) else { continue };
            let Ok(items) = fs::read_dir(root) else {
                continue;
            };
            for file in items.flatten().take(4096) {
                let path = file.path();
                if !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
                    || !standard_name(&path)
                    || !file.metadata().is_ok_and(|m| {
                        m.is_file()
                            && m.len() <= 1024 * 1024
                            && m.file_attributes()
                                & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE)
                                == 0
                    })
                {
                    continue;
                }
                let Ok(link) = taskbar_shell::read_link(&path) else {
                    continue;
                };
                if !standard(&link, &self.folder) || link.target == launcher {
                    continue;
                }
                let mut pinned = None;
                if link.target != self.exe {
                    let Some(candidate) = candidates.iter().find(|p| p.path == link.target) else {
                        continue;
                    };
                    let Ok(pin) = self.pin_previous(candidate, RELEASES) else {
                        continue;
                    };
                    if !pin.valid() {
                        continue;
                    }
                    pinned = Some(pin);
                }
                if taskbar_shell::retarget_link(&path, &link, launcher).is_ok() {
                    count += 1
                }
                drop(pinned);
            }
        }
        Ok(count)
    }
}

pub(super) fn standard_name(path: &Path) -> bool {
    path.file_stem().is_some_and(|s| {
        s.eq_ignore_ascii_case("FileSkiff") || s == "青屿" || s == "青屿文件管理器"
    })
}

fn standard(link: &taskbar_shell::Link, folder: &Path) -> bool {
    (link.app_id.is_empty() || link.app_id == APP_ID)
        && (link.arguments.is_empty() || link.arguments.eq_ignore_ascii_case("--maximized"))
        && (link.icon.as_os_str().is_empty() || (link.icon == link.target && link.icon_index == 0))
        && (link.working_dir.as_os_str().is_empty() || link.working_dir == folder)
        && link.target.parent() == Some(folder)
}

fn roots() -> Vec<PathBuf> {
    let mut paths = [&FOLDERID_Desktop, &FOLDERID_Programs, &FOLDERID_StartMenu]
        .into_iter()
        .filter_map(known_folder)
        .collect::<Vec<_>>();
    if let Some(user) = known_folder(&FOLDERID_UserPinned) {
        paths.push(user.join("TaskBar"));
        paths.push(user.join("StartMenu"));
    }
    paths
}

// The portable edition updates in place. It must never adopt a Quicker
// installation, register itself in PATH or create a companion file.
pub(crate) fn launcher(expected: Option<&str>) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if !crate::update::managed_path(&exe) {
        return Some(exe);
    }
    let cache = Cache::current().ok()??;
    if !cache.menu_root(&files::local_app_data()?) {
        return None;
    }
    if let Some(hash) = expected {
        if !hash.eq_ignore_ascii_case(&cache.sha) {
            return None;
        }
        return cache.install_desktop().ok();
    }
    let _receipt = verified_receipt(&exe, &cache.sha, false).ok()?;
    let entry = Entry::read(&cache.folder).ok()?;
    let helper = cache.folder.join(DIRECTORY).join(NAME);
    (entry.matches(&cache) && hash_exe(&regular(&helper, false).ok()?).ok()? == entry.binary)
        .then_some(helper)
}

// The standby process checks the launch receipt before binding Win+E.
// Do this small verification now and leave the expensive work to the caller.
pub(crate) fn maintenance(
    expected: Option<String>,
    launcher: Option<PathBuf>,
) -> Option<impl FnOnce()> {
    let helper = launcher.filter(|path| crate::update::managed_path(path));
    let verified = match expected {
        Some(hash) => Some(record_and_release(Cache::current().ok()??, hash)?),
        None if helper.is_some() => None,
        None => return None,
    };
    Some(move || {
        if let Some(hash) = verified {
            let _ = after_start(&hash);
        } else if let Some(helper) = helper {
            let _ = retry(&helper);
        }
    })
}

// The child needs its own Cache::current() for its launcher and receipt
// checks. Holding Cache inside the returned closure blocks that child.
fn record_and_release(cache: Cache, hash: String) -> Option<String> {
    cache.record_start(&hash).ok()?.then_some(hash)
}

// An empty legacy directory or its leftover install lock is not a package.
// Avoid re-hashing the current build and scanning Shell references for those.
fn older_package_exists(root: &Path, build: &Version) -> io::Result<bool> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some((version, _)) = package_name(name) {
            if version.cmp_precedence(build).is_lt() && entry.file_type()?.is_file() {
                return Ok(true);
            }
        } else if let Ok(version) = Version::parse(name)
            && version.build.is_empty()
            && version.cmp_precedence(build).is_lt()
            && entry.file_type()?.is_dir()
            && entry.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && fs::symlink_metadata(entry.path().join(LEGACY)).is_ok_and(|m| m.is_file())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn retry(helper: &Path) -> io::Result<()> {
    let root = helper.parent().and_then(Path::parent).ok_or_else(denied)?;
    let build = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|_| denied())?;
    if !older_package_exists(root, &build)? {
        return Ok(());
    }
    let cache = Cache::current()?.ok_or_else(denied)?;
    if !cache.menu_root(&files::local_app_data().ok_or_else(denied)?) {
        return Err(denied());
    }
    retry_verified(&cache, helper, || References::scan(root)).map(drop)
}

fn retry_verified(
    cache: &Cache,
    helper: &Path,
    references: impl FnOnce() -> io::Result<References>,
) -> io::Result<Report> {
    // Recheck under the cache mutex. A newer release might have taken
    // ownership between shell startup and WebView initialization.
    if helper != cache.folder.join(DIRECTORY).join(NAME) {
        return Err(denied());
    }
    let _receipt = verified_receipt(&cache.exe, &cache.sha, false)?;
    let entry = Entry::read(&cache.folder)?;
    let binary = regular(helper, false)?;
    if !entry.matches(cache) || hash_exe(&binary)? != entry.binary {
        return Err(denied());
    }
    cache
        .scan(Mode::Automatic, RELEASES, references)
        .map(|(_, report)| report)
}

pub(super) fn follow(cache: &Cache, expected: &str) -> io::Result<()> {
    if !cache.menu_root(&files::local_app_data().ok_or_else(denied)?) {
        return Err(denied());
    }
    let _verified = cache.pin_current(expected)?;
    let helper = cache.install_desktop()?;
    cache.migrate_links(&helper, &roots())?;
    Ok(())
}

// A failed migration must not leave a working shortcut pointing at a helper
// whose last known good target was collected by the old-package sweep.
pub(super) fn referenced(root: &Path) -> io::Result<Option<String>> {
    if !root.join(DIRECTORY).join(RECORD).try_exists()? {
        return Ok(None);
    }
    Entry::read(root).map(|entry| Some(files::path_key(&entry.target)))
}

pub(crate) fn owned_launcher(exe: &Path) -> Option<PathBuf> {
    let root = exe.parent()?;
    if !action_dir(root) || !valid_dir(&root.join(DIRECTORY)) {
        return None;
    }
    let helper = root.join(DIRECTORY).join(NAME);
    let e = Entry::read(root).ok()?;
    (e.target == exe && hash_exe(&regular(&helper, false).ok()?).ok()? == e.binary)
        .then_some(helper)
}

pub(super) fn uninstall(cache: &Cache) -> io::Result<()> {
    let Some(launcher) = owned_launcher(&cache.exe) else {
        return Ok(());
    };
    let dir = cache.folder.join(DIRECTORY);
    let proof = Entry::read(&cache.folder)?;
    let binary = regular(&launcher, true)?;
    let record = regular(&dir.join(RECORD), true)?;
    if proof.matches(cache) && proof.binary == hash_exe(&binary)? {
        dispose(binary)?;
        dispose(record)?;
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HSTRING;
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp
            .path()
            .join(r"测试 数据\Quicker\action-data\0e87d372-2525-4149-bde0-6f663b7f7853");
        fs::create_dir_all(&root).unwrap();
        (tmp, root)
    }
    fn open(root: &Path, v: u8) -> Cache {
        let bytes = format!("version {v}");
        let v = Version::parse(&format!("2.0.0-preview.{v}")).unwrap();
        let exe = root.join(format!(
            "{PREFIX}{v}-{}.exe",
            &digest(bytes.as_bytes())[..8].to_uppercase()
        ));
        if !exe.exists() {
            fs::write(&exe, bytes).unwrap()
        }
        let cache = Cache::open(&exe, &v).unwrap().unwrap();
        assert!(cache.record_start(&cache.sha).unwrap());
        cache
    }
    #[test]
    fn standby_can_verify_the_receipt_before_the_sweep() {
        let (_temp, root) = fixture();
        let cache = open(&root, 44);
        let path = cache.exe.clone();
        let version = cache.version.clone();
        let hash = cache.sha.clone();
        let receipt = record_and_release(cache, hash).unwrap();
        // A Windows mutex is reentrant on one thread. Use a different
        // thread to model the actual standby child opening this folder.
        std::thread::spawn(move || {
            let child = Cache::open(&path, &version).unwrap().unwrap();
            assert_eq!(child.sha, receipt);
            assert!(verified_receipt(&path, &receipt, false).is_ok());
        })
        .join()
        .unwrap();
    }

    fn link(file: &Path, target: &Path, args: &str) {
        unsafe {
            let status = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            status.ok().unwrap();
            let shell: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shell.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
            shell
                .SetWorkingDirectory(&HSTRING::from(target.parent().unwrap().as_os_str()))
                .unwrap();
            shell.SetArguments(&HSTRING::from(args)).unwrap();
            shell
                .cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(file.as_os_str()), true)
                .unwrap();
            drop(shell);
            CoUninitialize();
        }
    }
    #[test]
    fn pin_is_migrated_once_then_follows_the_target_without_rewriting_the_link() {
        let (temp, root) = fixture();
        let previous = open(&root, 31);
        let shortcut = temp.path().join("FileSkiff.lnk");
        link(&shortcut, &previous.exe, "");
        let custom = temp.path().join("青屿.lnk");
        link(&custom, &previous.exe, "--open D:\\Work");
        let custom_before = fs::read(&custom).unwrap();
        drop(previous);
        let roots = [temp.path().to_path_buf()];
        let cache = open(&root, 32);
        let first = cache.install_desktop().unwrap();
        assert_eq!(cache.migrate_links(&first, &roots).unwrap(), 1);
        let pin = taskbar_shell::read_link(&shortcut).unwrap();
        assert_eq!(pin.app_id, APP_ID);
        assert_eq!(pin.target, first);
        assert_eq!(pin.working_dir, root);
        let saved = fs::read(&shortcut).unwrap();
        assert_eq!(owned_launcher(&cache.exe), Some(first.clone()));
        drop(cache);
        let cache = open(&root, 33);
        assert_eq!(first, cache.install_desktop().unwrap());
        assert_eq!(cache.migrate_links(&first, &roots).unwrap(), 0);
        assert_eq!(fs::read(&custom).unwrap(), custom_before);
        assert_eq!(fs::read(&shortcut).unwrap(), saved);
        assert!(Entry::read(&root).unwrap().matches(&cache));
        let record = fs::read(first.with_extension("target")).unwrap();
        assert_eq!(first, cache.install_desktop().unwrap());
        assert_eq!(fs::read(first.with_extension("target")).unwrap(), record);
        drop(cache);
        let old = open(&root, 32);
        assert!(old.install_desktop().is_err());
        assert_eq!(owned_launcher(&old.exe), None);
        uninstall(&old).unwrap();
        assert_eq!(fs::read(first.with_extension("target")).unwrap(), record);
        drop(old);
        let latest = open(&root, 33);
        let personal = first.with_file_name("notes.txt");
        fs::write(&personal, b"keep").unwrap();
        uninstall(&latest).unwrap();
        assert!(!first.exists() && !first.with_extension("target").exists());
        assert_eq!(fs::read(personal).unwrap(), b"keep");
    }

    #[test]
    fn retry_waits_for_old_windows_and_references_without_rewriting_the_entry() {
        let (tmp, root) = fixture();
        let old = open(&root, 33).exe;
        let app = open(&root, 34);
        let helper = app.install_desktop().unwrap();
        let route = helper.with_extension("target");
        let before = (identity::inspect(&helper), fs::read(&route).unwrap());
        let running = || {
            Ok(References {
                running: HashSet::from([files::path_key(&old)]),
                ..Default::default()
            })
        };
        let (rows, _) = app.scan(Mode::List, RELEASES, running).unwrap();
        assert_eq!(rows[0].reason, "busy");
        assert_eq!(retry_verified(&app, &helper, running).unwrap().removed, 0);
        let linked = || {
            Ok(References {
                paths: vec![files::path_key(&old)],
                ..Default::default()
            })
        };
        assert_eq!(retry_verified(&app, &helper, linked).unwrap().removed, 0);
        assert!(old.is_file());
        let idle = || Ok(References::default());
        assert_eq!(retry_verified(&app, &helper, idle).unwrap().removed, 1);
        assert!(!old.exists());
        assert_eq!(
            retry_verified(&app, &helper, || panic!("no inventory needed"))
                .unwrap()
                .removed,
            0
        );
        assert!(before == (identity::inspect(&helper), fs::read(&route).unwrap()));
        assert!(maintenance(None, Some(tmp.path().join("portable.exe"))).is_none());
        assert!(maintenance(None, None).is_none());
    }

    #[test]
    fn empty_version_folders_do_not_start_a_full_sweep() {
        let (_temp, root) = fixture();
        let app = open(&root, 34);
        let legacy = root.join("1.7.2");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join(".install.lock"), b"").unwrap();
        assert!(!older_package_exists(&root, &app.version).unwrap());
        fs::write(legacy.join(LEGACY), b"older").unwrap();
        assert!(older_package_exists(&root, &app.version).unwrap());
    }

    #[test]
    fn retry_cannot_claim_missing_receipts_foreign_or_stale_routes() {
        let (_tmp, root) = fixture();
        let old = open(&root, 32).exe;
        let old_helper = open(&root, 33).install_desktop().unwrap();
        let app = open(&root, 34);
        let idle = || Ok(References::default());
        assert!(retry_verified(&app, &old_helper, idle).is_err());
        let helper = app.install_desktop().unwrap();
        fs::write(&helper, b"unowned").unwrap();
        assert!(retry_verified(&app, &helper, idle).is_err());
        fs::write(&helper, BINARY).unwrap();
        let receipt = receipt_path(&app.exe, &app.sha);
        fs::remove_file(&receipt).unwrap();
        assert!(retry_verified(&app, &helper, idle).is_err());
        assert!(!receipt.exists());
        assert!(old.exists());
        fs::write(helper.with_extension("target"), b"damaged").unwrap();
        assert!(referenced(&root).is_err());
    }

    #[test]
    #[ignore = "requires the previous and current release EXEs"]
    fn desktop_launcher_follows_two_real_verified_builds() {
        let (_temp, root) = fixture();
        let mut shortcut = None;
        for name in ["FILESKIFF_PREVIOUS_TEST_EXE", "FILESKIFF_COMMAND_TEST_EXE"] {
            let source = PathBuf::from(std::env::var_os(name).unwrap());
            let output = std::process::Command::new(&source)
                .arg("--version")
                .output()
                .unwrap();
            assert!(output.status.success());
            let expected = String::from_utf8(output.stdout).unwrap();
            let version =
                Version::parse(expected.trim().strip_prefix("FileSkiff ").unwrap()).unwrap();
            let sha = hash_exe(&File::open(&source).unwrap()).unwrap();
            let file = root.join(format!("{PREFIX}{version}-{}.exe", sha[..8].to_uppercase()));
            fs::copy(source, &file).unwrap();
            let app = Cache::open(&file, &version).unwrap().unwrap();
            assert!(app.record_start(&sha).unwrap());
            let entry = app.install_desktop().unwrap();
            assert_eq!(&entry, shortcut.get_or_insert(entry.clone()));
            let result = std::process::Command::new(&entry)
                .arg("--version")
                .output()
                .unwrap();
            let actual = String::from_utf8(result.stdout).unwrap();
            assert!(result.status.success());
            assert_eq!(actual.trim(), expected.trim());
            println!(
                "{} -> {}",
                entry.file_name().unwrap().to_string_lossy(),
                actual.trim()
            );
        }
    }

    #[test]
    fn altered_or_unverified_entries_remain_untouched() {
        let (tmp, root) = fixture();
        let previous = open(&root, 32);
        let old = previous.exe.clone();
        let shortcut = tmp.path().join("FileSkiff.lnk");
        link(&shortcut, &old, "");
        drop(previous);
        fs::write(&old, b"tampered").unwrap();
        let app = open(&root, 33);
        let dest = app.install_desktop().unwrap();
        assert_eq!(
            app.migrate_links(&dest, &[tmp.path().to_owned()]).unwrap(),
            0
        );
        assert_eq!(taskbar_shell::read_link(&shortcut).unwrap().target, old);
        let stamp = dest.with_extension("target");
        let valid = fs::read(&stamp).unwrap();
        fs::write(&dest, b"foreign").unwrap();
        assert!(app.install_desktop().is_err());
        uninstall(&app).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"foreign");
        assert_eq!(fs::read(&stamp).unwrap(), valid);
        fs::write(&dest, BINARY).unwrap();
        fs::write(&stamp, b"edited").unwrap();
        assert!(app.install_desktop().is_err());
        assert_eq!(fs::read(&stamp).unwrap(), b"edited");
    }
}
