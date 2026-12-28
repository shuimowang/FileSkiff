use crate::i18n::t;
mod activity;
mod codecs;
pub(crate) use activity::Activity;
mod job;
mod password;

pub(crate) fn owns_password(home: &std::path::Path, key: &str) -> bool {
    matches!(password::Vault::new(home).load(key), Ok(Some(_)))
}
#[cfg(test)]
mod tests;

use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const MAX_FILES: usize = 100_000;
const MAX_NODES: usize = 150_000;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024 * 1024;
pub(crate) const PREVIEW_LIMIT: u64 = 24 * 1024 * 1024;
const REPARSE_POINT: u32 = 0x400;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZ,
    Rar,
    Tar(Option<Compression>),
    Stream(Compression),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Gzip,
    Bzip2,
    Xz,
    Zstd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Extraction {
    Default,
    ExtractHere,
    ExtractTo,
    SmartExtract,
}
impl Extraction {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "extract-here" => Some(Self::ExtractHere),
            "extract-to" => Some(Self::ExtractTo),
            "smart-extract" => Some(Self::SmartExtract),
            _ => None,
        }
    }
}

impl Format {
    pub fn of(path: &Path) -> Option<Self> {
        use Compression::*;
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        let (stem, extension) = name.rsplit_once('.')?;
        let compressed = |codec| {
            if stem.ends_with(".tar") {
                Self::Tar(Some(codec))
            } else {
                Self::Stream(codec)
            }
        };
        match extension {
            "zip" => Some(Self::Zip),
            "7z" => Some(Self::SevenZ),
            "rar" => Some(Self::Rar),
            "tar" => Some(Self::Tar(None)),
            "tgz" => Some(Self::Tar(Some(Gzip))),
            "tbz" | "tbz2" => Some(Self::Tar(Some(Bzip2))),
            "txz" => Some(Self::Tar(Some(Xz))),
            "tzst" => Some(Self::Tar(Some(Zstd))),
            "gz" => Some(compressed(Gzip)),
            "bz2" => Some(compressed(Bzip2)),
            "xz" => Some(compressed(Xz)),
            "zst" => Some(compressed(Zstd)),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct Member {
    ordinal: usize,
    path: String,
    is_dir: bool,
    size: u64,
    encrypted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: usize,
    path: String,
    name: String,
    parent_path: String,
    is_dir: bool,
    size: u64,
    encrypted: bool,
    #[serde(skip)]
    ordinal: Option<usize>,
}

struct Index {
    entries: Vec<Entry>,
    encrypted: bool,
}

impl Index {
    fn new(members: Vec<Member>) -> Result<Self> {
        if members.len() > MAX_FILES {
            return Err(t(
                "此压缩包超过 100,000 个条目的处理上限。",
                "The archive exceeds the limit of 100,000 entries.",
            )
            .into());
        }
        let mut entries: Vec<Entry> = Vec::new();
        let mut paths = HashMap::<String, usize>::new();
        let mut expanded = 0u64;
        let mut encrypted = false;
        for member in members {
            expanded = expanded.saturating_add(member.size);
            if member.size > MAX_FILE_BYTES
                || expanded > MAX_TOTAL_BYTES
                || (member.is_dir && member.size != 0)
            {
                return Err(t(
                    "条目大小异常，或超过单文件 64 GiB、压缩包 128 GiB 限制。",
                    "Invalid size or size limit exceeded (64 GiB per file, 128 GiB per archive).",
                )
                .into());
            }
            let relative = member_path(&member.path, member.is_dir)?;
            if relative.is_empty() {
                continue;
            }
            let mut parts = relative.split('/').peekable();
            let mut parent = String::new();
            while let Some(name) = parts.next() {
                let leaf = parts.peek().is_none();
                let is_dir = !leaf || member.is_dir;
                let path = if parent.is_empty() {
                    name.to_owned()
                } else {
                    format!("{parent}/{name}")
                };
                let casefold = path.to_uppercase();
                let id = if let Some(id) = paths.get(&casefold).copied() {
                    let entry = &entries[id];
                    if entry.path != path
                        || entry.is_dir != is_dir
                        || (leaf && entry.ordinal.is_some())
                    {
                        return Err(crate::i18n::fmt!(
                            "压缩包包含重复或冲突的路径：{path}",
                            "Duplicate or conflicting path in archive: {path}"; path
                        ));
                    }
                    id
                } else {
                    if entries.len() >= MAX_NODES {
                        return Err(t(
                            "压缩包目录项目过多。",
                            "The archive contains too many file and folder entries.",
                        )
                        .into());
                    }
                    let id = entries.len();
                    paths.insert(casefold, id);
                    entries.push(Entry {
                        id,
                        path: path.clone(),
                        name: name.to_owned(),
                        parent_path: parent,
                        is_dir,
                        size: 0,
                        encrypted: false,
                        ordinal: None,
                    });
                    id
                };
                if leaf {
                    entries[id].ordinal = Some(member.ordinal);
                    entries[id].size = member.size;
                    entries[id].encrypted = member.encrypted;
                    encrypted |= member.encrypted;
                }
                parent = path;
            }
        }
        Ok(Self { entries, encrypted })
    }

    fn get(&self, value: &Value) -> Result<&Entry> {
        value
            .as_u64()
            .and_then(|id| usize::try_from(id).ok())
            .and_then(|id| self.entries.get(id))
            .ok_or_else(|| {
                t(
                    "找不到选中的压缩包条目。",
                    "The selected archive entry was not found.",
                )
                .into()
            })
    }

    fn select(&self, ids: Option<&Value>) -> Result<Vec<&Entry>> {
        let Some(ids) = ids else {
            return Ok(self.entries.iter().collect());
        };
        let ids = ids
            .as_array()
            .filter(|ids| !ids.is_empty())
            .ok_or_else(|| {
                t("请先选择要解压的条目。", "Select the items to extract.").to_string()
            })?;
        let selected = ids
            .iter()
            .map(|id| self.get(id).map(|entry| entry.path.as_str()))
            .collect::<Result<HashSet<_>>>()?;
        Ok(self
            .entries
            .iter()
            .filter(|entry| {
                let mut cursor = entry.path.as_str();
                loop {
                    if selected.contains(cursor) {
                        return true;
                    }
                    let Some((parent, _)) = cursor.rsplit_once('/') else {
                        return false;
                    };
                    cursor = parent;
                }
            })
            .collect())
    }
}

fn member_path(raw: &str, is_dir: bool) -> Result<String> {
    if raw.is_empty() || raw.encode_utf16().count() > 2048 {
        return Err(t(
            "压缩包包含无效或过长的路径。",
            "A path in this archive is invalid or too long.",
        )
        .into());
    }
    let value = raw.replace('\\', "/");
    let mut path = value.as_str();
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    if is_dir && (path == "." || path.is_empty()) {
        return Ok(String::new());
    }
    if path.starts_with('/') {
        return Err(t(
            "压缩包包含绝对路径。",
            "This archive contains an absolute path.",
        )
        .into());
    }
    if is_dir {
        path = path.trim_end_matches('/');
    }
    if path.split('/').count() > 64 {
        return Err(t(
            "压缩包目录层级超过 64 层。",
            "The archive exceeds the limit of 64 nested folders.",
        )
        .into());
    }
    for part in path.split('/') {
        validate_name(part)?;
    }
    Ok(path.to_string())
}

fn validate_name(name: &str) -> Result<()> {
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let mut invalid = matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    );
    if let Some(number) = device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
    {
        invalid |= number.chars().count() == 1 && "0123456789¹²³".contains(number);
    }
    if invalid
        || name.is_empty()
        || name.encode_utf16().count() > 255
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|ch| ch < '\u{20}' || "<>:\"/\\|?*".contains(ch))
    {
        return Err(crate::i18n::fmt!(
            "Windows 无法安全保存此名称：{name}",
            "Windows cannot safely save this name: {name}"; name
        ));
    }
    Ok(())
}

fn archive_path(path: &Path) -> Result<PathBuf> {
    crate::files::ensure_literal_path(path)?;
    std::path::absolute(path).map_err(display)
}

fn existing_dir(path: &Path) -> Result<PathBuf> {
    let path = archive_path(path)?;
    verify_dirs(&path)?;
    if path.is_dir() {
        Ok(path)
    } else {
        Err(t("目标位置不是文件夹。", "The destination is not a folder.").into())
    }
}

fn verify_dirs(path: &Path) -> Result<()> {
    for part in path.ancestors().filter(|part| !part.as_os_str().is_empty()) {
        let attributes = fs::symlink_metadata(part)
            .map_err(display)?
            .file_attributes();
        if attributes & REPARSE_POINT != 0 {
            return Err(crate::i18n::fmt!(
                "目标路径包含重解析点，请选择实际文件夹：{}",
                "The destination contains a reparse point. Choose a regular folder: {}",
                part.display()
            ));
        }
    }
    Ok(())
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn required_path<'a>(args: &'a Value, key: &str) -> Result<&'a Path> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(Path::new)
        .ok_or_else(|| t("缺少文件路径。", "File path missing.").into())
}

