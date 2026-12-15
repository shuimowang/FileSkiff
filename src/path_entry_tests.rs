use super::*;
use std::process::Command;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_WRITE, REG_CREATED_NEW_KEY, RegCreateKeyExW, RegDeleteKeyW,
};

const PREFIX: &str = r"Software\FileSkiff.Command.Test.";
struct Fixture {
    name: String,
    root: tempfile::TempDir,
    app: Registration,
}
impl Fixture {
    fn new() -> Self {
        let name = format!("{PREFIX}{:016x}", getrandom::u64().unwrap());
        let mut raw = null_mut();
        let mut disposition = 0;
        check(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(&name).as_ptr(),
                0,
                null(),
                0,
                KEY_WRITE,
                null(),
                &mut raw,
                &mut disposition,
            )
        })
        .unwrap();
        drop(Key(raw));
        assert_eq!(disposition, REG_CREATED_NEW_KEY);
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("测试 目录").join("Commands");
        let app = Registration {
            exe: std::env::current_exe().unwrap(),
            dir,
        };
        Self { name, root, app }
    }
    fn read(&self) -> PathValue {
        PathValue::read(&Key::open(&self.name, None).unwrap().unwrap()).unwrap()
    }
    fn set(&self, kind: u32, text: &str) {
        let tx = Transaction::begin().unwrap();
        let key = Key::open(&self.name, Some(&tx)).unwrap().unwrap();
        PathValue {
            kind,
            text: text.into(),
        }
        .write(&key)
        .unwrap();
        drop(key);
        tx.commit().unwrap();
    }
    fn apply(&self, change: Option<bool>) -> Result<Value> {
        self.app.apply(&self.name, change)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self.name.starts_with(PREFIX));
        check(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&self.name).as_ptr()) }).unwrap();
    }
}

