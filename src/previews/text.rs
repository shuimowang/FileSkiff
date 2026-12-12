use super::{external, is_text, read_prefix};
use crate::{files::identity, i18n::t};
use encoding_rs::{Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE};
use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity, events::Event};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{BufReader, Read, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows::{
    Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW},
    core::PCWSTR,
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE},
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FileDispositionInfo,
        SetFileInformationByHandle,
    },
};

const EDIT_CAP: u64 = 256 * 1024;
const COPY_CAP: u64 = 32 * 1024 * 1024;
const WORD_CAP: u64 = 12 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Codec {
    Standard(&'static Encoding),
    Utf32(bool),
}

impl Codec {
    fn name(self) -> &'static str {
        match self {
            Self::Standard(encoding) => encoding.name(),
            Self::Utf32(true) => "UTF-32LE",
            Self::Utf32(false) => "UTF-32BE",
        }
    }
}

struct Decoded {
    text: String,
    codec: Codec,
    bom_len: usize,
    valid: bool,
}

pub fn preview(ext: &str, input: &[u8], cap: u64, source: Option<(&Path, &File)>) -> Value {
    let truncated = input.len() as u64 > cap;
    let bytes = &input[..input.len().min(cap as usize)];
    let doc = decode(bytes, truncated);
    if looks_binary(&doc.text) {
        return external(t(
            "检测到二进制内容，请用默认程序打开。",
            "This file contains binary data. Open it in its default app.",
        ));
    }
    let is_web = matches!(ext, "html" | "htm" | "svg");
    let edit_token = source
        .filter(|_| !truncated && doc.valid && bytes.len() as u64 <= EDIT_CAP)
        .and_then(|(path, file)| revision(path, file, bytes));
    json!({
        "kind":if is_web { "web" } else { "text" },
        "webType":if ext == "svg" {"svg"} else {"html"},
        "text":doc.text,"encoding":doc.codec.name(),"truncated":truncated,"editToken":edit_token,
        "canCopy":source.is_some()
    })
}

fn decode(input: &[u8], truncated: bool) -> Decoded {
    if input.starts_with(&[0xff, 0xfe, 0, 0]) || input.starts_with(&[0, 0, 0xfe, 0xff]) {
        let little = input[0] != 0;
        let mut chars = (&input[4..]).chunks_exact(4);
        let mut ok = true;
        let text = chars
            .by_ref()
            .map(|p| {
                let unit: [u8; 4] = p.try_into().expect("four bytes");
                let value = if little {
                    u32::from_le_bytes(unit)
                } else {
                    u32::from_be_bytes(unit)
                };
                char::from_u32(value).unwrap_or_else(|| {
                    ok = false;
                    '\u{fffd}'
                })
            })
            .collect();
        return Decoded {
            text,
            codec: Codec::Utf32(little),
            bom_len: 4,
            valid: ok && (truncated || chars.remainder().is_empty()),
        };
    }
    if let Some((encoding, bom_len)) = Encoding::for_bom(input) {
        let value = &input[bom_len..];
        let value = if truncated && std::ptr::eq(encoding, UTF_8) {
            match std::str::from_utf8(value) {
                Err(error) if error.error_len().is_none() => &value[..error.valid_up_to()],
                _ => value,
            }
        } else if truncated
            && (std::ptr::eq(encoding, UTF_16LE) || std::ptr::eq(encoding, UTF_16BE))
        {
            &value[..value.len() & !1]
        } else {
            value
        };
        let (text, errors) = encoding.decode_without_bom_handling(value);
        return Decoded {
            text: text.into_owned(),
            codec: Codec::Standard(encoding),
            bom_len,
            valid: !errors,
        };
    }
    if let Ok(text) = std::str::from_utf8(input) {
        return Decoded {
            text: text.into(),
            codec: Codec::Standard(UTF_8),
            bom_len: 0,
            valid: true,
        };
    }
    if truncated {
        if let Err(error) = std::str::from_utf8(input) {
            if error.error_len().is_none() {
                let text = String::from_utf8_lossy(&input[..error.valid_up_to()]).into_owned();
                return Decoded {
                    text,
                    codec: Codec::Standard(UTF_8),
                    bom_len: 0,
                    valid: true,
                };
            }
        }
    }
    let (text, errors) = GB18030.decode_without_bom_handling(input);
    Decoded {
        text: text.into_owned(),
        codec: Codec::Standard(GB18030),
        bom_len: 0,
        valid: !errors,
    }
}

