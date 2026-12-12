//! FileSkiff LAN v1. The receiver owns a short-lived code; it must also
//! limit connection attempts, since each handshake permits one online guess.
//! Keep metadata and file data on the same authenticated stream.

use crate::i18n::t;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::AeadInPlace};
use hkdf::Hkdf;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub(super) const MAX_FRAME: usize = 256 * 1024;
// 128 Windows names of up to 255 UTF-16 units, plus sizes and JSON framing.
const MAX_OFFER: usize = 128 * 1024;
const SETUP_TIMEOUT: Duration = Duration::from_secs(6);
const CHECK_INTERVAL: Duration = Duration::from_millis(150);
const TAG_LEN: usize = 16;
const PREFACE: &[u8; 4] = b"FSK1";
const SENDER: &[u8] = b"FileSkiff LAN v1 sender";
const RECEIVER: &[u8] = b"FileSkiff LAN v1 receiver";

type Result<T> = std::result::Result<T, String>;

fn pairing_error() -> String {
    t(
        "配对失败，请核对接收码并确认接收窗口仍打开。",
        "Pairing failed. Check the code and make sure the receiver is still listening.",
    )
    .into()
}

fn io_error(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            t("等待对方响应超时。", "The other device timed out.")
        }
        _ => t(
            "传输连接已断开。",
            "The transfer connection was interrupted.",
        ),
    }
    .into()
}

fn size_error() -> String {
    t(
        "传输数据块超过大小限制。",
        "Transfer frame exceeds the size limit.",
    )
    .into()
}

// A socket timeout applies to a single read or write. A peer that sends a
// partial header must not restart the handshake/offer budget with each byte.
struct Timed<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
}

impl Timed<'_> {
    fn remaining(&self) -> io::Result<Duration> {
        let duration = self.deadline.saturating_duration_since(Instant::now());
        if duration.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(duration)
    }
}

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(buf)
    }
}

impl Write for Timed<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn timed<T>(
    stream: &TcpStream,
    deadline: Instant,
    f: impl FnOnce(&mut Timed<'_>) -> Result<T>,
) -> Result<T> {
    let read = stream.read_timeout().map_err(io_error)?;
    let write = stream.write_timeout().map_err(io_error)?;
    let mut io = Timed { stream, deadline };
    let result = f(&mut io);
    let restored_read = stream.set_read_timeout(read);
    let restored_write = stream.set_write_timeout(write);
    result
        .and_then(|value| {
            restored_read.map_err(io_error)?;
            restored_write.map_err(io_error)?;
            io.remaining().map_err(io_error)?;
            Ok(value)
        })
        .inspect_err(|_| {
            let _ = stream.shutdown(Shutdown::Both);
        })
}

// Sender and receiver have separate session keys, so each direction can
// start at sequence zero. TCP is ordered: an implicit counter also rejects
// duplicated, missing and out-of-order frames.
struct Direction {
    cipher: ChaCha20Poly1305,
    sequence: u64,
}

impl Direction {
    fn derive(kdf: &Hkdf<Sha256>, label: &[u8]) -> Self {
        let mut key = [0u8; 32];
        kdf.expand(label, &mut key)
            .expect("32 bytes fit HKDF-SHA256");
        Self {
            cipher: ChaCha20Poly1305::new(&key.into()),
            sequence: 0,
        }
    }

    fn next_nonce(&mut self) -> Result<Nonce> {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&self.sequence.to_be_bytes());
        self.sequence = self.sequence.checked_add(1).ok_or_else(|| {
            t(
                "传输连接已达到使用上限。",
                "Transfer sequence limit reached.",
            )
        })?;
        Ok(nonce.into())
    }

    // Wire format: 4-byte plaintext length, ciphertext, 16-byte AEAD tag.
    // Authenticate the header and cap it before allocating on input.
    fn seal(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        if data.len() > MAX_FRAME {
            return Err(size_error());
        }
        let header = (data.len() as u32).to_be_bytes();
        let mut frame = Vec::with_capacity(4 + data.len() + TAG_LEN);
        frame.extend_from_slice(&header);
        frame.extend_from_slice(data);
        let nonce = self.next_nonce()?;
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce, &header, &mut frame[4..])
            .map_err(|_| {
                t(
                    "无法加密传输数据。",
                    "Could not encrypt the transfer frame.",
                )
            })?;
        frame.extend_from_slice(&tag);
        Ok(frame)
    }

    fn read(&mut self, stream: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
        let mut header = [0; 4];
        stream.read_exact(&mut header).map_err(io_error)?;
        let size = u32::from_be_bytes(header) as usize;
        if size > limit {
            return Err(size_error());
        }
        let mut data = vec![0; size + TAG_LEN];
        stream.read_exact(&mut data).map_err(io_error)?;
        let nonce = self.next_nonce()?;
        self.cipher
            .decrypt_in_place(&nonce, &header, &mut data)
            .map_err(|_| {
                t(
                    "传输数据认证失败。",
                    "Transfer frame authentication failed.",
                )
            })?;
        Ok(data)
    }
}

pub(super) struct Channel {
    stream: TcpStream,
    tx: Direction,
    rx: Direction,
}

