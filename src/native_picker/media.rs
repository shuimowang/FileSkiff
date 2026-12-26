//! The native player owns no URLs, system media controls or web renderer.
//! Each stream runs in its own disposable, job-bound decoder. Only status
//! packets and bounded raw BGRA frames travel back to the workspace.
use crate::{
    i18n::{self, t},
    previews::{
        media_mime,
        worker::{read_block, require_pipes, write_block},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::{Component, Path, Prefix},
    sync::mpsc,
    thread,
};

mod client;
mod engine;
mod player;
mod surface;
pub(super) use player::Player;
const HEADER: usize = 192 * 1024;
const STATUS_LIMIT: usize = 8192;
const COMMAND_LIMIT: usize = 256;
const RATES: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
const MAX_FRAME: usize = 1280 * 720 * 4;

#[derive(Serialize, Deserialize)]
struct Open {
    path: String,
    #[serde(default)]
    embedded: bool,
    video: bool,
    autoplay: bool,
    volume: f64,
    muted: bool,
}

pub(super) enum Source {
    File(String),
    Member(String, std::sync::Arc<Vec<u8>>),
}
impl Source {
    fn name(&self) -> &str {
        match self {
            Self::File(path) | Self::Member(path, _) => path,
        }
    }
}
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
enum Control {
    Playing(bool),
    Seek(u64),
    Volume(f64),
    Mute(bool),
    Rate(f64),
    Repeat(bool),
    Stop,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Status {
    position: u64,
    duration: u64,
    playing: bool,
    ended: bool,
    ready: bool,
    seekable: bool,
    rate: f64,
    repeat: bool,
    width: u32,
    height: u32,
    error: Option<String>,
}

pub(super) fn kind(path: &str) -> Option<bool> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    media_mime(&ext).map(|(_, video)| video)
}
fn local_drive(path: &Path) -> Option<u8> {
    if !path.is_absolute() {
        return None;
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return None;
    };
    if parts.next() != Some(Component::RootDir) || path.file_name().is_none() {
        return None;
    }
    parts.all(|p|matches!(p,Component::Normal(name) if !name.as_encoded_bytes().iter().any(|v| matches!(v,b':'|0)))).then_some(drive)
}

// Validate on the child. In particular, a mapped network drive, a junction
// and a not-yet-hydrated cloud file must not block the window or cause a fetch.
fn eligible(open: &Open) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
    };
    if kind(&open.path) != Some(open.video) || !(0.0..=1.0).contains(&open.volume) {
        return false;
    }
    let path = Path::new(&open.path);
    if open.embedded {
        // A member contributes a single display name for MIME lookup only.
        // No drive, URI or archive-relative path is ever opened for it.
        return path.file_name().and_then(|s| s.to_str()) == Some(&open.path)
            && crate::files::child_path(Path::new(""), &open.path).is_ok();
    }
    let Some(drive) = local_drive(path) else {
        return false;
    };
    let root = [drive as u16, 58, 92, 0];
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6) {
        return false;
    }
    let mut part = std::path::PathBuf::new();
    for step in path.components() {
        part.push(step);
        if !matches!(step, Component::Normal(_)) {
            continue;
        }
        let Ok(meta) = part.symlink_metadata() else {
            return false;
        };
        if (meta.file_attributes()
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_REPARSE_POINT))
            != 0
        {
            return false;
        }
        if part == path {
            return meta.is_file() && meta.len() > 0;
        }
    }
    false
}

fn valid_packet(status: &Status, length: usize) -> bool {
    (length == 0
        || (status.width > 0
            && status.height > 0
            && status.width <= 1280
            && status.height <= 1280
            && length == status.width as usize * status.height as usize * 4))
        && length <= MAX_FRAME
}
fn send_packet(out: &mut impl Write, state: &Status, bytes: &[u8]) -> io::Result<()> {
    if !valid_packet(state, bytes.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    write_block(out, &serde_json::to_vec(state)?, STATUS_LIMIT)?;
    write_block(out, bytes, MAX_FRAME)?;
    out.flush()
}
pub(crate) fn serve() -> io::Result<()> {
    require_pipes()?;
    let (lang, open): (String, Open) =
        serde_json::from_slice(&read_block(&mut io::stdin().lock(), HEADER)?)?;
    i18n::select(&lang);
    let mut out = io::stdout().lock();
    let result = if !eligible(&open) {
        Err(t(
            "仅支持已下载到本机的普通媒体文件。",
            "Select a local media file that is available offline.",
        )
        .to_owned())
    } else {
        let inline = if open.embedded {
            let bytes = read_block(
                &mut io::stdin().lock(),
                crate::archive::PREVIEW_LIMIT as usize,
            )?;
            if bytes.is_empty() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Some(bytes)
        } else {
            None
        };
        let (commands, rx) = mpsc::channel();
        thread::Builder::new()
            .name("media-input".into())
            .spawn(move || {
                let mut input = io::stdin().lock();
                while let Ok(bytes) = read_block(&mut input, COMMAND_LIMIT) {
                    let Ok(command) = serde_json::from_slice::<Control>(&bytes) else {
                        break;
                    };
                    if matches!(command,Control::Volume(v) if !(0.0..=1.0).contains(&v))
                        || matches!(command,Control::Rate(r) if !RATES.contains(&r))
                    {
                        break;
                    }
                    if commands.send(command).is_err() || matches!(command, Control::Stop) {
                        break;
                    }
                }
            })?;
        engine::run(open, inline, rx, |s, b| send_packet(&mut out, s, b).is_ok())
    };
    if let Err(error) = result {
        send_packet(
            &mut out,
            &Status {
                error: Some(error),
                ..Default::default()
            },
            &[],
        )?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::{MAX_FRAME, Path, Status, kind, local_drive, valid_packet};
    #[test]
    fn only_files_on_drive_paths_are_candidates() {
        for name in [
            r"\\host\share\song.wav",
            r"C:movie.mp4",
            r"\\.\C:\test.mp4",
            r"C:\work\..\test.mp4",
            r"C:\a.txt:clip.mp4",
            "https://x/y.mp4",
        ] {
            assert_eq!(local_drive(Path::new(name)), None);
        }
        assert_eq!(local_drive(Path::new(r"D:\有 空格\轻舟.MP4")), Some(b'D'));
        assert_eq!(kind("a.Mp4"), Some(true));
        assert_eq!(kind("b.FlAc"), Some(false));
        assert_eq!(kind("movie.mp4.exe"), None);
    }
    #[test]
    fn virtual_media_never_opens_a_path() {
        let mut request = super::Open {
            path: "音乐 01.wav".into(),
            embedded: true,
            video: false,
            autoplay: false,
            volume: 0.25,
            muted: true,
        };
        assert!(super::eligible(&request));
        for invalid in [
            r"C:\demo.wav",
            r"..\other.wav",
            "http://sample.wav",
            r"\\share\test.wav",
            "folder/test.wav",
            "CON.wav",
            "track.wav.exe",
            "video.mp4",
        ] {
            request.path = invalid.into();
            assert!(!super::eligible(&request), "{invalid}");
        }
    }
    #[test]
    fn bounds_and_pixel_counts_must_match() {
        let mut s = Status {
            width: 1280,
            height: 720,
            ..Default::default()
        };
        assert!(valid_packet(&s, MAX_FRAME));
        assert!(valid_packet(&s, 0));
        assert!(!valid_packet(&s, MAX_FRAME - 1));
        s.width = u32::MAX;
        assert!(!valid_packet(&s, 12));
    }
}