fn basename(path: &Path) -> &str {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(t("文件", "File"))
}

fn stamp_matches(args: &Value, key: &str) -> Result<()> {
    if let Some(expected) = args["archiveStamp"].as_str()
        && expected != key
    {
        return Err(t(
            "压缩包已有变化，请重新打开。",
            "The archive has changed. Reopen it.",
        )
        .into());
    }
    Ok(())
}

fn password_error(supplied: bool) -> String {
    if supplied {
        t(
            "ARCHIVE_PASSWORD_INVALID: 密码不正确，或加密数据已损坏。",
            "ARCHIVE_PASSWORD_INVALID: Incorrect password or damaged encrypted data.",
        )
        .into()
    } else {
        t(
            "ARCHIVE_PASSWORD_REQUIRED: 请输入压缩包密码。",
            "ARCHIVE_PASSWORD_REQUIRED: Enter the archive password.",
        )
        .into()
    }
}

pub fn handle(op: &str, args: &Value, home: &Path) -> Result<Value> {
    monitored(op, args, home, None)
}
pub(crate) fn monitored(
    op: &str,
    args: &Value,
    home: &Path,
    activity: Option<std::sync::Arc<Activity>>,
) -> Result<Value> {
    run_request(op, args, home, activity, None)
}

// Keep member bytes out of JSON, URLs and the filesystem. Only the native
// inspector asks for this payload; listing and extracting never retain it.
pub(crate) fn inspect_member(
    args: &Value,
    home: &Path,
    activity: std::sync::Arc<Activity>,
) -> Result<(Value, Option<Vec<u8>>)> {
    let mut media = None;
    let reply = run_request(
        "archive_preview",
        args,
        home,
        Some(activity),
        Some(&mut media),
    )?;
    Ok((reply, media))
}

