use super::job::Job;
use super::{
    Compression, CopyMember, Format, Index, MAX_FILE_BYTES, MAX_FILES, MAX_TOTAL_BYTES, Member,
    PREVIEW_LIMIT, Result, SourceMember, display, password_error, validate_name,
};
use crate::i18n::t;
use sevenz_rust2::{
    Archive, ArchiveEntry, ArchiveWriter, BlockDecoder, Error as SevenError, Password,
};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
};
#[path = "system_rar.rs"]
mod system_rar;
use zip::{ZipArchive, ZipWriter, result::ZipError, write::SimpleFileOptions};

const SEVEN_MEMORY_KIB: usize = 256 * 1024;
const BUFFER: usize = 64 * 1024;

pub(super) enum Reader<'a> {
    Zip {
        archive: ZipArchive<File>,
        password: Option<&'a str>,
    },
    Seven {
        archive: Box<Archive>,
        source: File,
        password: Password,
        supplied: bool,
    },
    Rar(File),
    Tar {
        source: File,
        codec: Option<Compression>,
    },
    Stream {
        source: File,
        codec: Compression,
    },
}

type Visitor<'a> = dyn FnMut(usize, &mut CopyMember<'_>) -> Result<()> + 'a;

impl Reader<'_> {
    pub fn visit(
        &mut self,
        ids: &HashSet<usize>,
        job: &Job,
        mut visitor: impl FnMut(usize, &mut CopyMember<'_>) -> Result<()>,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let visited = match self {
            Self::Zip { archive, password } => {
                for id in ids.iter().copied() {
                    job.check()?;
                    let encrypted = archive.by_index_raw(id).map_err(display)?.encrypted();
                    let file = if encrypted {
                        let password = password.ok_or_else(|| password_error(false))?;
                        archive.by_index_decrypt(id, password.as_bytes())
                    } else {
                        archive.by_index(id)
                    };
                    let mut file = file.map_err(|error| zip_error(error, password.is_some()))?;
                    visitor(id, &mut |output| copy_read(&mut file, output, encrypted))?;
                }
                ids.len()
            }
            Self::Seven {
                archive,
                source,
                password,
                supplied,
            } => visit_seven(archive, source, password, *supplied, ids, job, &mut visitor)?,
            Self::Rar(source) => system_rar::visit(source, ids, job, &mut visitor)?,
            Self::Stream { source, codec } => {
                let mut reader = decode(source, Some(*codec), job)?;
                visitor(0, &mut |output| copy_read(&mut reader, output, false))?;
                1
            }
            Self::Tar { source, codec } => {
                let mut count = 0;
                let mut archive = tar::Archive::new(decode(source, *codec, job)?);
                for (id, entry) in archive.entries().map_err(display)?.enumerate() {
                    job.check()?;
                    let mut entry = entry.map_err(display)?;
                    if ids.contains(&id) {
                        visitor(id, &mut |output| copy_read(&mut entry, output, false))?;
                        count += 1;
                        if count == ids.len() {
                            break;
                        }
                    }
                }
                count
            }
        };
        if visited != ids.len() {
            return Err(t(
                "找不到选中的压缩包条目，请重新打开压缩包。",
                "Could not find the selected item. Reopen the archive.",
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn open<'a>(
    file: &File,
    path: &std::path::Path,
    format: Format,
    encoding: u64,
    password: Option<&'a str>,
    job: &Job,
    preview: bool,
) -> Result<(Reader<'a>, Index, bool)> {
    let mut file = file.try_clone().map_err(display)?;
    file.seek(SeekFrom::Start(0)).map_err(display)?;
    let (reader, members, header_encrypted) = match format {
        Format::Zip => {
            let mut directory = file.try_clone().map_err(display)?;
            let mut zip = ZipArchive::new(file).map_err(display)?;
            let flags = zip_flags(zip.central_directory_start(), zip.len(), &mut directory)?;
            let mut members = Vec::with_capacity(zip.len());
            for (id, utf8) in flags.into_iter().enumerate() {
                job.check()?;
                let entry = zip.by_index_raw(id).map_err(display)?;
                if entry.is_symlink() {
                    return Err(t(
                        "压缩包包含链接条目，无法安全解压。",
                        "This archive contains links and cannot be safely extracted.",
                    )
                    .into());
                }
                members.push(Member {
                    ordinal: id,
                    path: zip_name(entry.name_raw(), entry.name(), utf8, encoding),
                    is_dir: entry.is_dir(),
                    size: entry.size(),
                    encrypted: entry.encrypted(),
                });
            }
            (
                Reader::Zip {
                    archive: zip,
                    password,
                },
                members,
                false,
            )
        }
        Format::SevenZ => {
            let (archive, key, locked) = open_seven(&mut file, password)?;
            let mut members = Vec::with_capacity(archive.files.len().min(MAX_FILES));
            if archive.files.len() > MAX_FILES {
                return Err(t(
                    "压缩包包含过多条目。",
                    "The archive contains too many entries.",
                )
                .into());
            }
            for (id, entry) in archive.files.iter().enumerate() {
                job.check()?;
                let unix_type = (entry.windows_attributes >> 16) & 0xf000;
                if entry.is_anti_item
                    || entry.windows_attributes & super::REPARSE_POINT != 0
                    || unix_type == 0xa000
                {
                    return Err(t(
                        "压缩包包含链接或反向条目，无法安全解压。",
                        "This archive contains links or anti-items and cannot be safely extracted.",
                    )
                    .into());
                }
                members.push(Member {
                    ordinal: id,
                    path: entry.name.clone(),
                    is_dir: entry.is_directory,
                    size: entry.size,
                    encrypted: !entry.is_directory && archive.is_file_encrypted(id),
                });
            }
            (
                Reader::Seven {
                    archive: Box::new(archive),
                    source: file,
                    password: key,
                    supplied: password.is_some(),
                },
                members,
                locked,
            )
        }
        Format::Rar => {
            let members = system_rar::list(&mut file, job)?;
            (Reader::Rar(file), members, false)
        }
        Format::Stream(codec) => {
            // A gzip header can contain a path supplied by the sender. Only
            // use the outer filename, and count concatenated streams together.
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            validate_name(name)?;
            let limit = if preview {
                PREVIEW_LIMIT
            } else {
                MAX_FILE_BYTES
            };
            let size = io::copy(
                &mut decode(&mut file, Some(codec), job)?.take(limit + 1),
                &mut io::sink(),
            )
            .map_err(display)?;
            let member = Member {
                ordinal: 0,
                path: name.to_owned(),
                is_dir: false,
                size,
                encrypted: false,
            };
            (
                Reader::Stream {
                    source: file,
                    codec,
                },
                vec![member],
                false,
            )
        }
        Format::Tar(codec) => {
            let mut members = Vec::new();
            {
                let mut archive = tar::Archive::new(decode(&mut file, codec, job)?);
                let mut total = 0u64;
                for (id, entry) in archive.entries().map_err(display)?.enumerate() {
                    job.check()?;
                    if id >= MAX_FILES {
                        return Err(t(
                            "压缩包包含过多条目。",
                            "The archive contains too many entries.",
                        )
                        .into());
                    }
                    let entry = entry.map_err(display)?;
                    total = total.saturating_add(entry.size());
                    if total > MAX_TOTAL_BYTES || entry.size() > MAX_FILE_BYTES {
                        return Err(t(
                            "TAR 解压大小超过限制。",
                            "TAR size exceeds the extraction limit.",
                        )
                        .into());
                    }
                    let kind = entry.header().entry_type();
                    if !kind.is_file() && !kind.is_dir() && !kind.is_gnu_sparse() {
                        return Err(t("TAR 压缩包包含链接或特殊文件，无法安全解压。", "This TAR archive contains links or special files and cannot be safely extracted.").into());
                    }
                    let name = entry.path_bytes();
                    let name = std::str::from_utf8(&name).map_err(|_| {
                        t(
                            "TAR 条目的文件名不是有效的 UTF-8。",
                            "An entry in this TAR archive has an invalid UTF-8 name.",
                        )
                        .to_string()
                    })?;
                    members.push(Member {
                        ordinal: id,
                        path: name.to_owned(),
                        is_dir: kind.is_dir(),
                        size: entry.size(),
                        encrypted: false,
                    });
                }
                if codec.is_some() {
                    // tar stops at its zero marker. Read through the codec trailer
                    // as well, so a truncated stream cannot publish partial files.
                    let mut tail = archive.into_inner().take(MAX_TOTAL_BYTES - total + 1);
                    io::copy(&mut tail, &mut io::sink()).map_err(display)?;
                    if tail.limit() == 0 {
                        return Err(t(
                            "TAR 解压大小超过限制。",
                            "TAR size exceeds the extraction limit.",
                        )
                        .into());
                    }
                }
            }
            (
                Reader::Tar {
                    source: file,
                    codec,
                },
                members,
                false,
            )
        }
    };
    Ok((reader, Index::new(members)?, header_encrypted))
}

fn zip_flags(offset: u64, count: usize, file: &mut File) -> Result<Vec<bool>> {
    if count > MAX_FILES {
        return Err(t(
            "压缩包包含过多条目。",
            "The archive contains too many entries.",
        )
        .into());
    }
    // Read flags from the central directory; zip-rs exposes a deduplicated filename index.
    // Compare counts so two identically named entries cannot be silently collapsed.
    file.seek(SeekFrom::Start(offset)).map_err(display)?;
    let mut flags = Vec::with_capacity(count);
    let mut dir = BufReader::new(file);
    for _ in 0..count {
        let mut header = [0u8; 46];
        dir.read_exact(&mut header).map_err(display)?;
        if &header[..4] != b"PK\x01\x02" {
            return Err(t(
                "ZIP 中央目录记录不完整。",
                "The ZIP central directory is incomplete.",
            )
            .into());
        }
        let word = |offset| u16::from_le_bytes([header[offset], header[offset + 1]]);
        flags.push(word(8) & (1 << 11) != 0);
        let skip = i64::from(word(28)) + i64::from(word(30)) + i64::from(word(32));
        dir.seek_relative(skip).map_err(display)?;
    }
    let mut next = [0u8; 4];
    if dir.read_exact(&mut next).is_ok() && &next == b"PK\x01\x02" {
        return Err(t(
            "ZIP 包含重复或冲突的路径。",
            "The ZIP archive contains duplicate or conflicting paths.",
        )
        .into());
    }
    Ok(flags)
}

fn zip_name(raw: &[u8], mapped: &str, utf8: bool, encoding: u64) -> String {
    if utf8 {
        return mapped.to_owned();
    }
    match encoding {
        437 => zip_cp437(raw).unwrap_or_else(|| mapped.to_string()),
        65001 => String::from_utf8_lossy(raw).into_owned(),
        936 => encoding_rs::GBK.decode(raw).0.into_owned(),
        950 => encoding_rs::BIG5.decode(raw).0.into_owned(),
        _ => {
            if mapped.contains(|ch: char| ch >= '\u{2e80}') {
                return mapped.to_string();
            }
            if let Ok(text) = std::str::from_utf8(raw) {
                return text.to_owned();
            }
            encoding_rs::GBK
                .decode_without_bom_handling_and_without_replacement(raw)
                .map(|s| s.into_owned())
                .unwrap_or_else(|| mapped.to_string())
        }
    }
}

fn zip_cp437(bytes: &[u8]) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            page: u32,
            flags: u32,
            bytes: *const u8,
            count: i32,
            out: *mut u16,
            cap: i32,
        ) -> i32;
    }
    let count: i32 = bytes.len().try_into().ok()?;
    let mut wide = vec![0u16; bytes.len()];
    let result =
        unsafe { MultiByteToWideChar(437, 0, bytes.as_ptr(), count, wide.as_mut_ptr(), count) };
    (result > 0).then(|| String::from_utf16_lossy(&wide[..result as usize]))
}