impl Channel {
    pub(super) fn send(&mut self, data: &[u8]) -> Result<()> {
        let frame = self.tx.seal(data)?;
        self.stream.write_all(&frame).map_err(|error| {
            let _ = self.stream.shutdown(Shutdown::Both);
            io_error(error)
        })
    }

    pub(super) fn recv(&mut self) -> Result<Vec<u8>> {
        self.rx.read(&mut self.stream, MAX_FRAME).inspect_err(|_| {
            let _ = self.stream.shutdown(Shutdown::Both);
        })
    }

    pub(super) fn send_offer(&mut self, data: &[u8]) -> Result<()> {
        if data.len() > MAX_OFFER {
            return Err(size_error());
        }
        timed(&self.stream, Instant::now() + SETUP_TIMEOUT, |stream| {
            stream.write_all(&self.tx.seal(data)?).map_err(io_error)
        })
    }

    pub(super) fn recv_offer(&mut self) -> Result<Vec<u8>> {
        timed(&self.stream, Instant::now() + SETUP_TIMEOUT, |stream| {
            self.rx.read(stream, MAX_OFFER)
        })
    }

    pub(super) fn wait_for_decision(
        &mut self,
        receiver: Receiver<bool>,
        timeout: Duration,
    ) -> Result<bool> {
        // No protocol bytes are valid between the manifest and our decision.
        // Nonblocking peek detects a cancelled sender without consuming a frame
        // or changing the read/write timeouts used during the actual transfer.
        self.stream.set_nonblocking(true).map_err(io_error)?;
        let result = self.wait_for_peer(receiver, Instant::now() + timeout);
        self.stream.set_nonblocking(false).map_err(io_error)?;
        result
    }

    fn wait_for_peer(&self, receiver: Receiver<bool>, deadline: Instant) -> Result<bool> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let answer = receiver.recv_timeout(CHECK_INTERVAL.min(remaining));
            match self.stream.peek(&mut [0]) {
                Ok(0) => return Err(io_error(io::ErrorKind::UnexpectedEof.into())),
                Ok(_) => {
                    return Err(t(
                        "对方在确认前发送了数据，已停止接收。",
                        "The sender sent data before confirmation. Transfer stopped.",
                    )
                    .into());
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(io_error(error)),
            }
            if Instant::now() >= deadline {
                return Err(t("接收确认超时。", "The receiver did not respond in time.").into());
            }
            match answer {
                Ok(value) => return Ok(value),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(t("已取消传输。", "Transfer cancelled.").into());
                }
            }
        }
    }
}

pub(super) fn connect(stream: TcpStream, code: &str) -> Result<Channel> {
    handshake(stream, code, true, Instant::now() + SETUP_TIMEOUT)
}

pub(super) fn accept(stream: TcpStream, code: &str, deadline: Instant) -> Result<Channel> {
    handshake(
        stream,
        code,
        false,
        deadline.min(Instant::now() + SETUP_TIMEOUT),
    )
}

fn handshake(stream: TcpStream, code: &str, sending: bool, deadline: Instant) -> Result<Channel> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(t(
            "请输入 6 位数字接收码。",
            "Enter the six-digit receive code.",
        )
        .into());
    }
    let (tx, rx) = timed(&stream, deadline, |socket| exchange(socket, code, sending))?;
    Ok(Channel { stream, tx, rx })
}