fn run_request(
    op: &str,
    args: &Value,
    home: &Path,
    activity: Option<std::sync::Arc<Activity>>,
    media: Option<&mut Option<Vec<u8>>>,
) -> Result<Value> {
    if op == "archive_cancel" {
        return Ok(json!({"cancelled": job::cancel(&args["job"])? }));
    }
    let mut job = job::Job::start(&args["job"])?;
    job.activity = activity;
    job.check()?;
    if op == "archive_create" {
        return create(args, &job);
    }
    let path = archive_path(required_path(args, "path")?)?;
    let format = Format::of(&path)
        .ok_or_else(|| t("此压缩包格式暂不支持。", "Unsupported archive format.").to_string())?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .map_err(display)?;
    let key = password::key(&file, &path)?;
    stamp_matches(args, &key)?;
    let vault = password::Vault::new(home);
    if op == "archive_forget" {
        return vault
            .forget(&key)
            .map(|removed| json!({ "removed": removed }));
    }
    let saved = vault.contains(&key);
    let supplied = args["password"].as_str().filter(|s| !s.is_empty());
    let mut warning = None;
    let stored = if supplied.is_none() && saved {
        match vault.load(&key) {
            Ok(secret) => secret,
            Err(_) => {
                warning = Some(
                    t(
                        "无法读取本机密码记录，请手动输入。",
                        "Could not read the saved password. Enter it manually.",
                    )
                    .to_string(),
                );
                None
            }
        }
    } else {
        None
    };
    let secret = supplied.or_else(|| stored.as_ref().map(|s| s.as_str()));
    let remember = supplied.is_some() && args["remember"].as_bool().unwrap_or(false);
    let encoding = args["encoding"].as_u64().unwrap_or(0);
    let (mut source, index, header_encrypted) = codecs::open(
        &file,
        &path,
        format,
        encoding,
        secret,
        &job,
        op == "archive_preview",
    )?;
    let encrypted = index.encrypted || header_encrypted;
    let mut verified = header_encrypted;
    let mut result = match op {
        "archive_list" | "archive_unlock" => {
            if (op == "archive_unlock" || args["verify"].as_bool() == Some(true))
                && !header_encrypted
                && index.encrypted
            {
                let member = index
                    .entries
                    .iter()
                    .filter(|item| !item.is_dir && item.encrypted)
                    .min_by_key(|item| item.size);
                if let Some(member) = member {
                    let ordinal = member.ordinal.expect("indexed file");
                    source.visit(&HashSet::from([ordinal]), &job, |_, copy| {
                        transfer(copy, io::sink(), member.size, &job)?;
                        Ok(())
                    })?;
                    verified = true;
                }
            }
            json!({"entries":index.entries,"headerEncrypted":header_encrypted,"encrypted":encrypted,"archiveStamp":key})
        }
        "archive_preview" => {
            let member = index.get(&args["id"])?;
            if !member.is_dir && !crate::previews::supports_member(&member.name) {
                return Ok(
                    json!({"preview":{"kind":"external"},"name":member.name,"path":member.path}),
                );
            }
            if member.is_dir || member.size > PREVIEW_LIMIT {
                return Err(t(
                    "单个预览文件上限为 24 MiB。",
                    "The preview limit is 24 MiB per file.",
                )
                .into());
            }
            let ordinal = member.ordinal.expect("indexed file");
            let mut bytes = Vec::with_capacity(member.size as usize);
            source.visit(&HashSet::from([ordinal]), &job, |_, copy| {
                transfer(copy, &mut bytes, member.size, &job)
            })?;
            verified |= member.encrypted;
            let page = args["page"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            job.check()?;
            let ext = Path::new(&member.name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let preview = if let Some((_, video)) = crate::previews::media_mime(&ext) {
                if let Some(slot) = media {
                    if bytes.is_empty() {
                        return Err(t("媒体文件为空。", "This media file is empty.").into());
                    }
                    *slot = Some(bytes);
                    json!({"kind": if video {"video"} else {"audio"}})
                } else {
                    json!({"kind":"external"})
                }
            } else {
                crate::previews::worker::member(
                    &member.name,
                    bytes,
                    page,
                    args.get("office"),
                    &|| job.check().is_err(),
                )?
            };
            job.check()?;
            json!({"preview":preview,"name":member.name,"path":member.path})
        }
        "archive_extract" => {
            let parent = args["destination"]
                .as_str()
                .filter(|p| !p.is_empty())
                .map(Path::new)
                .or_else(|| path.parent())
                .ok_or_else(|| {
                    t("缺少解压目标位置。", "Choose an extraction destination.").to_string()
                })?;
            let parent = existing_dir(parent)?;
            let chosen = index.select(args.get("ids").filter(|v| !v.is_null()))?;
            let layout = match args.get("layout") {
                None => Extraction::Default,
                Some(v) => v.as_str().and_then(Extraction::parse).ok_or_else(|| {
                    t("不支持此压缩包操作。", "Unsupported archive operation.").to_owned()
                })?,
            };
            let (paths, partial) = extract(&path, &parent, &chosen, &mut source, &job, layout)?;
            if partial.is_some() {
                warning = partial;
            }
            verified |= chosen
                .iter()
                .any(|member| member.encrypted && !member.is_dir);
            json!({"path":paths.first(),"paths":paths})
        }
        _ => return Err(t("不支持此压缩包操作。", "Unsupported archive operation.").into()),
    };
    let mut saved = saved;
    if remember
        && verified
        && let Some(secret) = supplied
    {
        match vault.save(&key, secret) {
            Ok(()) => saved = true,
            Err(_) => {
                warning = Some(
                    t(
                        "无法保存本机密码记录。",
                        "Could not save the password on this device.",
                    )
                    .to_string(),
                )
            }
        }
    }
    result["savedPassword"] = json!(saved);
    result["passwordVerified"] = json!(verified);
    if let Some(warning) = warning {
        result["warning"] = json!(warning);
    }
    Ok(result)
}

type CopyMember<'a> = dyn FnMut(&mut dyn Write) -> Result<()> + 'a;

fn transfer(copy: &mut CopyMember, dest: impl Write, size: u64, job: &job::Job) -> Result<()> {
    let mut dest = ExactOutput {
        dest,
        remaining: size,
        job,
    };
    copy(&mut dest)?;
    if dest.remaining != 0 {
        return Err(t(
            "条目解压后的长度与压缩包记录不符。",
            "The extracted size does not match the archive entry.",
        )
        .into());
    }
    dest.flush().map_err(display)
}

struct ExactOutput<'a, W> {
    dest: W,
    remaining: u64,
    job: &'a job::Job,
}

impl<W: Write> Write for ExactOutput<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.job.check_io()?;
        if buf.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                t(
                    "条目超过压缩包记录的大小。",
                    "The item exceeds the size recorded in the archive.",
                ),
            ));
        }
        let written = self.dest.write(buf)?;
        self.remaining -= written as u64;
        if let Some(activity) = &self.job.activity {
            activity.advance(written);
        }
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.dest.flush()
    }
}