#[test]
fn cleanup_command_only_removes_the_owned_target_and_path_segment() {
    use windows_sys::Win32::System::Registry::{
        KEY_READ, REG_OPTION_NON_VOLATILE, RegCreateKeyTransactedW,
    };
    for origin in [Origin::Appended, Origin::External] {
        let tmp = tempfile::tempdir().unwrap();
        let reg = Registration {
            exe: tmp.path().join("FileSkiff.exe"),
            dir: tmp.path().join("Local").join("Commands"),
        };
        fs::create_dir_all(&reg.dir).unwrap();
        let dir = reg.dir.to_str().unwrap();
        let config = reg.dir.join(CONFIG);
        let helper = reg.dir.join(ALIAS);
        let content = format!(
            "{OWNER}\n{}\n{}\n{}\n{dir}\n1\n",
            reg.exe.display(),
            hash(LAUNCHER),
            origin.code()
        );
        fs::write(&config, &content).unwrap();
        fs::write(&helper, LAUNCHER).unwrap();

        // Never open Environment or commit this transaction. It contains a
        // unique, otherwise invisible test key for the complete round trip.
        let name = format!("{PREFIX}{:016x}", getrandom::u64().unwrap());
        let tx = Transaction::begin().unwrap();
        let mut raw = null_mut();
        let mut disposition = 0;
        check(unsafe {
            RegCreateKeyTransactedW(
                HKEY_CURRENT_USER,
                wide(&name).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                null(),
                &mut raw,
                &mut disposition,
                tx.0,
                null(),
            )
        })
        .unwrap();
        let key = Key(raw);
        assert_eq!(disposition, REG_CREATED_NEW_KEY);
        let before = format!(r#"%USERPROFILE%\tool;;"C:\extra;data";{dir};D:\After"#);
        PathValue {
            kind: REG_EXPAND_SZ,
            text: before.clone(),
        }
        .write(&key)
        .unwrap();
        let other = Registration {
            exe: tmp.path().join("Other.exe"),
            dir: reg.dir.clone(),
        };
        assert!(other.cleanup_plan(&name, Some(&tx)).is_err());
        let stale = reg.cleanup_plan(&name, Some(&tx)).unwrap().unwrap();
        let saved = tmp.path().join("saved");
        fs::rename(&helper, &saved).unwrap();
        fs::copy(&saved, &helper).unwrap();
        assert!(stale.stage_at(&reg, &name, &tx).is_err());
        assert_eq!(PathValue::read(&key).unwrap().text, before);
        let plan = reg.cleanup_plan(&name, Some(&tx)).unwrap().unwrap();
        let extra = reg.dir.join("other.txt");
        fs::write(&extra, b"preserve").unwrap();
        assert!(plan.stage_at(&reg, &name, &tx).is_err());
        assert!(reg.cleanup_plan(&name, Some(&tx)).is_err());
        assert_eq!(fs::read_to_string(&extra).unwrap(), "preserve");
        fs::rename(&extra, tmp.path().join("other.txt")).unwrap();
        let stage = plan.stage_at(&reg, &name, &tx).unwrap();
        let after = PathValue::read(&key).unwrap();
        assert_eq!(after.kind, REG_EXPAND_SZ);
        assert_eq!(
            after.text,
            if origin == Origin::External {
                before
            } else {
                r#"%USERPROFILE%\tool;;"C:\extra;data";D:\After"#.to_string()
            }
        );
        drop(key);
        stage.remove_files().unwrap();
        assert!(!config.exists() && !helper.exists());
        assert_eq!(reg.dir.exists(), origin == Origin::External);
        drop(tx);
        assert!(Key::open(&name, None).unwrap().is_none());
    }
}

#[test]
fn round_trip_raw_path_and_type() {
    for (kind, before) in [
        (0, ""),
        (REG_SZ, ""),
        (REG_SZ, "C:\\A;C:\\B;"),
        (
            REG_EXPAND_SZ,
            r#"%USERPROFILE%\bin;;"C:\quoted;folder";D:\Apps "#,
        ),
    ] {
        let f = Fixture::new();
        if kind != 0 {
            f.set(kind, before);
        }
        let original = f.read();
        assert_eq!(f.apply(None).unwrap()["enabled"], false);
        assert!(!f.app.dir.exists());
        assert_eq!(f.apply(Some(true)).unwrap()["enabled"], true);
        let enabled = f.read();
        assert!(enabled.text.starts_with(before));
        assert_eq!(enabled.kind, if kind == 0 { REG_EXPAND_SZ } else { kind });
        f.apply(Some(true)).unwrap();
        assert_eq!(f.read(), enabled);
        f.apply(Some(false)).unwrap();
        f.apply(Some(false)).unwrap();
        assert_eq!(f.read(), original);
        assert!(!f.app.dir.exists());
    }
}

#[test]
fn keep_manual_path_and_later_edits() {
    let f = Fixture::new();
    let original = format!(
        r#"C:\First;"{}\";D:\Last"#,
        f.app.dir.display().to_string().to_uppercase()
    );
    f.set(REG_EXPAND_SZ, &original);
    assert_eq!(f.apply(None).unwrap()["external"], true);
    assert_eq!(f.apply(Some(true)).unwrap()["external"], true);
    f.apply(Some(false)).unwrap();
    assert_eq!(f.read().text, original);
    f.set(REG_SZ, "C:\\Existing");
    f.apply(Some(true)).unwrap();
    f.set(REG_SZ, &format!(r"F:\New;{};G:\Other", f.read().text));
    f.apply(Some(false)).unwrap();
    assert_eq!(f.read().text, r"F:\New;C:\Existing;G:\Other");
}

#[test]
fn repair_relocation_and_missing_helper_without_duplicates() {
    let mut f = Fixture::new();
    f.apply(Some(true)).unwrap();
    let before = f.read();
    let exe = f.root.path().join("青屿 管理器-测试版.exe");
    fs::write(&exe, b"fixture only").unwrap();
    f.app.exe = exe;
    assert_eq!(f.apply(None).unwrap()["stale"], true);
    f.apply(Some(true)).unwrap();
    assert_eq!(f.read(), before);
    assert!(
        fs::read_to_string(f.app.dir.join(CONFIG))
            .unwrap()
            .contains("管理器-测试版")
    );
    fs::remove_file(f.app.dir.join(ALIAS)).unwrap();
    assert_eq!(f.apply(None).unwrap()["stale"], true);
    assert_eq!(f.apply(Some(true)).unwrap()["enabled"], true);
    assert_eq!(f.read(), before);
    f.apply(Some(false)).unwrap();
}

#[test]
fn legacy_alias_follows_the_target_but_only_explicit_repair_replaces_the_helper() {
    let mut f = Fixture::new();
    let root = f
        .root
        .path()
        .join(r"Quicker\action-data\7e0455da-1d04-4f7b-b513-79524fe47956");
    fs::create_dir_all(&root).unwrap();
    let previous = root.join("青屿文件管理器-2.0.0-preview.14-DB3FB814.exe");
    f.app.exe = root.join(format!(
        "青屿文件管理器-{}-1234ABCD.exe",
        env!("CARGO_PKG_VERSION")
    ));
    for exe in [&previous, &f.app.exe] {
        fs::write(exe, b"fixture").unwrap();
    }
    let dir = &f.app.dir;
    let config = dir.join(CONFIG);
    let helper = dir.join(ALIAS);
    fs::create_dir_all(dir).unwrap();
    let original = r"%SystemRoot%\System32;C:\user scripts";
    f.set(REG_EXPAND_SZ, &format!("{original};{}", dir.display()));
    let before = f.read();
    let legacy = b"v1 fixture, never executed";
    let binding = |owner: &str, target: &Path, bytes: &[u8]| {
        format!(
            "{owner}\n{}\n{}\nappended\n{}\n1\n",
            target.display(),
            hash(bytes),
            dir.display()
        )
    };
    fs::write(&helper, legacy).unwrap();
    fs::write(&config, binding(LEGACY_OWNER, &previous, legacy)).unwrap();
    let other = f.apply(None).unwrap();
    assert_eq!(other["enabled"], false);
    assert_eq!(other["available"], true);
    assert_eq!(other["stale"], true);

    assert!(f.app.follow_update(&f.name).unwrap());
    assert!(!f.app.follow_update(&f.name).unwrap());
    let pending = f.apply(None).unwrap();
    assert_eq!(pending["enabled"], true);
    assert_eq!(pending["available"], true);
    assert_eq!(pending["stale"], true);
    assert_eq!(pending["conflict"], false);
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        binding(LEGACY_OWNER, &f.app.exe, legacy)
    );
    assert_eq!(fs::read(&helper).unwrap(), legacy);
    assert_eq!(f.read(), before);

    let repaired = f.apply(Some(true)).unwrap();
    assert_eq!(repaired["enabled"], true);
    assert_eq!(repaired["stale"], false);
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        binding(OWNER, &f.app.exe, LAUNCHER)
    );
    assert_eq!(fs::read(&helper).unwrap(), LAUNCHER);
    assert_eq!(f.read(), before);
    f.apply(Some(false)).unwrap();
    assert!(!dir.exists());
    assert_eq!(f.read().text, original);
}

