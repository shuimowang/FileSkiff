//! Pipe I/O and the watchdog run outside GPUI. A reader can replace the
//! pending presentation but can never queue a backlog of decoded frames.
use super::{
    COMMAND_LIMIT, Control, HEADER, MAX_FRAME, Open, STATUS_LIMIT, Status, read_block,
    valid_packet, write_block,
};
use crate::{
    i18n::{self, t},
    previews::worker::Process,
};
use gpui::RenderImage;
use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

pub(super) struct Packet {
    pub state: Status,
    pub image: Option<Arc<RenderImage>>,
}

type Sender = async_channel::Sender<Packet>;

fn report(out: &Sender, msg: &'static str) {
    let _ = out.force_send(Packet {
        state: Status {
            error: Some(msg.into()),
            ..Status::default()
        },
        image: None,
    });
}

fn image(state: &Status, bytes: Vec<u8>) -> io::Result<Arc<RenderImage>> {
    if !valid_packet(state, bytes.len()) || bytes.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // GPUI consumes BGRA directly on Windows.
    let buf = image::RgbaImage::from_raw(state.width, state.height, bytes)
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(Arc::new(RenderImage::new([image::Frame::new(buf)])))
}

fn receive(
    mut stream: impl Read,
    out: &Sender,
    heartbeat: &AtomicBool,
    ready: &AtomicBool,
) -> io::Result<()> {
    let mut latest = None;
    loop {
        let state: Status = serde_json::from_slice(&read_block(&mut stream, STATUS_LIMIT)?)?;
        let bytes = read_block(&mut stream, MAX_FRAME)?;
        if !bytes.is_empty() {
            latest = Some(image(&state, bytes)?);
        }
        let error = state.error.is_some();
        heartbeat.store(true, Ordering::Release);
        if state.ready {
            ready.store(true, Ordering::Release);
        }
        if out
            .force_send(Packet {
                state,
                image: latest.clone(),
            })
            .is_err()
            || error
        {
            return Ok(());
        }
    }
}

pub(super) struct Client {
    commands: SyncSender<Control>,
    cancelled: Arc<AtomicBool>,
}
impl Client {
    pub fn start(
        open: Open,
        bytes: Option<Arc<Vec<u8>>>,
        delay: Duration,
    ) -> io::Result<(Self, async_channel::Receiver<Packet>)> {
        if open.embedded != bytes.is_some()
            || bytes
                .as_ref()
                .is_some_and(|b| b.is_empty() || b.len() > crate::archive::PREVIEW_LIMIT as usize)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (tx, rx) = async_channel::bounded(1);
        let (commands, input) = mpsc::sync_channel(32);
        let cancelled = Arc::new(AtomicBool::new(false));
        let closed = cancelled.clone();
        thread::Builder::new()
            .name("media-watch".into())
            .spawn(move || {
                // Navigation while a key is held must not create a player per row.
                let mut open = open;
                let start = Instant::now();
                while let Some(left) = delay.checked_sub(start.elapsed()) {
                    match input.recv_timeout(left) {
                        Ok(Control::Playing(on)) => open.autoplay = on,
                        Ok(Control::Volume(v)) => open.volume = v,
                        Ok(Control::Mute(m)) => open.muted = m,
                        Ok(Control::Seek(_) | Control::Rate(_) | Control::Repeat(_)) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        _ => return,
                    }
                }
                if closed.load(Ordering::Acquire) {
                    return;
                }
                if session(open, bytes, input, &tx, &closed).is_err()
                    && !closed.load(Ordering::Acquire)
                {
                    report(
                        &tx,
                        t(
                            "播放中断。可重试或使用高级预览。",
                            "Playback stopped. Retry or use advanced preview.",
                        ),
                    );
                }
            })?;
        Ok((
            Self {
                commands,
                cancelled,
            },
            rx,
        ))
    }
    pub fn send(&self, c: Control) -> bool {
        self.commands.try_send(c).is_ok()
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.commands.try_send(Control::Stop);
    }
}

fn session(
    open: Open,
    bytes: Option<Arc<Vec<u8>>>,
    input: mpsc::Receiver<Control>,
    out: &Sender,
    closed: &AtomicBool,
) -> io::Result<()> {
    let mut worker = Process::player()?;
    if closed.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut stdin = worker.child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let stream = worker
        .child
        .stdout
        .take()
        .ok_or(io::ErrorKind::BrokenPipe)?;
    let header = serde_json::to_vec(&(i18n::tag(), open))?;
    let heartbeat = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(false));
    let (tick, opened, tx) = (heartbeat.clone(), ready.clone(), out.clone());
    let reader = thread::Builder::new()
        .name("media-output".into())
        .spawn(move || receive(stream, &tx, &tick, &opened))?;
    // The job guard lives on this thread, never on a blocked pipe endpoint.
    let writer =
        thread::Builder::new()
            .name("media-control".into())
            .spawn(move || -> io::Result<()> {
                write_block(&mut stdin, &header, HEADER)?;
                if let Some(bytes) = bytes {
                    write_block(&mut stdin, &bytes, crate::archive::PREVIEW_LIMIT as usize)?;
                }
                stdin.flush()?;
                while let Ok(command) = input.recv() {
                    write_block(&mut stdin, &serde_json::to_vec(&command)?, COMMAND_LIMIT)?;
                    stdin.flush()?;
                    if matches!(command, Control::Stop) {
                        break;
                    }
                }
                Ok(())
            })?;
    let started = Instant::now();
    let mut last = started;
    loop {
        if closed.load(Ordering::Acquire) || out.is_closed() {
            // Give the system decoder a short chance to close its stream. If
            // the codec is stuck, dropping Process ends the whole job.
            use std::os::windows::io::AsRawHandle;
            // Media Foundation and the graphics driver release asynchronously.
            // Wait here only, never on the workspace thread.
            unsafe {
                windows_sys::Win32::System::Threading::WaitForSingleObject(
                    worker.child.as_raw_handle(),
                    600,
                );
            }
            return Ok(());
        }
        if reader.is_finished() {
            return reader
                .join()
                .unwrap_or_else(|_| Err(io::ErrorKind::BrokenPipe.into()));
        }
        if writer.is_finished() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if heartbeat.swap(false, Ordering::AcqRel) {
            last = Instant::now();
        }
        if last.elapsed() > Duration::from_secs(8)
            || (!ready.load(Ordering::Acquire) && started.elapsed() > Duration::from_secs(12))
        {
            drop(worker);
            let _ = reader.join();
            report(
                out,
                t(
                    "媒体响应超时，已停止解码。",
                    "Media stopped responding. Decoding was cancelled.",
                ),
            );
            return Ok(());
        }
        thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use super::super::send_packet;
    use super::{AtomicBool, Status, receive};
    #[test]
    fn mailbox_retains_only_latest_frame_and_current_status() {
        let mut data = vec![];
        let mut s = Status {
            width: 2,
            height: 2,
            ready: true,
            ..Default::default()
        };
        for n in 1..=9 {
            send_packet(&mut data, &s, &[n; 16]).unwrap();
        }
        s.position = 1234;
        send_packet(&mut data, &s, &[]).unwrap();
        let (tx, rx) = async_channel::bounded(1);
        let flag = AtomicBool::new(false);
        assert!(receive(&data[..], &tx, &flag, &flag).is_err());
        assert_eq!(rx.len(), 1);
        let result = rx.try_recv().unwrap();
        assert_eq!(result.state.position, 1234);
        assert_eq!(result.image.unwrap().as_bytes(0).unwrap(), &[9; 16]);
    }
}