fn extract(
    path: &Path,
    parent: &Path,
    chosen: &[&Entry],
    source: &mut codecs::Reader,
    job: &job::Job,
    layout: Extraction,
) -> Result<(Vec<PathBuf>, Option<String>)> {
    let bytes = chosen.iter().map(|entry| entry.size).sum();
    check_free_space(parent, bytes)?;
    if let Some(a) = &job.activity {
        a.plan(1, chosen.iter().filter(|e| !e.is_dir).count(), bytes);
    }
    let zone = read_zone(path)?;
    let stage = tempfile::Builder::new()
        .prefix(".qingyu-")
        .tempdir_in(parent)
        .map_err(display)?;
    let _pending = crate::files::staging::Pending::track(stage.path());
    let mut files = HashMap::new();
    for entry in chosen {
        job.check()?;
        if entry.is_dir {
            create_relative_dirs(stage.path(), &entry.path)?;
        } else {
            files.insert(entry.ordinal.expect("indexed file"), *entry);
        }
    }
    source.visit(&files.keys().copied().collect(), job, |id, copy| {
        let entry = files[&id];
        if let Some(a) = &job.activity {
            a.entry(&entry.path);
        }
        let mut folder = stage.path().to_owned();
        if !entry.parent_path.is_empty() {
            folder = create_relative_dirs(stage.path(), &entry.parent_path)?;
        } else {
            verify_dirs(&folder)?;
        }
        let target = folder.join(&entry.name);
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(display)?;
        transfer(copy, output, entry.size, job)?;
        if let Some(zone) = zone {
            write_zone(&target, zone)?;
        }
        Ok(())
    })?;
    job.check()?;
    verify_dirs(parent)?;
    // Determine roots from the validated selection, including implicit parent
    // folders. Never scan the destination for files to move into the result.
    let mut roots = std::collections::BTreeMap::new();
    for entry in chosen {
        let root = entry.path.split('/').next().unwrap_or_default();
        roots.insert(root, entry.is_dir || !entry.parent_path.is_empty());
    }
    let direct = match layout {
        Extraction::Default => matches!(Format::of(path), Some(Format::Stream(_))),
        Extraction::ExtractHere => true,
        Extraction::ExtractTo => false,
        Extraction::SmartExtract => roots.len() == 1,
    };
    if direct {
        return publish_roots(parent, stage.path(), roots, job);
    }
    let label = archive_stem(path);
    let target = commit_numbered(parent, &label, "", |target| {
        password::move_file(stage.path(), target, false)
    })?;
    Ok((vec![target], None))
}