#[test]
fn refuse_unknown_data_and_oversized_path() {
    let f = Fixture::new();
    f.set(REG_SZ, "C:\\Personal");
    fs::create_dir_all(&f.app.dir).unwrap();
    let other = f.app.dir.join(ALIAS);
    fs::write(&other, b"foreign").unwrap();
    assert_eq!(f.apply(None).unwrap()["conflict"], true);
    for change in [true, false] {
        assert!(f.apply(Some(change)).is_err());
    }
    assert_eq!(fs::read(&other).unwrap(), b"foreign");
    assert_eq!(f.read().text, "C:\\Personal");
    fs::remove_file(&other).unwrap();
    f.set(REG_SZ, &"X".repeat(MAX_UNITS - 2));
    let original = f.read();
    assert!(f.apply(Some(true)).is_err());
    assert_eq!(f.read(), original);
    assert!(!other.exists());
    f.set(REG_SZ, "C:\\Personal");
    f.apply(Some(true)).unwrap();
    fs::write(&other, b"changed").unwrap();
    assert!(f.apply(Some(false)).is_err());
    assert_eq!(fs::read(&other).unwrap(), b"changed");
}

#[test]
fn external_directory_is_preserved_and_removed_entry_repaired() {
    let f = Fixture::new();
    fs::create_dir_all(&f.app.dir).unwrap();
    f.set(REG_EXPAND_SZ, f.app.dir.to_str().unwrap());
    f.apply(Some(true)).unwrap();
    f.apply(Some(false)).unwrap();
    assert!(f.app.dir.is_dir());
    assert_eq!(f.read().text, f.app.dir.to_str().unwrap());
    f.apply(Some(true)).unwrap();
    f.set(REG_EXPAND_SZ, "%SystemRoot%");
    assert_eq!(f.apply(None).unwrap()["stale"], true);
    f.apply(Some(true)).unwrap();
    f.apply(Some(false)).unwrap();
    assert_eq!(f.read().text, "%SystemRoot%");
    assert!(f.app.dir.is_dir());
    assert_eq!(normalized(r"%SystemRoot%\dir", false), r"%SYSTEMROOT%\DIR");
    assert_ne!(normalized(r"%SystemRoot%\dir", true), r"%SYSTEMROOT%\DIR");
}