fn exchange(stream: &mut Timed<'_>, code: &str, sending: bool) -> Result<(Direction, Direction)> {
    let password = Password::new(code.as_bytes());
    let sender = Identity::new(SENDER);
    let receiver = Identity::new(RECEIVER);
    let (state, outbound) = if sending {
        Spake2::<Ed25519Group>::start_a(&password, &sender, &receiver)
    } else {
        Spake2::<Ed25519Group>::start_b(&password, &sender, &receiver)
    };
    let mut hello = [0u8; 4 + 33];
    hello[..4].copy_from_slice(PREFACE);
    hello[4..].copy_from_slice(&outbound);
    stream.write_all(&hello).map_err(io_error)?;
    stream.read_exact(&mut hello).map_err(io_error)?;
    if &hello[..4] != PREFACE {
        return Err(t(
            "对方的文件传输协议不兼容。",
            "Incompatible file transfer protocol.",
        )
        .into());
    }
    let shared = state.finish(&hello[4..]).map_err(|_| pairing_error())?;
    let keys = Hkdf::<Sha256>::new(Some(PREFACE), &shared);
    let (local, peer) = if sending {
        (SENDER, RECEIVER)
    } else {
        (RECEIVER, SENDER)
    };
    let mut tx = Direction::derive(&keys, local);
    let mut rx = Direction::derive(&keys, peer);

    // SPAKE2 can finish with mismatched codes. Both sides must authenticate
    // a fixed role-specific record before the caller can exchange a manifest.
    stream.write_all(&tx.seal(local)?).map_err(io_error)?;
    if rx.read(stream, peer.len()).map_err(|_| pairing_error())? != peer {
        return Err(pairing_error());
    }
    Ok((tx, rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, sync::mpsc, thread};

    fn sockets() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let receiver = listener.accept().unwrap().0;
        for socket in [&sender, &receiver] {
            let timeout = Some(Duration::from_secs(5));
            socket.set_read_timeout(timeout).unwrap();
            socket.set_write_timeout(timeout).unwrap();
        }
        (sender, receiver)
    }

    fn pair() -> (Channel, Channel) {
        let (a, b) = sockets();
        let worker =
            thread::spawn(move || accept(b, "003245", Instant::now() + SETUP_TIMEOUT).unwrap());
        let sender = connect(a, "003245").unwrap();
        (sender, worker.join().unwrap())
    }

    #[test]
    fn multiple_full_size_frames_and_empty_reply() {
        let (mut sender, mut receiver) = pair();
        let worker = thread::spawn(move || {
            for n in 1..=5 {
                assert_eq!(receiver.recv().unwrap(), vec![n; MAX_FRAME]);
                receiver.send(&[n]).unwrap();
            }
            receiver.send(&[]).unwrap();
        });
        assert!(sender.send(&vec![0; MAX_FRAME + 1]).is_err());
        for n in 1..=5 {
            sender.send(&vec![n; MAX_FRAME]).unwrap();
            assert_eq!(sender.recv().unwrap(), vec![n]);
        }
        assert!(sender.recv().unwrap().is_empty());
        worker.join().unwrap();
    }

    #[test]
    fn wrong_code_never_opens_the_channel() {
        let (a, b) = sockets();
        let worker =
            thread::spawn(move || accept(b, "003245", Instant::now() + SETUP_TIMEOUT).is_err());
        assert!(connect(a, "003246").is_err());
        assert!(worker.join().unwrap());
    }

    #[test]
    fn altered_ciphertext_and_duplicate_sequence_are_rejected() {
        let (mut sender, mut receiver) = pair();
        let mut frame = sender.tx.seal(b"sample").unwrap();
        frame[4] ^= 1;
        sender.stream.write_all(&frame).unwrap();
        assert!(receiver.recv().is_err());

        let (mut sender, mut receiver) = pair();
        let frame = sender.tx.seal(b"sample").unwrap();
        sender.stream.write_all(&frame).unwrap();
        assert_eq!(receiver.recv().unwrap(), b"sample");
        sender.stream.write_all(&frame).unwrap();
        assert!(receiver.recv().is_err());
    }

    #[test]
    fn untrusted_frame_size_is_bounded_before_allocation() {
        let (mut sender, mut receiver) = pair();
        sender.stream.write_all(&u32::MAX.to_be_bytes()).unwrap();
        assert!(receiver.recv().is_err());
    }

    #[test]
    fn split_handshake_cannot_extend_the_listen_deadline() {
        let (mut sender, receiver) = sockets();
        let worker = thread::spawn(move || {
            for _ in 0..20 {
                if sender.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(80));
            }
        });
        let started = Instant::now();
        assert!(accept(receiver, "003245", started + Duration::from_millis(260)).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        worker.join().unwrap();
    }

    #[test]
    fn offer_limit_applies_before_reading_the_body() {
        let (mut sender, mut receiver) = pair();
        assert!(sender.send_offer(&vec![42; MAX_OFFER + 1]).is_err());
        sender
            .stream
            .write_all(&((MAX_OFFER + 1) as u32).to_be_bytes())
            .unwrap();
        assert_eq!(receiver.recv_offer().unwrap_err(), size_error());
    }

    #[test]
    fn confirmation_preserves_socket_and_transfer_timeouts() {
        for accept in [false, true] {
            let (mut sender, mut receiver) = pair();
            sender.send_offer(b"offer").unwrap();
            assert_eq!(receiver.recv_offer().unwrap(), b"offer");
            let (tx, rx) = mpsc::channel();
            tx.send(accept).unwrap();
            assert_eq!(
                receiver.wait_for_decision(rx, SETUP_TIMEOUT).unwrap(),
                accept
            );
            let timeout = Some(Duration::from_secs(5));
            assert_eq!(receiver.stream.read_timeout().unwrap(), timeout);
            assert_eq!(receiver.stream.write_timeout().unwrap(), timeout);
            let worker = thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                sender.send(b"next").unwrap();
            });
            assert_eq!(receiver.recv().unwrap(), b"next");
            worker.join().unwrap();
        }
    }

    #[test]
    fn confirmation_stops_on_disconnect_early_data_and_timeout() {
        let (sender, mut receiver) = pair();
        let (_tx, rx) = mpsc::channel();
        drop(sender);
        let started = Instant::now();
        assert!(receiver.wait_for_decision(rx, SETUP_TIMEOUT).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));

        let (mut sender, mut receiver) = pair();
        let (_tx, rx) = mpsc::channel();
        sender.send(b"premature").unwrap();
        let started = Instant::now();
        assert!(receiver.wait_for_decision(rx, SETUP_TIMEOUT).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));

        let (_sender, mut receiver) = pair();
        let (_tx, rx) = mpsc::channel();
        assert!(
            receiver
                .wait_for_decision(rx, Duration::from_millis(50))
                .is_err()
        );
    }
}
