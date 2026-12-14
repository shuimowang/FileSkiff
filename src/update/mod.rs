//! User-initiated updates for the standalone Windows build.
mod http;
mod install;

use crate::{DesktopEvent, files, i18n::t};
use base64::Engine;
use install::Target;
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tao::event_loop::EventLoopProxy;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const QUICKER: &str =
    "https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461";
const MAX_EXE_BYTES: u64 = 128 * 1024 * 1024;

// External navigation is restricted to the project's own pages. Neither the
// WebView nor the release description supplies an arbitrary URL or command.
pub fn open_page(page: &str) -> Result<(), String> {
    let url = match page {
        "repository" => REPOSITORY,
        "releases" => RELEASES,
        "quicker" => QUICKER,
        _ => return Err(t("未知项目链接。", "Unknown project link.").into()),
    };
    files::shell_open(OsStr::new(url), None)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

struct Package {
    version: Version,
    path: String,
    bytes: u64,
    sha256: String,
}

fn latest(releases: Vec<Release>, current: &Version) -> Option<(Version, Release)> {
    releases
        .into_iter()
        .filter_map(|release| {
            if release.draft {
                return None;
            }
            let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
            if current.pre.is_empty() && (release.prerelease || !version.pre.is_empty()) {
                return None;
            }
            Some((version, release))
        })
        .max_by(|(a, _), (b, _)| a.cmp_precedence(b))
}

fn package(version: Version, release: Release) -> Option<Package> {
    let url = format!("{RELEASES}/download/{}/FileSkiff.exe", release.tag_name);
    let asset = release.assets.into_iter().find(|asset| {
        asset.name == "FileSkiff.exe"
            && asset.state == "uploaded"
            && asset.browser_download_url == url
    })?;
    let hash = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    if !(1..=MAX_EXE_BYTES).contains(&asset.size)
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(Package {
        version,
        path: url.strip_prefix("https://github.com")?.to_owned(),
        bytes: asset.size,
        sha256: hash.to_ascii_lowercase(),
    })
}

pub(crate) fn managed_path(path: &Path) -> bool {
    // Quicker pins a versioned executable and validates its hash on every run.
    // Both direct caches and version subfolders belong to Quicker.
    path.parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .skip(1)
        .any(|p| {
            p.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("action-data"))
                && p.parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name.eq_ignore_ascii_case("Quicker"))
        })
}

fn busy() -> String {
    t(
        "正在处理另一个更新请求。",
        "An update is already in progress.",
    )
    .into()
}

fn verify(package: &Package, received: u64, hasher: Sha256) -> Result<(), String> {
    if received != package.bytes || format!("{:x}", hasher.finalize()) != package.sha256 {
        return Err(t(
            "文件大小或 SHA-256 校验失败，更新已停止。",
            "Size or SHA-256 verification failed. Update stopped.",
        )
        .into());
    }
    Ok(())
}

pub struct Updater {
    target: Option<Target>,
    managed: bool,
    package: Mutex<Option<Package>>,
    cancelled: AtomicBool,
    staged: Mutex<Option<tempfile::NamedTempFile>>,
    events: EventLoopProxy<DesktopEvent>,
}

impl Updater {
    pub fn new(events: EventLoopProxy<DesktopEvent>) -> Self {
        let managed = std::env::current_exe().is_ok_and(|path| managed_path(&path));
        Self {
            target: if managed {
                None
            } else {
                Target::current().ok()
            },
            managed,
            package: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            staged: Mutex::new(None),
            events,
        }
    }