fn looks_binary(text: &str) -> bool {
    let mut controls = 0;
    let mut size = 0;
    for ch in text.chars().take(8192) {
        size += 1;
        if ch == '\0' {
            return true;
        }
        if ch.is_control() && !matches!(ch, '\r' | '\n' | '\t' | '\u{000C}') {
            controls += 1;
        }
    }
    controls > 2 && controls > size / 32
}

fn changed() -> String {
    t(
        "文件已变化，重新打开预览再编辑。",
        "This file has changed. Reopen the preview before editing.",
    )
    .into()
}

// A content hash alone authorizes a different file containing the same
// bytes. Bind the path, file identity and change stamp to the bytes read
// through this very handle. Unverifiable files still support read-only preview.
fn revision(path: &Path, file: &File, bytes: &[u8]) -> Option<String> {
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.permissions().readonly()
        || meta.len() != bytes.len() as u64
        || !identity::local(path)
        || path.file_name()?.encode_wide().any(|c| c == b':' as u16)
    {
        return None;
    }
    identity::canonical(path)?;
    let id = identity::stable(file)?;
    let mut hash = Sha256::new();
    hash.update(id.fingerprint());
    hash.update(identity::change_time(file)?.to_le_bytes());
    hash.update(meta.len().to_le_bytes());
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(bytes);
    Some(format!("{:x}", hash.finalize()))
}

fn editable_file(path: &Path) -> bool {
    let ext = super::extension(path);
    is_text(path, &ext)
}

pub fn copy_text(path: &str) -> Result<(), String> {
    let path = Path::new(path);
    if !editable_file(path) {
        return Err(t(
            "此文件格式不支持复制正文。",
            "Copying text is unavailable for this format.",
        )
        .into());
    }
    let bytes = read_prefix(File::open(path).map_err(|e| e.to_string())?, COPY_CAP)?;
    if bytes.len() as u64 > COPY_CAP {
        return Err(t(
            "文件超过 32 MiB 的全文复制上限。",
            "This file exceeds the 32 MiB limit for copying all text.",
        )
        .into());
    }
    let decoded = decode(&bytes, false);
    if looks_binary(&decoded.text) {
        return Err(t("检测到二进制内容。", "This file contains binary data.").into());
    }
    crate::files::copy_text(&decoded.text)
}

// Only accept a freshly created staging file here, never the user's handle.
// Unlike FILE_FLAG_DELETE_ON_CLOSE this disposition can be cleared before
// handing the completed, flushed replacement to ReplaceFileW.
fn discard_on_close(temp: &tempfile::NamedTempFile, enabled: bool) -> bool {
    let info = FILE_DISPOSITION_INFO {
        DeleteFile: enabled,
    };
    unsafe {
        SetFileInformationByHandle(
            temp.as_file().as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        ) != 0
    }
}

fn new_stage(parent: &Path, request_delete: bool) -> std::io::Result<tempfile::NamedTempFile> {
    let access = GENERIC_READ | GENERIC_WRITE | if request_delete { DELETE } else { 0 };
    tempfile::Builder::new()
        .prefix(".qingyu-edit-")
        .suffix(".tmp")
        .rand_bytes(16)
        .make_in(parent, |p| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .access_mode(access)
                .create_new(true)
                .share_mode(0)
                .open(p)
        })
}

fn stage(parent: &Path, bytes: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    // If the volume or directory denies delete-on-close, use the normal
    // temporary file lifecycle. Never fall back to writing the target in place.
    let mut writer = new_stage(parent, true).or_else(|_| new_stage(parent, false))?;
    let armed = discard_on_close(&writer, true);
    writer.write_all(bytes)?;
    writer.as_file().sync_all()?;
    if armed && !discard_on_close(&writer, false) {
        drop(writer);
        writer = new_stage(parent, false)?;
        writer.write_all(bytes)?;
        writer.as_file().sync_all()?;
    }
    Ok(writer)
}