fn publish_roots(
    parent: &Path,
    stage: &Path,
    roots: std::collections::BTreeMap<&str, bool>,
    job: &job::Job,
) -> Result<(Vec<PathBuf>, Option<String>)> {
    if roots.is_empty() {
        return Err(t("没有可解压的文件。", "No file to extract.").into());
    }
    let reserved: HashSet<_> = roots.keys().map(|s| s.to_uppercase()).collect();
    let mut published = Vec::with_capacity(roots.len());
    for (name, dir) in roots {
        let publish = || {
            job.check()?;
            validate_name(name)?;
            verify_dirs(stage)?;
            let source = stage.join(name);
            let info = fs::symlink_metadata(&source).map_err(display)?;
            if info.is_dir() != dir || info.file_attributes() & REPARSE_POINT != 0 {
                return Err(t(
                    "压缩包已有变化，请重新打开。",
                    "The archive has changed. Reopen it.",
                )
                .to_owned());
            }
            // Keep dotted folder names intact. A sibling already named
            // "A (2).txt" has priority over the generated alias for "A.txt".
            let stem = if dir {
                name
            } else {
                Path::new(name)
                    .file_stem()
                    .and_then(OsStr::to_str)
                    .unwrap_or(name)
            };
            commit_numbered(parent, stem, &name[stem.len()..], |target| {
                let leaf = basename(target);
                if leaf != name && reserved.contains(&leaf.to_uppercase()) {
                    return Err(io::Error::from_raw_os_error(183));
                }
                password::move_file(&source, target, false)
            })
        };
        match publish() {
            Ok(path) => published.push(path),
            Err(e) if published.is_empty() => return Err(e),
            Err(mut e) => {
                // No multi-file atomic rename exists. Never roll back by
                // deleting paths now visible and editable by other programs.
                let n = published.len();
                e.push_str(
                    &crate::i18n::fmt!(" · 已保留 {n} 个完成项"," · Kept {n} completed items";n),
                );
                return Ok((published, Some(e)));
            }
        }
    }
    Ok((published, None))
}