#[test]
fn failed_repair_preserves_original_and_user_edits() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut f = Fixture::new();
    f.set(REG_SZ, r"C:\QA");
    f.apply(Some(true)).unwrap();
    let target = f.app.dir.join(CONFIG);
    let initial = fs::read(&target).unwrap();
    f.app.exe = f.root.path().join("Another.exe");
    fs::write(&f.app.exe, b"fixture").unwrap();
    f.set(REG_SZ, "D:\\New");
    let pinned = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&target)
        .unwrap();
    assert!(f.apply(Some(true)).is_err());
    assert_eq!(f.read().text, "D:\\New");
    assert_eq!(fs::read(&target).unwrap(), initial);
    drop(pinned);
    f.apply(Some(true)).unwrap();
    f.apply(Some(false)).unwrap();
    assert_eq!(f.read().text, "D:\\New");
}

#[test]
#[ignore = "requires a release EXE in FILESKIFF_COMMAND_TEST_EXE"]
fn real_command_works_with_a_versioned_path() {
    let exe = std::env::var_os("FILESKIFF_COMMAND_TEST_EXE")
        .expect("build FileSkiff and point FILESKIFF_COMMAND_TEST_EXE to the EXE");
    let mut f = Fixture::new();
    let root = f
        .root
        .path()
        .join(r"Quicker\action-data\56b2de4f-ccb7-41cb-954b-6ee2af471f9a")
        .join(env!("CARGO_PKG_VERSION"));
    fs::create_dir_all(&root).unwrap();
    f.app.exe = root.join("青屿文件管理器-正式 测试 #&.exe");
    assert!(crate::update::managed_path(&f.app.exe));
    fs::copy(exe, &f.app.exe).unwrap();
    f.apply(Some(true)).unwrap();
    let run = |input: &str| {
        Command::new(std::env::var_os("ComSpec").unwrap())
            .args(["/d", "/c", input])
            .current_dir(f.root.path())
            .env("PATH", f.read().text)
            .output()
            .unwrap()
    };
    let version = run("fileskiff --version");
    assert!(version.status.success(), "{:?}", version);
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("FileSkiff ", env!("CARGO_PKG_VERSION"))
    );
    let query = run("fileskiff --query 0");
    assert!(!query.status.success());
    assert!(serde_json::from_slice::<Value>(&query.stdout).unwrap()["error"].is_string());
    let description = run("fileskiff --quicker-fm describe");
    assert!(description.status.success(), "{:?}", description);
    let info: Value = serde_json::from_slice(&description.stdout).unwrap();
    assert_eq!(info["protocol"], "quicker.fileManager");
    assert_eq!(info["versions"], json!([1]));
    assert_eq!(info["id"], "io.github.shuimowang.fileskiff");
    assert_eq!(info["windowExecutables"], json!([f.app.exe]));
    assert_eq!(
        info["v1"]["operations"],
        json!(["openFolder", "reveal", "context"])
    );
    let cfg = f.app.dir.join(CONFIG);
    let content = fs::read_to_string(&cfg).unwrap();
    fs::write(
        &cfg,
        content.replace(
            f.app.exe.to_str().unwrap(),
            f.app.dir.join("FiLeSkIfF.exe").to_str().unwrap(),
        ),
    )
    .unwrap();
    assert!(!run("fileskiff --version").status.success());
    fs::write(&cfg, "bad").unwrap();
    assert!(!run("fileskiff --version").status.success());
    fs::write(&cfg, content).unwrap();
    f.apply(Some(false)).unwrap();
    assert!(!run("fileskiff --version").status.success());
}