fn zip_error(error: ZipError, supplied: bool) -> String {
    match error {
        ZipError::InvalidPassword | ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => {
            password_error(supplied)
        }
        ZipError::Io(error) => display(error),
        other => display(other),
    }
}

fn open_seven(file: &mut File, password: Option<&str>) -> Result<(Archive, Password, bool)> {
    let key = password.map(Password::from).unwrap_or_else(Password::empty);
    let locked = match Archive::read_with_memory_limit(file, &Password::empty(), SEVEN_MEMORY_KIB) {
        Ok(archive) => return Ok((archive, key, false)),
        Err(SevenError::PasswordRequired) if password.is_some() => true,
        Err(error) => return Err(seven_error(error, false, false)),
    };
    file.seek(SeekFrom::Start(0)).map_err(display)?;
    let archive = Archive::read_with_memory_limit(file, &key, SEVEN_MEMORY_KIB)
        .map_err(|error| seven_error(error, true, true))?;
    Ok((archive, key, locked))
}

fn seven_error(error: SevenError, supplied: bool, locked: bool) -> String {
    match error {
        SevenError::PasswordRequired | SevenError::MaybeBadPassword(_) => password_error(supplied),
        SevenError::ChecksumVerificationFailed | SevenError::Io(_, _) if locked => {
            password_error(supplied)
        }
        other => display(other),
    }
}