fn create_relative_dirs(stage: &Path, path: &str) -> Result<PathBuf> {
    let mut folder = stage.to_owned();
    verify_dirs(stage)?;
    for part in path.split('/') {
        folder.push(part);
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(display(error)),
        }
        let info = fs::symlink_metadata(&folder).map_err(display)?;
        if !info.is_dir() || info.file_attributes() & REPARSE_POINT != 0 {
            return Err(t(
                "目标目录包含链接或同名文件。",
                "The destination contains a link or a file with the same name.",
            )
            .into());
        }
    }
    Ok(folder)
}

fn archive_stem(path: &Path) -> String {
    let name = basename(path);
    let mut stem = path.file_stem().and_then(OsStr::to_str).unwrap_or(name);
    if matches!(Format::of(path), Some(Format::Tar(Some(_))))
        && stem.to_ascii_lowercase().ends_with(".tar")
    {
        stem = &stem[..stem.len() - 4];
    }
    let stem = truncate_name(stem, 150).trim_end_matches([' ', '.']);
    if validate_name(stem).is_ok() {
        stem.to_owned()
    } else {
        t("解压文件", "Extracted files").to_owned()
    }
}

fn truncate_name(name: &str, limit: usize) -> &str {
    let mut units = 0;
    for (index, ch) in name.char_indices() {
        units += ch.len_utf16();
        if units > limit {
            return &name[..index];
        }
    }
    name
}

fn commit_numbered(
    parent: &Path,
    stem: &str,
    ext: &str,
    mut commit: impl FnMut(&Path) -> io::Result<()>,
) -> Result<PathBuf> {
    for n in 1..=100_000 {
        let suffix = if n == 1 {
            ext.to_string()
        } else {
            format!(" ({n}){ext}")
        };
        let name = truncate_name(stem, 255usize.saturating_sub(suffix.encode_utf16().count()))
            .trim_end_matches([' ', '.']);
        let published = format!("{name}{suffix}");
        validate_name(&published)?;
        let target = parent.join(published);
        match commit(&target) {
            Ok(()) => return Ok(target),
            Err(error)
                if matches!(error.raw_os_error(), Some(80 | 183))
                    || fs::symlink_metadata(&target).is_ok() => {}
            Err(error) => return Err(display(error)),
        }
    }
    Err(t(
        "已有太多同名文件，请指定其他位置。",
        "Too many files have this name. Choose another destination.",
    )
    .into())
}

// Reserve the original names before allocating aliases. For example, the
// second A.txt must not take A (2).txt from a later item on the shelf.
fn archive_roots(group: &[PathBuf], number_duplicates: bool) -> Result<Vec<String>> {
    let mut reserved = HashSet::with_capacity(group.len());
    let mut original = Vec::with_capacity(group.len());
    for source in group {
        let name = basename(source);
        validate_name(name)?;
        original.push((name, reserved.insert(name.to_uppercase())));
    }
    let mut counters = HashMap::new();
    let mut roots = Vec::with_capacity(group.len());
    for (source, (name, first)) in group.iter().zip(original) {
        if first {
            roots.push(name.to_owned());
            continue;
        }
        if !number_duplicates {
            return Err(crate::i18n::fmt!(
                "所选项目含有相同的顶层名称：{name}",
                "Selected items have the same top-level name: {name}"; name
            ));
        }
        let stem = if source.is_dir() {
            name
        } else {
            let base = Path::new(name)
                .file_stem()
                .and_then(OsStr::to_str)
                .unwrap_or(name);
            // Keep compound TAR extensions usable after extraction.
            if matches!(Format::of(source), Some(Format::Tar(Some(_))))
                && base.len() > 4
                && base.to_ascii_lowercase().ends_with(".tar")
            {
                &base[..base.len() - 4]
            } else {
                base
            }
        };
        let ext = &name[stem.len()..];
        let number = counters
            .entry((stem.to_uppercase(), ext.to_uppercase()))
            .or_insert(1usize);
        loop {
            *number += 1;
            let suffix = format!(" ({number}){ext}");
            let available = 255usize.saturating_sub(suffix.encode_utf16().count());
            let prefix = truncate_name(stem, available);
            if prefix.is_empty() {
                return Err(t(
                    "文件名太长，无法在保留扩展名的同时编号。",
                    "This name is too long to number while keeping the extension.",
                )
                .into());
            }
            let candidate = format!("{prefix}{suffix}");
            validate_name(&candidate)?;
            if reserved.insert(candidate.to_uppercase()) {
                roots.push(candidate);
                break;
            }
        }
    }
    Ok(roots)
}