pub fn save_text(name: &str, expected: &str, value: &str) -> Result<(), String> {
    let path = Path::new(name);
    if !path.is_absolute()
        || !editable_file(path)
        || value.len() as u64 > EDIT_CAP * 3
        || value.contains('\0')
    {
        return Err(t(
            "文本或路径超出可保存的范围。",
            "The text or file path is too long to save.",
        )
        .into());
    }
    if !identity::local(path) {
        return Err(t(
            "此文件需要在默认编辑器中修改。",
            "Open this file in its default editor to make changes.",
        )
        .into());
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| {
            crate::i18n::fmt!(
                "无法锁定原文件：{e}",
                "Could not lock the original file: {e}"; e
            )
        })?;
    // Both saves could otherwise pass the digest check before either one
    // publishes. Never wait behind a different editor or another window.
    file.try_lock().map_err(|_| changed())?;
    let original = read_prefix(&file, EDIT_CAP)?;
    if original.len() as u64 > EDIT_CAP
        || revision(path, &file, &original).as_deref() != Some(expected)
    {
        return Err(changed());
    }
    let decoded = decode(&original, false);
    if !decoded.valid || looks_binary(&decoded.text) {
        return Err(t(
            "无法以原编码保存此文件。",
            "Could not save the file in its original encoding.",
        )
        .into());
    }
    let value = preserve_line_ending(value, &decoded.text);
    let mut output = original[..decoded.bom_len].to_vec();
    encode(&mut output, &value, decoded.codec)?;
    if output == original {
        return Ok(());
    }

    let parent = path.parent().ok_or(t(
        "无法获取文件的所在文件夹。",
        "Could not locate the parent folder.",
    ))?;
    let _folder = identity::open(parent, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)
        .map_err(|_| changed())?;
    let anchor = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| changed())?;
    let original_id = identity::identify(&file).ok_or_else(changed)?;
    if identity::identify(&anchor) != Some(original_id) {
        return Err(changed());
    }
    // Stage privately in the same folder. Neither a short write nor a
    // terminated process can truncate the user's original in place.
    let writer = stage(parent, &output).map_err(|e| e.to_string())?;
    let staged_id = identity::identify(writer.as_file()).ok_or_else(changed)?;
    let mut temp = writer.into_temp_path();
    let target: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let revised: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
    if identity::inspect(&temp) != Some(staged_id) {
        temp.disable_cleanup(true);
        return Err(changed());
    }
    if revision(path, &file, &original).as_deref() != Some(expected) {
        return Err(changed());
    }
    // ReplaceFileW needs delete sharing. Release only the extra rename guard,
    // verify the target once more and retain the byte lock through replacement.
    drop(anchor);
    if identity::inspect(path) != Some(original_id) {
        return Err(changed());
    }
    let outcome = unsafe {
        ReplaceFileW(
            PCWSTR(target.as_ptr()),
            PCWSTR(revised.as_ptr()),
            PCWSTR::null(),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )
    }
    .map_err(|e| crate::i18n::fmt!("保存失败：{e}", "Could not save changes: {e}"; e));
    if outcome.is_ok() || identity::inspect(&temp) != Some(staged_id) {
        temp.disable_cleanup(true);
    }
    outcome
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    use std::fs;

    fn token(path: &Path) -> Option<String> {
        super::super::read(path.to_str().unwrap(), false, 0, true, false, false)
            .unwrap()["editToken"].as_str().map(str::to_owned)
    }

    #[test]
    fn temporary_disposition_is_cleared_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("unchanged.txt");
        fs::write(&old, "original").unwrap();
        let temporary = stage(dir.path(), b"complete").unwrap().into_temp_path();
        assert_eq!(fs::read(&temporary).unwrap(), b"complete");
        let mut interrupted = new_stage(dir.path(), true).unwrap();
        if discard_on_close(&interrupted, true) {
            interrupted.write_all(b"partial").unwrap();
            let path = interrupted.path().to_owned();
            // Mimic process termination: only the OS closes the file.
            interrupted.disable_cleanup(true);
            drop(interrupted);
            assert!(!path.exists());
        }
        let mut fallback = new_stage(dir.path(), false).unwrap();
        assert!(!discard_on_close(&fallback, true));
        fallback.write_all(b"fallback").unwrap();
        drop(fallback);
        assert_eq!(fs::read(old).unwrap(), b"original");
    }

    #[test]
    fn identical_content_does_not_authorize_a_different_file() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("draft.txt");
        let sibling = dir.path().join("other.txt");
        fs::write(&original, b"").unwrap();
        fs::write(&sibling, b"").unwrap();
        let before = token(&original).unwrap();
        assert!(save_text(sibling.to_str().unwrap(), &before, "wrong").is_err());
        fs::rename(&original, dir.path().join("parked.txt")).unwrap();
        fs::rename(&sibling, &original).unwrap();
        assert!(save_text(original.to_str().unwrap(), &before, "wrong").is_err());
        assert!(fs::read(&original).unwrap().is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn hard_links_are_read_only_and_a_new_link_invalidates_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "original").unwrap();
        let before = token(&path).unwrap();
        let link = dir.path().join("link.txt");
        fs::hard_link(&path, &link).unwrap();
        assert_eq!(token(&link), None);
        assert!(save_text(path.to_str().unwrap(), &before, "changed").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read(&link).unwrap(), b"original");
    }

    #[test]
    fn one_revision_allows_only_one_concurrent_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("parallel.txt");
        fs::write(&path, "baseline").unwrap();
        let expected = token(&path).unwrap();
        let start = std::sync::Barrier::new(2);
        let save = |word| {
            start.wait();
            save_text(path.to_str().unwrap(), &expected, word)
        };
        std::thread::scope(|scope| {
            let other = scope.spawn(|| save("second"));
            let first = save("first");
            assert_ne!(first.is_ok(), other.join().unwrap().is_ok());
        });
        assert!(matches!(
            fs::read_to_string(&path).unwrap().as_str(),
            "first" | "second"
        ));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