#[test]
fn follows_only_newer_build_from_the_same_action_and_keeps_user_path() {
    let mut f = Fixture::new();
    let root = f
        .root
        .path()
        .join(r"Quicker\action-data\7e0455da-1d04-4f7b-b513-79524fe47956");
    fs::create_dir_all(&root).unwrap();
    let new_name = format!("青屿文件管理器-{}-1234ABCD.exe", env!("CARGO_PKG_VERSION"));
    let current = root.join(&new_name);
    let previous = root.join("青屿文件管理器-2.0.0-preview.14-DB3FB814.exe");
    let other = root.parent().unwrap().join("other").join(&new_name);
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    for path in [&current, &previous, &other] {
        fs::write(path, b"test").unwrap();
    }
    f.app.exe = current.clone();
    assert!(!f.app.follow_update(&f.name).unwrap());
    f.set(REG_EXPAND_SZ, r"%SystemRoot%\System32;C:\user scripts");
    f.app.exe = previous.clone();
    f.apply(Some(true)).unwrap();
    let enrolled = f.read();
    let installed = fs::read(f.app.dir.join(ALIAS)).unwrap();
    let old_helper = b"previous managed V2 forwarder";
    let config = f.app.dir.join(CONFIG);
    let old_config = fs::read_to_string(&config)
        .unwrap()
        .replace(&hash(&installed), &hash(old_helper));
    fs::write(&config, old_config).unwrap();
    fs::write(f.app.dir.join(ALIAS), old_helper).unwrap();
    fs::remove_file(&previous).unwrap();
    f.app.exe = other;
    assert!(!f.app.follow_update(&f.name).unwrap());
    assert_eq!(f.app.inspect().unwrap().target.unwrap(), previous);
    f.app.exe = current.clone();
    assert!(f.app.follow_update(&f.name).unwrap());
    assert!(!f.app.follow_update(&f.name).unwrap());
    assert_eq!(f.app.inspect().unwrap().target.unwrap(), current);
    assert_eq!(f.read(), enrolled);
    assert_eq!(fs::read(f.app.dir.join(ALIAS)).unwrap(), installed);
    f.app.exe = previous.clone();
    fs::write(&previous, b"old").unwrap();
    assert!(!f.app.follow_update(&f.name).unwrap());
    f.apply(Some(false)).unwrap();
    assert_eq!(f.read().text, r"%SystemRoot%\System32;C:\user scripts");
}

#[test]
fn never_readd_removed_path_or_override_a_standalone_install() {
    let mut f = Fixture::new();
    let root = f
        .root
        .path()
        .join(r"Quicker\action-data\7e0455da-1d04-4f7b-b513-79524fe47956");
    fs::create_dir_all(&root).unwrap();
    let current = root.join(format!(
        "青屿文件管理器-{}-D296F783.exe",
        env!("CARGO_PKG_VERSION")
    ));
    let previous = root.join("青屿文件管理器-2.0.0-preview.14-DB3FB814.exe");
    fs::write(&current, b"test").unwrap();
    fs::write(&previous, b"previous").unwrap();
    f.apply(Some(true)).unwrap();
    let initial = f.app.exe.clone();
    f.app.exe = current.clone();
    assert!(!f.app.follow_update(&f.name).unwrap());
    assert_eq!(f.app.inspect().unwrap().target.unwrap(), initial);
    f.app.exe = previous.clone();
    f.apply(Some(true)).unwrap();
    f.set(REG_SZ, r"C:\user edit");
    f.app.exe = current.clone();
    assert!(!f.app.follow_update(&f.name).unwrap());
    assert_eq!(f.read().text, r"C:\user edit");
    assert_eq!(f.app.inspect().unwrap().target.unwrap(), previous);
    f.apply(Some(false)).unwrap();
}