fn create(args: &Value, job: &job::Job) -> Result<Value> {
    let selected = args["paths"]
        .as_array()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            t(
                "请至少选择一个文件或文件夹。",
                "Select at least one file or folder.",
            )
            .to_string()
        })?;
    let inputs = selected
        .iter()
        .map(|path| {
            path.as_str()
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| t("文件路径无效。", "Invalid file path.").to_string())
        })
        .collect::<Result<Vec<_>>>()?;
    // Validate the exact revision, order and paths before any source reads.
    // The writers reopen files as they stream them, so keep the guards alive.
    let paths = inputs
        .iter()
        .map(|path| archive_path(Path::new(path)))
        .collect::<Result<Vec<_>>>()?;
    let _guard = crate::shelf::hold(args, &inputs)?;
    let explicit = args["target"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(Path::new)
        .map(archive_path)
        .transpose()?;
    let format = match args["format"].as_str() {
        Some("7z") => Format::SevenZ,
        None if explicit.as_deref().and_then(Format::of) == Some(Format::SevenZ) => Format::SevenZ,
        None | Some("zip") => Format::Zip,
        _ => {
            return Err(t(
                "可创建 ZIP 或 7z 压缩包。",
                "Choose ZIP or 7z to create an archive.",
            )
            .into());
        }
    };
    let suffix = if format == Format::Zip { ".zip" } else { ".7z" };
    if let Some(target) = &explicit {
        validate_name(basename(target))?;
        if Format::of(target) != Some(format) {
            return Err(crate::i18n::fmt!(
                "请使用 {suffix} 扩展名。",
                "Use the {suffix} extension."; suffix
            ));
        }
        if fs::symlink_metadata(target).is_ok() {
            return Err(t(
                "目标位置已有同名项目，请更换文件名。",
                "An item with this name already exists. Choose another name.",
            )
            .into());
        }
    }
    let parent = explicit
        .as_deref()
        .and_then(Path::parent)
        .or_else(|| {
            args["destination"]
                .as_str()
                .filter(|p| !p.is_empty())
                .map(Path::new)
        })
        .or_else(|| paths[0].parent())
        .ok_or_else(|| t("缺少目标目录。", "Destination folder missing.").to_string())?;
    let parent = existing_dir(parent)?;
    let resolved_parent = fs::canonicalize(&parent).map_err(display)?;
    let separate = args["separate"].as_bool().unwrap_or(false) && explicit.is_none();
    let groups: Vec<&[PathBuf]> = if separate {
        paths.chunks(1).collect()
    } else {
        vec![&paths]
    };
    let group_count = groups.len();
    let mut outputs = Vec::with_capacity(group_count);
    for group in groups {
        let mut members = Vec::new();
        let roots = archive_roots(group, !separate && args["shelf"].is_object())?;
        let mut total = 0;
        for (source, name) in group.iter().zip(roots) {
            let canonical = fs::canonicalize(source).map_err(display)?;
            if resolved_parent.ancestors().any(|ancestor| {
                ancestor
                    .as_os_str()
                    .eq_ignore_ascii_case(canonical.as_os_str())
            }) {
                return Err(t(
                    "请将压缩包保存到所选文件夹以外的位置。",
                    "Save the archive outside the selected folder.",
                )
                .into());
            }
            collect_sources(source, name, &mut members, &mut total, job)?;
        }
        let mut names = HashSet::with_capacity(members.len());
        for member in &members {
            if !names.insert(member.name.to_uppercase()) {
                return Err(crate::i18n::fmt!(
                    "压缩来源包含重复或冲突的路径：{}",
                    "The source contains duplicate or conflicting paths: {}",
                    member.name
                ));
            }
        }
        let mut staged = tempfile::Builder::new()
            .prefix(".qingyu-")
            .suffix(".tmp")
            .tempfile_in(&parent)
            .map_err(display)?;
        let _pending = crate::files::staging::Pending::track(staged.path());
        if let Some(a) = &job.activity {
            a.plan(group_count, members.len(), total);
        }
        codecs::create(format, staged.as_file_mut(), &members, job)?;
        staged.as_file().sync_all().map_err(display)?;
        job.check()?;
        let staged = staged.into_temp_path();
        let target = if let Some(target) = &explicit {
            verify_dirs(&parent)?;
            password::move_file(&staged, target, false).map_err(display)?;
            target.clone()
        } else {
            let stem = if group.len() > 1 {
                basename(&parent).to_string()
            } else if group[0].is_dir() {
                basename(&group[0]).to_string()
            } else {
                archive_stem(&group[0])
            };
            let stem = if validate_name(&stem).is_ok() {
                stem
            } else {
                t("打包文件", "Archive").to_string()
            };
            verify_dirs(&parent)?;
            commit_numbered(&parent, &stem, suffix, |target| {
                password::move_file(&staged, target, false)
            })?
        };
        if let Some(a) = &job.activity {
            a.publish();
        }
        outputs.push(target);
    }
    Ok(json!({"paths":outputs}))
}