fn preserve_line_ending(value: &str, source: &str) -> String {
    let virtual_value = value.replace("\r\n", "\n").replace('\r', "\n");
    let crlf = source.matches("\r\n").count();
    let lf = source.matches('\n').count();
    if crlf > 0 && crlf * 2 >= lf {
        virtual_value.replace('\n', "\r\n")
    } else if lf == 0 && source.contains('\r') {
        virtual_value.replace('\n', "\r")
    } else {
        virtual_value
    }
}

fn encode(target: &mut Vec<u8>, value: &str, codec: Codec) -> Result<(), String> {
    match codec {
        Codec::Standard(encoding) if std::ptr::eq(encoding, UTF_16LE) => {
            for unit in value.encode_utf16() {
                target.extend_from_slice(&unit.to_le_bytes());
            }
        }
        Codec::Standard(encoding) if std::ptr::eq(encoding, UTF_16BE) => {
            for unit in value.encode_utf16() {
                target.extend_from_slice(&unit.to_be_bytes());
            }
        }
        Codec::Standard(encoding) => {
            let (data, _, errors) = encoding.encode(value);
            if errors {
                return Err(t(
                    "修改后的内容无法用原编码表示。",
                    "The original encoding cannot represent all edited characters.",
                )
                .into());
            }
            target.extend_from_slice(&data);
        }
        Codec::Utf32(little) => {
            for c in value.chars() {
                let unit = c as u32;
                target.extend(if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
        }
    }
    Ok(())
}

pub fn word<R: Read + Seek>(reader: R) -> Result<Value, String> {
    let mut package = archive(reader)?;
    let part = package
        .by_name("word/document.xml")
        .map_err(|_| t("缺少 Word 文档正文。", "The Word document body is missing."))?;
    if part.size() > WORD_CAP {
        return Err(t(
            "Word 正文超过 12 MiB，请用 Word 打开。",
            "The document body exceeds 12 MiB. Open the file in Word.",
        )
        .into());
    }
    let markup = read_prefix(part, WORD_CAP)?;
    if markup.len() as u64 > WORD_CAP {
        return Err(t(
            "Word 正文超过 12 MiB，请用 Word 打开。",
            "The document body exceeds 12 MiB. Open the file in Word.",
        )
        .into());
    }
    let (content, truncated) = word_text(&markup)?;
    let content = if content.trim().is_empty() {
        t(
            "文档中没有可提取的正文。",
            "No text could be extracted from this document.",
        )
    } else {
        content.trim_end()
    };
    Ok(
        json!({"kind":"text","text":content,"encoding":t("Word 正文", "Word document text"),"truncated":truncated}),
    )
}

fn word_text(markup: &[u8]) -> Result<(String, bool), String> {
    const MAX: usize = 65000;
    let mut doc = Reader::from_reader(BufReader::new(markup));
    let mut event = Vec::new();
    let mut output = String::new();
    let mut in_text = false;
    while output.len() < MAX {
        match doc.read_event_into(&mut event).map_err(|e| {
            crate::i18n::fmt!(
                "Word 正文 XML 无法读取：{e}",
                "Could not read the Word document XML: {e}"; e
            )
        })? {
            Event::Start(node) => {
                if node.local_name().as_ref() == b"t" {
                    in_text = true;
                }
            }
            Event::Empty(node) => match node.local_name().as_ref() {
                b"tab" => output.push('\t'),
                b"br" | b"cr" => output.push('\n'),
                _ => {}
            },
            Event::End(node) => match node.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => output.push('\n'),
                b"tc" => output.push('\t'),
                b"tr" => output.push('\n'),
                _ => {}
            },
            Event::Text(node) if in_text => output.push_str(
                &node
                    .xml_content(XmlVersion::Implicit1_0)
                    .map_err(|e| e.to_string())?,
            ),
            Event::CData(node) if in_text => output.push_str(
                &node
                    .xml_content(XmlVersion::Implicit1_0)
                    .map_err(|e| e.to_string())?,
            ),
            Event::GeneralRef(node) if in_text => {
                if let Some(value) = node.resolve_char_ref().map_err(|e| e.to_string())? {
                    output.push(value);
                } else {
                    let entity = node.decode().map_err(|e| e.to_string())?;
                    output.push_str(resolve_xml_entity(&entity).ok_or(t(
                        "Word 正文使用了未知 XML 实体。",
                        "The Word document contains an unknown XML entity.",
                    ))?);
                }
            }
            Event::DocType(_) => {
                return Err(t(
                    "Word 正文含有外部实体定义。",
                    "The Word document contains an external entity declaration.",
                )
                .into());
            }
            Event::Eof => break,
            _ => {}
        }
        event.clear();
    }
    let truncated = output.len() >= MAX;
    if output.len() > MAX {
        let mut end = MAX;
        while !output.is_char_boundary(end) {
            end -= 1;
        }
        output.truncate(end);
    }
    Ok((output, truncated))
}

pub fn zip_listing<R: Read + Seek>(reader: R) -> Result<Value, String> {
    let package = archive(reader)?;
    let items: Vec<&str> = package.file_names().take(300).collect();
    Ok(
        json!({"kind":"archive","more":package.len() > items.len(),"items":items,"count":package.len()}),
    )
}

fn archive<R: Read + Seek>(mut reader: R) -> Result<zip::ZipArchive<R>, String> {
    let end = reader.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let extent = end.min(65_557) as usize;
    let mut tail = vec![0; extent];
    reader
        .seek(SeekFrom::End(-(extent as i64)))
        .map_err(|e| e.to_string())?;
    reader.read_exact(&mut tail).map_err(|e| e.to_string())?;
    if extent < 22 {
        return Err(t("无法读取 ZIP 目录。", "Could not read the ZIP directory.").into());
    }
    let (_, fields) = tail
        .windows(22)
        .enumerate()
        .rev()
        .find(|(index, fields)| {
            fields.starts_with(b"PK\x05\x06")
                && index + 22 + u16::from_le_bytes([fields[20], fields[21]]) as usize == extent
        })
        .ok_or(t(
            "无法读取 ZIP 目录。",
            "Could not read the ZIP directory.",
        ))?;
    let count = u16::from_le_bytes([fields[10], fields[11]]);
    let bytes = u32::from_le_bytes([fields[12], fields[13], fields[14], fields[15]]);
    if count > 20000 || bytes > 6 * 1024 * 1024 {
        return Err(t(
            "ZIP 目录超出预览范围。",
            "This ZIP directory is too large to preview.",
        )
        .into());
    }
    reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    zip::ZipArchive::new(reader).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_word_paragraphs_and_entities() {
        let xml = br#"<?xml version="1.0"?><w:document xmlns:w="urn:word"><w:p><w:t>Daily &amp; notes</w:t><w:tab/><w:t>&#x4E2D;</w:t></w:p></w:document>"#;
        let (text, truncated) = word_text(xml).unwrap();
        assert_eq!(text, "Daily & notes\t中\n");
        assert!(!truncated);
    }

    #[test]
    fn preserves_utf16_and_gb18030_bodies() {
        let original = [0xff, 0xfe, b'A', 0x00, 0x2d, 0x4e];
        let document = decode(&original, false);
        assert_eq!(document.text, "A中");
        assert_eq!(document.codec.name(), "UTF-16LE");
        let mut output = original[..document.bom_len].to_vec();
        encode(&mut output, &document.text, document.codec).unwrap();
        assert_eq!(output, original);
        let doc = decode(&[0xd6, 0xd0, 0xce, 0xc4], false);
        assert_eq!(doc.text, "中文");
        assert_eq!(doc.codec.name(), "gb18030");
    }
}