fn visit_seven(
    archive: &Archive,
    source: &mut File,
    password: &Password,
    supplied: bool,
    ids: &HashSet<usize>,
    job: &Job,
    visitor: &mut Visitor<'_>,
) -> Result<usize> {
    let mut blocks = BTreeMap::<usize, Vec<usize>>::new();
    let mut visited = 0;
    for &id in ids {
        job.check()?;
        if let Some(block) = archive
            .stream_map
            .file_block_index
            .get(id)
            .copied()
            .flatten()
        {
            blocks.entry(block).or_default().push(id);
        } else {
            visitor(id, &mut |_| Ok(()))?;
            visited += 1;
        }
    }
    let mut source = job.reader(source);
    for (block, mut wanted) in blocks {
        job.check()?;
        let start = archive.stream_map.block_first_file_index[block];
        wanted.sort_unstable();
        let last = *wanted.last().expect("selected file block");
        let encrypted = archive.is_file_encrypted(last);
        if encrypted && !supplied {
            return Err(password_error(false));
        }
        let mut i = start;
        let mut callback_failure = None;
        let result = BlockDecoder::new_with_memory_limit(
            1,
            SEVEN_MEMORY_KIB,
            block,
            archive,
            password,
            &mut source,
        )
        .for_each_entries(&mut |_, input| {
            let id = i;
            i += 1;
            if id > last {
                return Ok(false);
            }
            if wanted.binary_search(&id).is_ok() {
                if let Err(error) = visitor(id, &mut |output| copy_read(input, output, encrypted)) {
                    callback_failure = Some(error);
                    return Ok(false);
                }
                visited += 1;
            }
            Ok(true)
        });
        job.check()?;
        result.map_err(|error| seven_error(error, supplied, encrypted))?;
        if let Some(error) = callback_failure {
            return Err(error);
        }
    }
    Ok(visited)
}

