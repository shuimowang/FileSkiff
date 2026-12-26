//! Windows playback lives entirely in the disposable media worker. The WinRT
//! event threads only set bits. A single MTA thread owns playback, D3D readback
//! and the output pipe; if the reader falls behind we skip stale video frames.
use super::{Control, Open, Status, surface::Surface};
use crate::i18n::t;
use std::{
    path::{Component, Path, Prefix},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        Core::MediaSource,
        Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs},
    },
    Storage::{
        StorageFile,
        Streams::{DataWriter, IRandomAccessStream, InMemoryRandomAccessStream},
    },
    Win32::{
        Foundation::E_FAIL,
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
    core::{HSTRING, IInspectable, Interface, Result as WinResult},
};

const OPENED: u8 = 1;
const ENDED: u8 = 2;
const FAILED: u8 = 4;
const FRAME: u8 = 8;
const SOUGHT: u8 = 16;
const FRAME_TIME: Duration = Duration::from_nanos(41_666_667);
const HEARTBEAT: Duration = Duration::from_millis(150);

struct Apartment;
impl Apartment {
    fn new() -> WinResult<Self> {
        // SAFETY: this process uses a dedicated playback thread. Only a
        // successful RoInitialize creates the matching uninitialization guard.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

fn video_size(w: u32, h: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let scale = 1.0f64
        .min(1280. / w.max(h) as f64)
        .min((921_600. / (w as f64 * h as f64)).sqrt());
    let even = |n: u32| ((n as f64 * scale) as u32 & !1).max(2);
    Some((even(w), even(h)))
}
fn milliseconds(span: TimeSpan) -> u64 {
    span.Duration.max(0) as u64 / 10_000
}
fn seek_time(ms: u64, duration: u64) -> TimeSpan {
    TimeSpan {
        Duration: (ms.min(duration).min(i64::MAX as u64 / 10_000) * 10_000) as i64,
    }
}
fn volume(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}

type Signal = TypedEventHandler<MediaPlayer, IInspectable>;
fn signal(events: &Arc<AtomicU8>, flag: u8) -> Signal {
    let events = events.clone();
    Signal::new(move |_, _| {
        events.fetch_or(flag, Ordering::Relaxed);
        Ok(())
    })
}

struct Playback {
    player: MediaPlayer,
    source: MediaSource,
    stream: IRandomAccessStream,
    events: Arc<AtomicU8>,
}
impl Drop for Playback {
    fn drop(&mut self) {
        // No callback captures any of these objects. Closing the player
        // releases its handlers before the stream is closed.
        let _ = self.player.Pause();
        let _ = self.player.Close();
        let _ = self.source.Close();
        let _ = self.stream.Close();
    }
}
impl Playback {
    fn new(open: &Open, mime: &str, inline: Option<Vec<u8>>) -> WinResult<Self> {
        // Resolve the selected file once. Never use a URI, an executable
        // handler or a playback list as a media source.
        let stream: IRandomAccessStream = if let Some(bytes) = inline {
            let memory = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&memory.GetOutputStreamAt(0)?)?;
            for block in bytes.chunks(256 * 1024) {
                writer.WriteBytes(block)?;
                if writer.StoreAsync()?.join()? as usize != block.len() {
                    return Err(E_FAIL.into());
                }
            }
            writer.DetachStream()?;
            memory.Seek(0)?;
            memory.cast()?
        } else {
            let file =
                StorageFile::GetFileFromPathAsync(&HSTRING::from(open.path.as_str()))?.join()?;
            file.OpenReadAsync()?.join()?.cast()?
        };
        let source = MediaSource::CreateFromStream(&stream, &HSTRING::from(mime))?;
        let me = Self {
            player: MediaPlayer::new()?,
            source,
            stream,
            events: Arc::new(AtomicU8::new(0)),
        };
        let p = &me.player;
        p.SetAutoPlay(false)?;
        p.SetIsMuted(open.muted)?;
        p.SetVolume(volume(open.volume))?;
        // In an unpackaged desktop process the transport controls can be
        // absent. Never claim the user's global play/pause keys.
        if let Ok(manager) = p.CommandManager() {
            manager.SetIsEnabled(false)?;
        }
        if let Ok(controls) = p.SystemMediaTransportControls() {
            let _ = controls.SetIsEnabled(false);
        }
        p.MediaOpened(&signal(&me.events, OPENED))?;
        p.MediaEnded(&signal(&me.events, ENDED))?;
        let events = me.events.clone();
        p.MediaFailed(
            &TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, _| {
                events.fetch_or(FAILED, Ordering::Relaxed);
                Ok(())
            }),
        )?;
        if open.video {
            p.SetIsVideoFrameServerEnabled(true)?;
            p.VideoFrameAvailable(&signal(&me.events, FRAME))?;
            p.SeekCompleted(&signal(&me.events, SOUGHT))?;
        }
        p.SetSource(&me.source)?;
        Ok(me)
    }

