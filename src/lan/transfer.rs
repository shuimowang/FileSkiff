use super::{
    Job, LISTEN_TIMEOUT, MAX_FILES, OFFER_TIMEOUT, Progress, Result, channel, device_name,
    discovery, expires,
};
use crate::{files, i18n::t};
use channel::{Channel, MAX_FRAME};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetDriveTypeW,
};
use windows::core::PCWSTR;

const SOCKET_TIMEOUT: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_ATTEMPTS: u32 = 5;

pub(super) enum Task {
    Receive(Server),
    Send {
        sources: crate::shelf::Guard,
        paths: Vec<String>,
        address: SocketAddrV4,
        code: String,
    },
}

impl Task {
    pub(super) fn run(self, job: &Job) -> Result<()> {
        match self {
            Self::Send {
                sources,
                paths,
                address,
                code,
            } => send(job, paths, address, &code, sources),
            Self::Receive(server) => server.receive(job),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileInfo {
    name: String,
    size: u64,
}

impl FileInfo {
    fn progress(&self) -> Progress {
        Progress {
            name: self.name.clone(),
            size: self.size,
            ..Default::default()
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Message {
    Offer { name: String, files: Vec<FileInfo> },
    Accept,
    Reject,
    Saved { index: usize, name: String },
}

fn protocol_error() -> String {
    t(
        "对方发送的文件信息无效。",
        "Invalid transfer data from the other device.",
    )
    .into()
}

fn send_message(channel: &mut Channel, msg: &Message) -> Result<()> {
    let bytes = serde_json::to_vec(msg).map_err(|_| protocol_error())?;
    if matches!(msg, Message::Offer { .. }) {
        channel.send_offer(&bytes)
    } else {
        channel.send(&bytes)
    }
}

fn read_message(channel: &mut Channel) -> Result<Message> {
    serde_json::from_slice(&channel.recv()?).map_err(|_| protocol_error())
}

fn socket_error(error: io::Error) -> String {
    crate::i18n::fmt!("局域网连接失败：{error}", "LAN connection failed: {error}"; error)
}

fn prepare_socket(job: &Job, stream: &TcpStream) -> Result<()> {
    stream.set_nonblocking(false).map_err(socket_error)?;
    stream.set_nodelay(true).map_err(socket_error)?;
    stream
        .set_read_timeout(Some(HANDSHAKE_TIMEOUT))
        .map_err(socket_error)?;
    stream
        .set_write_timeout(Some(HANDSHAKE_TIMEOUT))
        .map_err(socket_error)?;
    job.attach(stream)
}

fn set_timeout(job: &Job, read: Duration) -> Result<()> {
    let state = job.lock();
    let socket = state.socket.as_ref().ok_or_else(super::stopped)?;
    socket.set_read_timeout(Some(read)).map_err(socket_error)?;
    socket
        .set_write_timeout(Some(SOCKET_TIMEOUT))
        .map_err(socket_error)
}

pub(super) fn local_path(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, 58, 92, 0];
    // Inspect each component from the drive down, before following any link.
    if parts.next() != Some(Component::RootDir)
        || !matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6)
    {
        return false;
    }
    let mut current = PathBuf::from(prefix.as_os_str());
    current.push(r"\");
    for part in parts {
        let Component::Normal(segment) = part else {
            return false;
        };
        if !segment.to_str().is_some_and(safe_name) {
            return false;
        }
        current.push(segment);
        if !fs::symlink_metadata(&current)
            .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
        {
            return false;
        }
    }
    true
}

fn safe_name(name: &str) -> bool {
    !matches!(
        name.split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase()
            .as_str(),
        "COM0" | "LPT0"
    ) && !name
        .chars()
        .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && files::child_path(Path::new(""), name).is_ok()
}

fn valid_offer(files: &[FileInfo]) -> Result<u64> {
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(protocol_error());
    }
    let mut total = 0u64;
    for file in files {
        if !safe_name(&file.name) {
            return Err(protocol_error());
        }
        total = total
            .checked_add(file.size)
            .filter(|&n| n <= (1u64 << 53) - 1)
            .ok_or_else(protocol_error)?;
    }
    Ok(total)
}

fn sources(paths: Vec<String>, job: &Job) -> Result<(Vec<FileInfo>, Vec<File>)> {
    let mut files = Vec::new();
    let mut opened = Vec::new();
    let mut seen = HashSet::new();
    for raw in paths {
        job.check()?;
        let path = Path::new(&raw);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(protocol_error)?;
        if !local_path(path) || !safe_name(name) || !seen.insert(raw.to_lowercase()) {
            return Err(t("请选择不同的本地普通文件。", "Choose distinct local files.").into());
        }
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .map_err(|e| {
                crate::i18n::fmt!("无法读取“{name}”：{e}", "Could not read “{name}”: {e}"; name, e)
            })?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(t(
                "仅支持普通文件，文件夹请先压缩。",
                "Only regular files are supported. Archive folders first.",
            )
            .into());
        }
        files.push(FileInfo {
            name: name.to_owned(),
            size: meta.len(),
        });
        opened.push(file);
    }
    valid_offer(&files)?;
    Ok((files, opened))
}

fn send(
    job: &Job,
    paths: Vec<String>,
    address: SocketAddrV4,
    code: &str,
    guard: crate::shelf::Guard,
) -> Result<()> {
    let (files, mut opened) = sources(paths, job)?;
    // The read-only handles above now deny writes and replacement. Release
    // the shelf handles before waiting for a connection or user confirmation.
    drop(guard);
    job.lock().view.files = files.iter().map(FileInfo::progress).collect();
    job.check()?;
    let stream =
        TcpStream::connect_timeout(&address.into(), Duration::from_secs(3)).map_err(|_| {
            t(
                "无法连接。请检查地址、接收状态和局域网防火墙。",
                "Cannot connect. Check the address, receiver and LAN firewall.",
            )
        })?;
    prepare_socket(job, &stream)?;
    let mut channel = channel::connect(stream, code)?;
    set_timeout(job, OFFER_TIMEOUT + Duration::from_secs(10))?;
    send_message(
        &mut channel,
        &Message::Offer {
            name: device_name(),
            files,
        },
    )?;
    {
        let mut state = job.lock();
        state.view.phase = "awaiting";
        state.view.expires_at = expires(OFFER_TIMEOUT);
    }
    match read_message(&mut channel)? {
        Message::Accept => {}
        Message::Reject => {
            return Err(t(
                "对方拒绝了接收请求。",
                "The recipient declined the transfer.",
            )
            .into());
        }
        _ => return Err(protocol_error()),
    }
    set_timeout(job, SOCKET_TIMEOUT)?;
    {
        let mut state = job.lock();
        state.view.phase = "transferring";
        state.view.expires_at = 0;
    }
    let mut buffer = vec![0u8; MAX_FRAME];
    for (index, file) in opened.iter_mut().enumerate() {
        let mut hash = Sha256::new();
        let size = job.lock().view.files[index].size;
        let mut done = 0u64;
        while done < size {
            job.check()?;
            let n = (size - done).min(MAX_FRAME as u64) as usize;
            file.read_exact(&mut buffer[..n])
                .map_err(|e| e.to_string())?;
            hash.update(&buffer[..n]);
            channel.send(&buffer[..n])?;
            done += n as u64;
            job.lock().view.files[index].done = done;
        }
        channel.send(&hash.finalize())?;
        // Only a receiver-side commit, never a completed write, counts as saved.
        let receipt = read_message(&mut channel).map_err(|_| {
            t(
                "未收到保存回执，请先在接收端核对。",
                "No save receipt. Check the receiver before retrying.",
            )
        })?;
        match receipt {
            Message::Saved {
                index: saved_index,
                name,
            } if saved_index == index && safe_name(&name) => {
                let mut state = job.lock();
                let entry = &mut state.view.files[index];
                entry.saved = true;
                entry.saved_name = name;
            }
            _ => return Err(protocol_error()),
        }
    }
    Ok(())
}

pub(super) struct Server {
    pub(super) code: String,
    pub(super) folder: PathBuf,
    directory: File,
    listeners: Vec<TcpListener>,
    beacon: Option<discovery::Beacon>,
    deadline: Instant,
}

impl Server {
    pub(super) fn listen(folder: &Path) -> Result<Self> {
        Self::bind(folder, discovery::ips(), true)
    }

    fn bind(folder: &Path, ips: Vec<Ipv4Addr>, announce: bool) -> Result<Self> {
        if !local_path(folder) || !folder.is_dir() {
            return Err(t(
                "请选择有效的本机接收目录。",
                "Choose an existing local destination folder.",
            )
            .into());
        }
        let folder = fs::canonicalize(folder).map_err(|e| e.to_string())?;
        if !local_path(Path::new(&crate::clean_path(&folder))) {
            return Err(t(
                "接收目录必须位于本机磁盘。",
                "Choose a folder on a local drive.",
            )
            .into());
        }
        // Keep the same directory pinned from issuing the code to the final receipt.
        let directory = OpenOptions::new()
            .access_mode((FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY).0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(&folder)
            .map_err(|e| e.to_string())?;
        let mut listeners = Vec::new();
        let mut bound_ips = Vec::new();
        let mut port = 0;
        for ip in ips {
            let Ok(socket) = TcpListener::bind((ip, port)) else {
                continue;
            };
            socket.set_nonblocking(true).map_err(socket_error)?;
            port = socket.local_addr().map_err(socket_error)?.port();
            listeners.push(socket);
            bound_ips.push(ip);
        }
        if listeners.is_empty() {
            return Err(t(
                "没有可用的局域网地址，请连接 Wi-Fi 或以太网。",
                "No LAN address available. Connect to Wi-Fi or Ethernet.",
            )
            .into());
        }
        let beacon = if announce {
            discovery::Beacon::new(port, &device_name(), &bound_ips)
        } else {
            None
        };
        let random = getrandom::u32()
            .map_err(|_| t("无法生成接收码。", "Cannot generate a receive code."))?;
        let code = format!("{:06}", u64::from(random) * 1_000_000 >> 32);
        Ok(Self {
            code,
            folder,
            directory,
            listeners,
            beacon,
            deadline: Instant::now() + LISTEN_TIMEOUT,
        })
    }

    pub(super) fn addresses(&self) -> Vec<String> {
        self.listeners
            .iter()
            .filter_map(|socket| socket.local_addr().ok().map(|a| a.to_string()))
            .collect()
    }

    fn connect(&self, job: &Job) -> Result<(Channel, String)> {
        let mut attempts = 0;
        while Instant::now() < self.deadline {
            job.check()?;
            if let Some(beacon) = &self.beacon {
                beacon.poll();
            }
            for listener in &self.listeners {
                let (stream, addr) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(e) => return Err(socket_error(e)),
                };
                if !matches!(addr.ip(),std::net::IpAddr::V4(a) if a.is_private()||a.is_loopback()) {
                    continue;
                }
                prepare_socket(job, &stream)?;
                match channel::accept(stream, &self.code, self.deadline) {
                    Ok(channel) if Instant::now() < self.deadline => {
                        return Ok((channel, addr.ip().to_string()));
                    }
                    _ => {
                        job.lock().socket.take();
                        attempts += 1;
                        if attempts >= MAX_ATTEMPTS {
                            return Err(t(
                                "配对尝试过多，请重新开启接收。",
                                "Too many unsuccessful pairing attempts. Start receiving again.",
                            )
                            .into());
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(60));
        }
        Err(t(
            "接收码已过期，请重新开启接收。",
            "Receive code expired. Start receiving again.",
        )
        .into())
    }

    fn receive(mut self, job: &Job) -> Result<()> {
        let (mut channel, ip) = self.connect(job)?;
        self.listeners.clear();
        self.beacon.take();
        {
            let mut state = job.lock();
            state.view.code.clear();
            state.view.addresses.clear();
        }
        let Message::Offer { name, files } =
            serde_json::from_slice(&channel.recv_offer()?).map_err(|_| protocol_error())?
        else {
            return Err(protocol_error());
        };
        let total = valid_offer(&files)?;
        if name.is_empty()
            || name.len() > 128
            || name.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(protocol_error());
        }
        let peer = format!("{name} · {ip}");
        set_timeout(job, SOCKET_TIMEOUT)?;
        if !job.confirm(
            &mut channel,
            peer,
            files.iter().map(FileInfo::progress).collect(),
        )? {
            let _ = send_message(&mut channel, &Message::Reject);
            return Err(t("已拒绝接收。", "Transfer declined.").into());
        }
        job.check()?;
        let root = &self.folder;
        let meta = self.directory.metadata().map_err(|e| e.to_string())?;
        if !meta.is_dir()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || fs::canonicalize(root).ok().as_ref() != Some(root)
        {
            return Err(t("接收目录已变更。", "The destination folder changed.").into());
        }
        if files::drive_space(&crate::clean_path(root))?.available < total {
            return Err(t(
                "接收磁盘空间不足。",
                "Not enough free space on the receiving drive.",
            )
            .into());
        }
        {
            let mut state = job.lock();
            state.view.phase = "transferring";
            state.view.expires_at = 0;
        }
        send_message(&mut channel, &Message::Accept)?;
        for (index, file) in files.iter().enumerate() {
            let saved = receive_file(&mut channel, job, index, file, root)?;
            {
                let mut state = job.lock();
                let entry = &mut state.view.files[index];
                entry.saved = true;
                entry.saved_name = saved.clone();
            }
            send_message(&mut channel, &Message::Saved { index, name: saved })?;
        }
        Ok(())
    }
}

fn receive_file(
    channel: &mut Channel,
    job: &Job,
    index: usize,
    file: &FileInfo,
    root: &Path,
) -> Result<String> {
    job.check()?;
    let stage = tempfile::Builder::new()
        .prefix(".fileskiff-")
        .suffix(".part")
        .make_in(root, |path| {
            OpenOptions::new()
                .create_new(true)
                .access_mode((FILE_GENERIC_WRITE | DELETE).0)
                .share_mode(FILE_SHARE_READ.0)
                .open(path)
        })
        .map_err(|e| e.to_string())?;
    // NamedTempFile normally drops the path before the handle. We deny
    // shared deletion, so close the handle first on all cancellation paths.
    let (file_handle, mut temp_path) = stage.into_parts();
    let mut stage = file_handle;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    while done < file.size {
        job.check()?;
        let data = channel.recv()?;
        if data.is_empty() || data.len() as u64 > file.size - done {
            return Err(protocol_error());
        }
        stage.write_all(&data).map_err(|e| e.to_string())?;
        hash.update(&data);
        done += data.len() as u64;
        job.lock().view.files[index].done = done;
    }
    if channel.recv()?.as_slice() != &hash.finalize()[..] {
        return Err(t(
            "文件校验失败，未保存。",
            "Checksum mismatch. File not saved.",
        )
        .into());
    }
    stage.sync_all().map_err(|e| e.to_string())?;
    for attempt in 0..10000 {
        job.check()?;
        let name = numbered_name(&file.name, attempt);
        let path = files::child_path(root, &name)?;
        // Publish the same handle that received the verified bytes. A path-based
        // rename could publish another file if a sync tool replaced the stage.
        match files::move_handle_no_replace(&stage, &path) {
            Ok(()) => {
                temp_path.disable_cleanup(true);
                return Ok(name);
            }
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    || path.symlink_metadata().is_ok() =>
            {
                continue;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(t(
        "同名文件过多，请更换接收目录。",
        "Too many name conflicts. Choose another folder.",
    )
    .into())
}

fn numbered_name(name: &str, attempt: u32) -> String {
    if attempt == 0 {
        return name.into();
    }
    let (stem, extension) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let marker = format!(" ({attempt})");
    // If almost the entire name is the extension, suffix the whole name.
    let (stem, extension) = if marker.len() + extension.encode_utf16().count() > 253 {
        (name, "")
    } else {
        (stem, extension)
    };
    let suffix = format!("{marker}{extension}");
    let mut stem = stem.to_owned();
    while stem.encode_utf16().count() + suffix.encode_utf16().count() > 255 && !stem.is_empty() {
        stem.pop();
    }
    format!("{stem}{suffix}")
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