fn decode<'a>(
    source: &'a mut File,
    codec: Option<Compression>,
    job: &'a Job,
) -> Result<Box<dyn Read + 'a>> {
    source.seek(SeekFrom::Start(0)).map_err(display)?;
    let source = BufReader::new(job.reader(source));
    let reader: Box<dyn Read> = match codec {
        None => return Ok(Box::new(source)),
        Some(Compression::Gzip) => Box::new(flate2::bufread::MultiGzDecoder::new(source)),
        Some(Compression::Bzip2) => Box::new(bzip2::bufread::MultiBzDecoder::new(source)),
        Some(Compression::Xz) => Box::new(lzma_rust2::XzReader::new_mem_limit(
            source,
            true,
            256 * 1024,
        )),
        Some(Compression::Zstd) => {
            let mut decoder = zstd::stream::read::Decoder::with_buffer(source).map_err(display)?;
            decoder.window_log_max(27).map_err(display)?;
            Box::new(decoder)
        }
    };
    Ok(Box::new(job.reader(reader)))
}

fn copy_read(input: &mut dyn Read, output: &mut dyn Write, encrypted: bool) -> Result<()> {
    let mut buf = [0u8; BUFFER];
    loop {
        let n = match input.read(&mut buf) {
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if encrypted => {
                let detail = error.to_string().to_ascii_lowercase();
                if error.kind() == io::ErrorKind::InvalidData
                    || error.kind() == io::ErrorKind::UnexpectedEof
                    || detail.contains("checksum")
                    || detail.contains("hmac")
                    || detail.contains("invalid")
                {
                    return Err(password_error(true));
                }
                return Err(display(error));
            }
            Err(error) => return Err(display(error)),
        };
        if n == 0 {
            return Ok(());
        }
        output.write_all(&buf[..n]).map_err(display)?;
    }
}