    fn pump(
        &self,
        open: &Open,
        commands: Receiver<Control>,
        mut send: impl FnMut(&Status, &[u8]) -> bool,
    ) -> WinResult<()> {
        let player = &self.player;
        let session = player.PlaybackSession()?;
        let mut status = Status {
            rate: 1.0,
            ..Default::default()
        };
        let start = Instant::now();
        let mut next_message = start;
        let mut next_frame = start;
        let mut target_play = open.autoplay.then_some(true);
        let mut target_rate = None;
        let mut target_repeat = None;
        let mut seek = None;
        let mut want_frame = false;
        let mut surface = None;
        let mut next_command = None;
        let mut poster_deadline = None;
        let mut first_frame_deadline = None;
        loop {
            let now = Instant::now();
            let event = self.events.swap(0, Ordering::Relaxed);
            if event & FAILED != 0 || (!status.ready && start.elapsed() > Duration::from_secs(8)) {
                return Err(E_FAIL.into());
            }
            let mut changed = false;
            if !status.ready && event & OPENED != 0 {
                status.ready = true;
                changed = true;
                if open.video {
                    poster_deadline = Some(now + Duration::from_millis(250));
                    first_frame_deadline = Some(now + Duration::from_secs(4));
                }
            }
            if event & ENDED != 0 && !status.repeat {
                status.ended = true;
                status.playing = false;
                changed = true;
            }
            if event & SOUGHT != 0 && open.video {
                poster_deadline = Some(now + Duration::from_millis(250));
            }
            want_frame |= event & FRAME != 0;

            // Coalesce rapid slider changes. This also drains a pending Stop
            // before starting audio when opening a large file took some time.
            loop {
                let cmd = match next_command.take() {
                    Some(c) => c,
                    None => match commands.try_recv() {
                        Ok(c) => c,
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
                    },
                };
                match cmd {
                    Control::Playing(value) => target_play = Some(value),
                    Control::Seek(ms) => seek = Some(ms),
                    Control::Mute(muted) => player.SetIsMuted(muted)?,
                    Control::Volume(v) => player.SetVolume(volume(v))?,
                    Control::Rate(rate) => {
                        if super::RATES.contains(&rate) {
                            target_rate = Some(rate);
                        }
                    }
                    Control::Repeat(repeat) => target_repeat = Some(repeat),
                    Control::Stop => return Ok(()),
                }
                changed = true;
            }

            let mut frame = Vec::new();
            if status.ready {
                status.duration = milliseconds(session.NaturalDuration()?);
                status.seekable = status.duration > 0 && session.CanSeek()?;
                if let Some(repeat) = target_repeat.take() {
                    let _ = player.SetIsLoopingEnabled(repeat);
                }
                let repeat = player.IsLoopingEnabled().unwrap_or(status.repeat);
                changed |= repeat != status.repeat;
                status.repeat = repeat;
                if status.ended && target_play == Some(true) && seek.is_none() {
                    seek = Some(0);
                }
                if let Some(ms) = seek.take().filter(|_| status.seekable) {
                    status.ended = false;
                    session.SetPosition(seek_time(ms, status.duration))?;
                }
                if let Some(play) = target_play.take() {
                    if play {
                        status.ended = false;
                        player.Play()?;
                    } else {
                        // A Play can still be buffering. Do not ignore a
                        // subsequent Pause just because audio has yet to start.
                        player.Pause()?;
                    }
                }
                // A codec may reject a rate. The controls must reflect the
                // actual session without interrupting the running preview.
                if let Some(rate) = target_rate.take() {
                    let _ = session.SetPlaybackRate(rate);
                }
                if let Ok(rate) = session.PlaybackRate()
                    && rate.is_finite()
                    && rate > 0.
                {
                    changed |= status.rate != rate;
                    status.rate = rate;
                }
                let playing =
                    !status.ended && session.PlaybackState()? == MediaPlaybackState::Playing;
                changed |= playing != status.playing;
                status.playing = playing;
                status.position = if status.ended {
                    status.duration
                } else {
                    milliseconds(session.Position()?)
                };
                if open.video {
                    // Some decoders defer frame zero while autoplay is off.
                    // Stepping requests a silent frame, never a brief Play.
                    if poster_deadline.is_some_and(|deadline| deadline <= now) && !want_frame {
                        if !playing && !status.ended {
                            let _ = player.StepForwardOneFrame();
                        }
                        poster_deadline = None;
                    }
                    if want_frame
                        && now >= next_frame
                        && let Some((w, h)) =
                            video_size(session.NaturalVideoWidth()?, session.NaturalVideoHeight()?)
                    {
                        if (status.width, status.height) != (w, h) {
                            surface = Some(Surface::new(w, h)?);
                            status.width = w;
                            status.height = h;
                        }
                        if let Some(target) = &mut surface {
                            frame = target.read(player)?;
                            first_frame_deadline = None;
                            poster_deadline = None;
                        }
                        want_frame = false;
                        next_frame = now + FRAME_TIME;
                    }
                    if first_frame_deadline.is_some_and(|deadline| deadline <= now) {
                        return Err(E_FAIL.into());
                    }
                }
            }
            if changed || !frame.is_empty() || now >= next_message {
                if !send(&status, &frame) {
                    return Ok(());
                }
                next_message = now + HEARTBEAT;
            }
            let mut wait = next_message.saturating_duration_since(Instant::now());
            if !status.ready
                || (open.video && (status.playing || want_frame || poster_deadline.is_some()))
            {
                let until_frame = next_frame.saturating_duration_since(Instant::now());
                wait = wait.min(if until_frame.is_zero() {
                    Duration::from_millis(10)
                } else {
                    until_frame
                });
            }
            match commands.recv_timeout(wait) {
                Ok(Control::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(cmd) => next_command = Some(cmd),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

pub(super) fn run(
    open: Open,
    inline: Option<Vec<u8>>,
    commands: Receiver<Control>,
    send: impl FnMut(&Status, &[u8]) -> bool,
) -> Result<(), String> {
    let failure = || {
        t(
            "当前系统的预览播放器无法解码此文件。",
            "The preview player cannot decode this file.",
        )
        .to_string()
    };
    let path = Path::new(&open.path);
    let drive = matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_)));
    if open.embedded != inline.is_some() || (!open.embedded && (!path.is_absolute() || !drive)) {
        return Err(failure());
    }
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (mime, _) = crate::previews::media_mime(&extension)
        .filter(|(_, video)| *video == open.video)
        .ok_or_else(failure)?;
    let _apartment = Apartment::new().map_err(|_| failure())?;
    Playback::new(&open, mime, inline)
        .and_then(|p| p.pump(&open, commands, send))
        .map_err(|error| {
            eprintln!("MediaPlayer HRESULT {:#010x}", error.code().0 as u32);
            failure()
        })
}

#[cfg(test)]
mod tests {
    use super::{milliseconds, seek_time, video_size, volume};
    #[test]
    fn surface_limits_include_portrait_and_square_frames() {
        assert_eq!(video_size(3840, 2160), Some((1280, 720)));
        assert_eq!(video_size(1080, 1920), Some((720, 1280)));
        assert_eq!(video_size(640, 360), Some((640, 360)));
        assert_eq!(video_size(0, 320), None);
        for (w, h) in [(1920, 1920), (u32::MAX, u32::MAX), (1, 17), (4000, 3011)] {
            let (a, b) = video_size(w, h).unwrap();
            assert!(a.max(b) <= 1280 && a.min(b) >= 2 && a * b <= 921_600);
            assert_eq!((a | b) & 1, 0);
        }
    }
    #[test]
    fn hostile_and_out_of_range_controls_are_bounded() {
        assert_eq!(milliseconds(seek_time(u64::MAX, 12_345)), 12_345);
        assert!(seek_time(u64::MAX, u64::MAX).Duration > 0);
        assert_eq!(volume(f64::NAN), 0.);
        assert_eq!(volume(-1.), 0.);
        assert_eq!(volume(2.), 1.);
    }
}