struct SourceMember {
    path: PathBuf,
    name: String,
    dir: bool,
    size: u64,
}

fn collect_sources(
    path: &Path,
    name: String,
    members: &mut Vec<SourceMember>,
    total: &mut u64,
    job: &job::Job,
) -> Result<()> {
    job.check()?;
    crate::files::ensure_literal_path(path)?;
    let metadata = fs::symlink_metadata(path).map_err(display)?;
    if metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(crate::i18n::fmt!(
            "压缩来源含有链接或重解析点：{}",
            "The source contains a link or reparse point: {}",
            path.display()
        ));
    }
    let dir = metadata.is_dir();
    member_path(&name, dir)?;
    let size = if dir { 0 } else { metadata.len() };
    *total = total.saturating_add(size);
    if members.len() >= MAX_FILES || size > MAX_FILE_BYTES || *total > MAX_TOTAL_BYTES {
        return Err(t(
            "压缩来源超过条目数量或大小限制。",
            "The source exceeds the archive entry count or size limit.",
        )
        .into());
    }
    members.push(SourceMember {
        path: path.to_owned(),
        name: name.clone(),
        dir,
        size,
    });
    if dir {
        let mut children = fs::read_dir(path)
            .map_err(display)?
            .collect::<io::Result<Vec<_>>>()
            .map_err(display)?;
        children.sort_unstable_by_key(|child| child.file_name());
        for child in children {
            collect_sources(
                &child.path(),
                format!("{name}/{}", child.file_name().to_string_lossy()),
                members,
                total,
                job,
            )?;
        }
    }
    Ok(())
}

fn check_free_space(path: &Path, needed: u64) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 && needed > available {
        Err(t(
            "目标位置的可用空间不足。",
            "There is not enough space at the destination.",
        )
        .into())
    } else {
        Ok(())
    }
}

fn zone_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(":Zone.Identifier");
    name.into()
}

fn read_zone(path: &Path) -> Result<Option<u8>> {
    let file = match File::open(zone_path(path)) {
        Ok(file) => file,
        Err(error) if matches!(error.raw_os_error(), Some(1 | 2 | 3 | 50 | 123)) => {
            return Ok(None);
        }
        Err(error) => return Err(display(error)),
    };
    let mut bytes = Vec::new();
    file.take(65_537).read_to_end(&mut bytes).map_err(display)?;
    if bytes.len() > 65_536 {
        return Err(t(
            "来源区域记录过大。",
            "The source security zone record is too large.",
        )
        .into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let zone = text.lines().find_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        key.eq_ignore_ascii_case("ZoneId")
            .then_some(value.trim())
            .filter(|value| matches!(*value, "3" | "4"))
    });
    Ok(zone.map(|text| text.as_bytes()[0]))
}

fn write_zone(path: &Path, zone: u8) -> Result<()> {
    let mut file = File::create(zone_path(path)).map_err(|error| {
        crate::i18n::fmt!(
            "无法保留下载文件的安全区域标记。{error}",
            "Could not preserve the security zone marker on the downloaded file. {error}"; error
        )
    })?;
    write!(file, "[ZoneTransfer]\r\nZoneId={}\r\n", char::from(zone)).map_err(display)
}