    pub fn about(&self) -> Value {
        // The taskbar launcher and the command alias may already point to a
        // later build while this process is still open.
        let executable = std::env::current_exe()
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned));
        let icon = base64::engine::general_purpose::STANDARD
            .encode(include_bytes!("../../assets/FileSkiff.ico"));
        json!({"version": CURRENT, "repository": REPOSITORY, "managed": self.managed,
               "executable": executable, "icon": format!("data:image/x-icon;base64,{icon}"),
               "preview": !env!("CARGO_PKG_VERSION_PRE").is_empty()})
    }

    pub fn check(&self) -> Result<Value, String> {
        let mut candidate = self.package.try_lock().map_err(|_| busy())?;
        *candidate = None;
        self.cancelled.store(false, Ordering::Release);
        let mut response = Vec::new();
        // /latest omits prereleases. FileSkiff publishes preview builds as well.
        http::get(
            "api.github.com",
            "/repos/shuimowang/FileSkiff/releases?per_page=100",
            8 * 1024 * 1024,
            |part| {
                response.extend_from_slice(part);
                Ok(())
            },
        )?;
        let releases: Vec<Release> = serde_json::from_slice(&response).map_err(|_| {
            t(
                "无法读取 GitHub 版本信息。",
                "Could not read the GitHub release list.",
            )
        })?;
        let current = Version::parse(CURRENT).expect("Cargo package version");
        let (version, release) = latest(releases, &current).ok_or_else(|| {
            t(
                "GitHub 暂无适用的发布版本。",
                "No matching releases are published on GitHub.",
            )
        })?;
        let newer = version.cmp_precedence(&current).is_gt();
        if newer && self.target.is_some() {
            *candidate = package(version.clone(), release);
        }
        Ok(
            json!({"latest":version.to_string(), "newer":newer, "bytes":candidate.as_ref().map(|p|p.bytes)}),
        )
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // Shutdown may occur while WinHTTP is waiting for the next chunk.
        // Discard the partial download now, or let a commit already underway finish.
        if let Ok(mut staged) = self.staged.lock() {
            staged.take();
        }
    }

    fn check_cancelled(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(t("已取消更新。", "Update cancelled.").into())
        } else {
            Ok(())
        }
    }

    pub fn install(&self, requested_version: &str) -> Result<Value, String> {
        let mut candidate = self.package.try_lock().map_err(|_| busy())?;
        let package = candidate
            .as_ref()
            .filter(|item| item.version.to_string() == requested_version)
            .ok_or_else(|| t("请重新检查更新。", "Check for updates again."))?;
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| t("请从发布页下载。", "Download from Releases."))?;
        {
            let mut staged = self.staged.lock().map_err(|_| busy())?;
            self.check_cancelled()?;
            *staged = Some(target.stage()?);
        }
        let mut received = 0;
        let mut hash = Sha256::new();
        let mut percent = 0;
        let downloaded = http::get("github.com", &package.path, package.bytes, |part| {
            let mut staged = self.staged.lock().map_err(|_| busy())?;
            self.check_cancelled()?;
            let file = staged.as_mut().ok_or_else(busy)?;
            file.write_all(part).map_err(
                |e| crate::i18n::fmt!("无法写入更新文件：{e}", "Failed to write update: {e}"; e),
            )?;
            hash.update(part);
            received += part.len() as u64;
            let next = received * 100 / package.bytes;
            if next > percent {
                percent = next;
                let _ = self
                    .events
                    .send_event(DesktopEvent::UpdateProgress(received, package.bytes));
            }
            Ok(())
        });
        let mut staged = self.staged.lock().map_err(|_| busy())?;
        let file = staged.take();
        self.check_cancelled()?;
        downloaded?;
        let file = file.ok_or_else(busy)?;
        verify(package, received, hash)?;
        file.as_file()
            .sync_all()
            .map_err(|e| crate::i18n::fmt!("无法保存更新：{e}", "Could not save update: {e}"; e))?;
        self.check_cancelled()?;
        target.commit(file)?;
        *candidate = None;
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.to_owned(),
            draft: false,
            prerelease: tag.contains('-'),
            assets: vec![Asset {
                name: "FileSkiff.exe".into(),
                state: "uploaded".into(),
                browser_download_url: format!("{RELEASES}/download/{tag}/FileSkiff.exe"),
                size: 3,
                digest: Some(format!("sha256:{:x}", Sha256::digest(b"abc"))),
            }],
        }
    }

    #[test]
    fn release_order_respects_channels_and_numeric_prereleases() {
        let versions = || {
            let mut draft = release("v3.0.0");
            draft.draft = true;
            vec![
                release("v2.0.0-preview.9"),
                release("v2.0.0-preview.11"),
                draft,
                release("v1.9.9"),
                release("nightly"),
            ]
        };
        let preview = Version::parse("2.0.0-preview.10").unwrap();
        let stable = Version::parse("1.9.8").unwrap();
        assert_eq!(
            latest(versions(), &preview).unwrap().0.to_string(),
            "2.0.0-preview.11"
        );
        assert_eq!(latest(versions(), &stable).unwrap().0.to_string(), "1.9.9");
        let mut releases = versions();
        releases.push(release("v2.0.0"));
        assert_eq!(latest(releases, &preview).unwrap().0.to_string(), "2.0.0");
    }

    #[test]
    fn reject_bad_asset_origin_digest_and_truncated_download() {
        let v = Version::parse("2.0.0").unwrap();
        let mut bad = release("v2.0.0");
        bad.assets[0].browser_download_url = "https://example.org/FileSkiff.exe".into();
        assert!(package(v.clone(), bad).is_none());
        let mut no_digest = release("v2.0.0");
        no_digest.assets[0].digest = None;
        assert!(package(v.clone(), no_digest).is_none());
        let good = package(v, release("v2.0.0")).unwrap();
        assert!(verify(&good, 3, Sha256::new_with_prefix(b"abc")).is_ok());
        assert!(verify(&good, 2, Sha256::new_with_prefix(b"ab")).is_err());
        assert!(verify(&good, 3, Sha256::new_with_prefix(b"abd")).is_err());
    }

    #[test]
    fn quicker_cache_is_managed_separately() {
        assert!(managed_path(Path::new(
            r"D:\Data\Quicker\action-data\123\青屿文件管理器.exe"
        )));
        assert!(managed_path(Path::new(
            r"D:\Quicker\action-data\345\2.0.0-preview.14\FileSkiff.exe"
        )));
        assert!(!managed_path(Path::new(
            r"D:\NotQuicker\action-data\345\FileSkiff.exe"
        )));
        assert!(!managed_path(Path::new(r"D:\Downloads\FileSkiff.exe")));
    }
}