pub(super) fn create(
    format: Format,
    file: &mut File,
    entries: &[SourceMember],
    job: &Job,
) -> Result<()> {
    match format {
        Format::Zip => {
            let mut writer = ZipWriter::new(file);
            for entry in entries {
                job.check()?;
                if let Some(a) = &job.activity {
                    a.entry(&entry.name);
                }
                let mut opts =
                    SimpleFileOptions::default().large_file(entry.size >= u64::from(u32::MAX));
                if let Ok(date) = zip_time(&entry.path) {
                    opts = opts.last_modified_time(date);
                }
                if entry.dir {
                    writer
                        .add_directory(format!("{}/", entry.name), opts)
                        .map_err(display)?;
                } else {
                    opts = opts.compression_method(zip::CompressionMethod::Deflated);
                    writer.start_file(&entry.name, opts).map_err(display)?;
                    let mut input = job.source(source_file(entry)?);
                    let bytes = io::copy(&mut input, &mut writer).map_err(display)?;
                    if bytes != entry.size {
                        return Err(
                            t("压缩来源文件已发生变化。", "A source file has changed.").into()
                        );
                    }
                }
            }
            writer.finish().map_err(display)?;
        }
        Format::SevenZ => {
            let mut writer = ArchiveWriter::new(file).map_err(display)?;
            for entry in entries {
                job.check()?;
                if let Some(a) = &job.activity {
                    a.entry(&entry.name);
                }
                let member = ArchiveEntry::from_path(&entry.path, entry.name.clone());
                let file = if entry.dir {
                    None
                } else {
                    Some(job.source(source_file(entry)?))
                };
                let result = writer.push_archive_entry(member, file).map_err(display)?;
                if result.size != entry.size {
                    return Err(t("压缩来源文件已发生变化。", "A source file has changed.").into());
                }
            }
            writer.finish().map_err(display)?;
        }
        _ => {
            return Err(t(
                "只能创建 ZIP 或 7z 压缩包。",
                "Only ZIP and 7z archives can be created.",
            )
            .into());
        }
    }
    Ok(())
}

fn source_file(member: &SourceMember) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&member.path)
        .map_err(display)?;
    let metadata = file.metadata().map_err(display)?;
    if metadata.file_attributes() & super::REPARSE_POINT != 0 || metadata.len() != member.size {
        return Err(t("压缩来源文件已发生变化。", "A source file has changed.").into());
    }
    Ok(file)
}

fn zip_time(path: &std::path::Path) -> Result<zip::DateTime> {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToLocalFileTime(input: *const FileTime, output: *mut FileTime) -> i32;
        fn FileTimeToDosDateTime(input: *const FileTime, date: *mut u16, time: *mut u16) -> i32;
    }
    let stamp = std::fs::metadata(path).map_err(display)?.last_write_time();
    let input = FileTime {
        low: stamp as u32,
        high: (stamp >> 32) as u32,
    };
    let mut local = FileTime { low: 0, high: 0 };
    let mut date = 0;
    let mut time = 0;
    let valid = unsafe {
        FileTimeToLocalFileTime(&input, &mut local) != 0
            && FileTimeToDosDateTime(&local, &mut date, &mut time) != 0
    };
    if !valid {
        return Err(t(
            "无法读取文件修改时间。",
            "Could not read the file modification time.",
        )
        .into());
    }
    zip::DateTime::from_date_and_time(
        1980 + (date >> 9),
        ((date >> 5) & 15) as u8,
        (date & 31) as u8,
        (time >> 11) as u8,
        ((time >> 5) & 63) as u8,
        ((time & 31) * 2) as u8,
    )
    .map_err(display)
}
