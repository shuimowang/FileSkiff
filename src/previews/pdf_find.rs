//! Page text and search run only in the disposable preview worker. Generic IFilter
//! chunks have no page semantics. Accept only the system PDF filter when
//! it passes a blank-page probe AND agrees with WinRT on the entire file.
use crate::i18n::t;
use serde_json::{Value, json};
use std::{ffi::c_void, ptr::null_mut, sync::OnceLock};
use windows::{
    Win32::{
        Storage::IndexServer::{
            CHUNK_NO_BREAK, CHUNK_TEXT, CHUNK_VALUE, FILTER_E_END_OF_CHUNKS, FILTER_E_NO_MORE_TEXT,
            FILTER_S_LAST_TEXT, IFILTER_INIT_APPLY_INDEX_ATTRIBUTES, IFILTER_INIT_DISABLE_EMBEDDED,
            IFILTER_INIT_INDEXING_ONLY, IFilter, STAT_CHUNK,
        },
        System::{
            Com::{IClassFactory, IPersistStream, StructuredStorage::PRSPEC_PROPID},
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::Shell::SHCreateMemStream,
    },
    core::{GUID, HRESULT, Interface, PWSTR},
};
use windows_sys::Win32::{
    Foundation::FreeLibrary,
    System::{
        LibraryLoader::{
            GetModuleFileNameW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        SystemInformation::GetSystemDirectoryW,
    },
};

const MAX_PAGES: u32 = 10_000;
const PAGE_UNITS: usize = 1024 * 1024;
const TOTAL_UNITS: usize = 8 * PAGE_UNITS;
const RESULT_PAGES: usize = 500;

fn unavailable() -> String {
    t(
        "无法可靠定位此 PDF 的文字页，请用默认程序打开。",
        "Could not verify the text pages of this PDF. Open it in the default app.",
    )
    .into()
}

fn too_large() -> String {
    t(
        "PDF 文字量过大，请用默认程序打开。",
        "This PDF exceeds the text limit. Open it in the default app.",
    )
    .into()
}

pub(super) fn validate_query(query: &str) -> Result<(), String> {
    let q = query.trim();
    if q.is_empty()
        || q.chars().take(129).count() > 128
        || q.contains('\0')
        || q.chars().all(|c| c.is_control() || c.is_whitespace())
    {
        return Err(t(
            "请输入 1 到 128 个字符。",
            "Enter between 1 and 128 characters.",
        )
        .into());
    }
    Ok(())
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

type ClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

fn system_entry() -> Option<ClassObject> {
    // Never resolve .pdf associations or third-party COM registrations.
    // The path comes from the OS, not the environment or the document.
    let mut path = vec![0u16; 32_768];
    let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if n == 0 || n >= path.len() {
        return None;
    }
    path.truncate(n);
    path.extend(r"\Windows.Data.Pdf.dll".encode_utf16());
    path.push(0);
    unsafe {
        let dll = LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if dll.is_null() {
            return None;
        }
        let mut actual = vec![0u16; 32_768];
        let len = GetModuleFileNameW(dll, actual.as_mut_ptr(), actual.len() as u32) as usize;
        let proc = GetProcAddress(dll, c"DllGetClassObject".as_ptr().cast());
        if len + 1 != path.len()
            || len >= actual.len()
            || !String::from_utf16_lossy(&actual[..len])
                .eq_ignore_ascii_case(&String::from_utf16_lossy(&path[..len]))
            || proc.is_none()
        {
            FreeLibrary(dll);
            return None;
        }
        // Keep one module reference until this single-use worker exits.
        // Only the fixed system entry point is cached, never COM objects.
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            ClassObject,
        >(proc?))
    }
}

fn factory() -> Result<IClassFactory, String> {
    static ENTRY: OnceLock<Option<ClassObject>> = OnceLock::new();
    const PDF_FILTER: GUID = GUID::from_u128(0x6c337b26_3e38_4f98_813b_fba18bab64f5);
    let create = ENTRY.get_or_init(system_entry).ok_or_else(unavailable)?;
    let mut result = null_mut();
    // The in-process class factory comes directly from the checked module.
    unsafe {
        let hr = create(&PDF_FILTER, &IClassFactory::IID, &mut result);
        if hr.is_err() || result.is_null() {
            return Err(unavailable());
        }
        Ok(IClassFactory::from_raw(result))
    }
}

// SHCreateMemStream copies the input. No filesystem path, external links
// or embedded documents are passed to the filter. Reject truncated text,
// malformed UTF-16, non-content chunks and page-count mismatches.
fn pages(
    factory: &IClassFactory,
    bytes: &[u8],
    count: u32,
    mut visit: impl FnMut(u32, &str),
) -> Result<(), String> {
    const STORAGE: GUID = GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac);
    const PID_STG_CONTENTS: u32 = 19;
    let stream = unsafe { SHCreateMemStream(Some(bytes)) }.ok_or_else(unavailable)?;
    let filter: IFilter = unsafe { factory.CreateInstance(None) }.map_err(|_| unavailable())?;
    let input: IPersistStream = filter.cast().map_err(|_| unavailable())?;
    unsafe { input.Load(&stream) }.map_err(|_| unavailable())?;
    let mode = IFILTER_INIT_DISABLE_EMBEDDED.0
        | IFILTER_INIT_INDEXING_ONLY.0
        | IFILTER_INIT_APPLY_INDEX_ATTRIBUTES.0;
    let mut flags = 0;
    if unsafe { filter.Init(mode as u32, &[], &mut flags) } != 0 {
        return Err(unavailable());
    }
    let (mut page, mut last, mut budget) = (0, 0, TOTAL_UNITS);
    let mut buffer = [0u16; 4096];
    let mut encoded = Vec::new();
    for _ in 0..count + 64 {
        let mut chunk = STAT_CHUNK::default();
        let hr = unsafe { filter.GetChunk(&mut chunk) };
        if hr == FILTER_E_END_OF_CHUNKS.0 {
            return if page == count {
                Ok(())
            } else {
                Err(unavailable())
            };
        }
        if hr != 0 || chunk.idChunk <= last {
            return Err(unavailable());
        }
        last = chunk.idChunk;
        if page == 0 && chunk.flags == CHUNK_VALUE {
            continue;
        }
        let prop = &chunk.attribute.psProperty;
        if page >= count
            || chunk.flags != CHUNK_TEXT
            || chunk.breakType != CHUNK_NO_BREAK
            || chunk.attribute.guidPropSet != STORAGE
            || prop.ulKind != PRSPEC_PROPID
            || unsafe { prop.Anonymous.propid } != PID_STG_CONTENTS
            || chunk.idChunkSource != 0
            || chunk.cwcStartSource != 0
        {
            return Err(unavailable());
        }
        let length = chunk.cwcLenSource as usize;
        if length > PAGE_UNITS || length > budget {
            return Err(too_large());
        }
        budget -= length;
        encoded.clear();
        loop {
            let mut units = (buffer.len() - 1) as u32;
            let hr = unsafe { filter.GetText(&mut units, PWSTR(buffer.as_mut_ptr())) };
            if hr == FILTER_E_NO_MORE_TEXT.0 {
                break;
            }
            let n = units as usize;
            if (hr != 0 && hr != FILTER_S_LAST_TEXT.0)
                || n == 0
                || n >= buffer.len()
                || encoded.len() + n > length
            {
                return Err(unavailable());
            }
            encoded.extend_from_slice(&buffer[..n]);
            if hr == FILTER_S_LAST_TEXT.0 {
                break;
            }
        }
        if encoded.len() != length {
            return Err(unavailable());
        }
        let text = String::from_utf16(&encoded).map_err(|_| unavailable())?;
        visit(page, &text);
        page += 1;
    }
    Err(unavailable())
}

// A filter that omits blanks, splits by paragraph or merges pages cannot
// provide a page number. Test its behavior in this same decoder process.
fn probe_pdf() -> String {
    use std::fmt::Write;
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    let mut object = |body: &str| {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{body}\nendobj", offsets.len()).unwrap();
    };
    object("<< /Type /Catalog /Pages 2 0 R >>");
    object("<< /Type /Pages /Count 3 /Kids [4 0 R 6 0 R 8 0 R] >>");
    object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
    for (id, content) in [
        (
            5,
            "BT /F1 12 Tf 20 180 Td (North) Tj ET\nBT /F1 12 Tf 20 40 Td (Harbor) Tj ET\n",
        ),
        (7, ""),
        (9, "BT /F1 12 Tf 20 90 Td (South) Tj ET\n"),
    ] {
        object(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 240] /Resources << /Font << /F1 3 0 R >> >> /Contents {id} 0 R >>"
        ));
        object(&format!(
            "<< /Length {} >>\nstream\n{content}endstream",
            content.len()
        ));
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 10\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        pdf,
        "trailer\n<< /Root 1 0 R /Size 10 >>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    pdf
}

fn han(c: char) -> bool {
    matches!(c as u32,0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

// Some PDFs position each Han glyph separately. The filter often
// inserts spaces between these glyphs even when the printed word has none.
fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut space, mut was_han) = (false, false);
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        let is_han = han(c);
        if space && !(was_han && is_han) {
            out.push(' ');
        }
        space = false;
        out.push(c);
        was_han = is_han;
    }
    out
}

fn snippet(text: &str, offset: usize, length: usize) -> (String, usize, usize) {
    // Find the complete source characters covering the lowercase UTF-8 hit.
    // Return UTF-16 offsets into the displayed snippet for JS String.slice.
    let (mut bytes, mut before, mut through) = (0, 0usize, 0usize);
    for c in text.chars() {
        bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        through += 1;
        if bytes <= offset {
            before = through;
        }
        if bytes >= offset + length {
            break;
        }
    }
    let shown = (through - before).min(94);
    let lead = before.min(28).min(94 - shown);
    let start = before - lead;
    let mut chars = text.chars().skip(start);
    let mut out = String::new();
    if start != 0 {
        out.push('…');
    }
    out.extend(chars.by_ref().take(lead));
    let match_start = out.encode_utf16().count();
    out.extend(chars.by_ref().take(shown));
    let match_end = out.encode_utf16().count();
    out.extend(chars.by_ref().take(94 - lead - shown));
    if chars.next().is_some() {
        out.push('…');
    }
    (out, match_start, match_end)
}

#[derive(Default)]
struct Matches {
    entries: Vec<Value>,
    pages: usize,
    total: usize,
    has_text: bool,
}

impl Matches {
    fn add(&mut self, page: u32, text: &str, needle: &str) {
        let text = normalize(text);
        if text.is_empty() {
            return;
        }
        self.has_text = true;
        let lower = text.to_lowercase();
        let mut hits = lower.match_indices(needle);
        let Some((first, _)) = hits.next() else {
            return;
        };
        let count = 1 + hits.count();
        self.total += count;
        self.pages += 1;
        if self.entries.len() < RESULT_PAGES {
            let (snippet, start, end) = snippet(&text, first, needle.len());
            self.entries.push(json!({
                "page":page,"snippet":snippet,"count":count,"matchStart":start,"matchEnd":end
            }));
        }
    }

    fn view(self) -> Value {
        json!({
            "kind":"pdfMatches","total":self.total,"matchedPages":self.pages,
            "limited":self.pages>self.entries.len(),"hasText":self.has_text,"entries":self.entries
        })
    }
}

fn verified_pages(bytes: &[u8], count: u32, visit: impl FnMut(u32, &str)) -> Result<(), String> {
    if count == 0 || bytes.is_empty() {
        return Err(unavailable());
    }
    if count > MAX_PAGES || bytes.len() as u64 > super::PDF_CAP {
        return Err(too_large());
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| unavailable())?;
    let _apartment = Apartment;
    let factory = factory()?;
    let mut probe = Vec::new();
    pages(&factory, probe_pdf().as_bytes(), 3, |_, raw| {
        probe.push(normalize(raw))
    })?;
    if probe != ["North Harbor", "", "South"] {
        return Err(unavailable());
    }
    pages(&factory, bytes, count, visit)
}

pub(super) fn search(bytes: &[u8], query: &str, count: u32) -> Result<Value, String> {
    validate_query(query)?;
    let needle = normalize(query).to_lowercase();
    let mut result = Matches::default();
    verified_pages(bytes, count, |page, text| result.add(page, text, &needle))?;
    Ok(result.view())
}

// Unlike search normalization, keep indentation, tabs, line breaks and the
// filter's original spelling. Whitespace-only pages have no text to copy.
fn readable(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                '\n'
            }
            '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => '\n',
            '\t' => '\t',
            c if c.is_control() => ' ',
            c => c,
        });
    }
    out.truncate(out.trim_end().len());
    out
}

pub(super) fn page_text(bytes: &[u8], page: u32, count: u32) -> Result<Value, String> {
    if page >= count {
        return Err(t("PDF 页码超出范围。", "PDF page out of range.").into());
    }
    let mut text = String::new();
    // Retain only this page, but do not return it until all chunks agree
    // with the system page count, including any blanks after the target.
    verified_pages(bytes, count, |n, raw| {
        if n == page {
            text = readable(raw);
        }
    })?;
    let mut result = json!({"kind":"pdfText","page":page});
    result["text"] = text.into();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_filter_checks_blank_pages_and_count_before_reporting() {
        let pdf = probe_pdf();
        let hits = search(pdf.as_bytes(), "sOuTh", 3).unwrap();
        assert_eq!(
            hits["entries"],
            json!([{"page":2,"snippet":"South","count":1,"matchStart":0,"matchEnd":5}])
        );
        assert_eq!(hits["hasText"], true);
        assert_eq!(hits["total"], 1);
        assert_eq!(hits["limited"], false);
        assert!(search(pdf.as_bytes(), "North", 2).is_err());
        assert!(search(pdf.as_bytes(), "North", 4).is_err());
    }

    #[test]
    fn current_page_text_preserves_lines_and_verifies_blank_pages() {
        let pdf = probe_pdf();
        let bytes = pdf.as_bytes();
        let first = page_text(bytes, 0, 3).unwrap();
        assert_eq!(normalize(first["text"].as_str().unwrap()), "North Harbor");
        assert_eq!(
            page_text(bytes, 1, 3).unwrap(),
            json!({"kind":"pdfText","page":1,"text":""})
        );
        assert_eq!(
            page_text(bytes, 2, 3).unwrap()["text"]
                .as_str()
                .unwrap()
                .trim(),
            "South"
        );
        assert!(page_text(bytes, 3, 3).is_err());
        assert!(page_text(bytes, 0, 2).is_err());
        assert!(page_text(bytes, 0, MAX_PAGES + 1).is_err());
        assert_eq!(
            readable("  A\tB\r\n海 岛\rC\u{2028}D\n"),
            "  A\tB\n海 岛\nC\nD"
        );
        assert_eq!(readable(" \t\r\n"), "");
    }

    #[test]
    fn match_offsets_select_the_original_utf16_span_after_case_expansion() {
        let mut matches = Matches::default();
        matches.add(0, "🌊İ 海 岛  ÉCOLE!", "海岛 école");
        let result = matches.view();
        let row = &result["entries"][0];
        assert_eq!(row["matchStart"], 4);
        assert_eq!(row["matchEnd"], 12);
        let units = row["snippet"]
            .as_str()
            .unwrap()
            .encode_utf16()
            .collect::<Vec<_>>();
        assert_eq!(String::from_utf16(&units[4..12]).unwrap(), "海岛 ÉCOLE");
    }

    #[test]
    fn validation_and_empty_text_are_distinct_from_no_hits() {
        for s in ["", "  \t\n", "\0", "a\0b", "\u{001a}"] {
            assert!(validate_query(s).is_err());
        }
        assert!(validate_query(&"华".repeat(128)).is_ok());
        assert!(validate_query(&"华".repeat(129)).is_err());
        assert!(search(b"x", "test", 0).is_err());
        assert!(search(b"x", "test", MAX_PAGES + 1).is_err());
        let mut rows = Matches::default();
        rows.add(0, "  \n ", "north");
        assert!(!rows.has_text);
        rows.add(1, "South", "north");
        assert!(rows.has_text);
        assert_eq!(rows.total, 0);
    }

    #[test]
    fn latin_case_and_spaced_han_preserve_snippets_without_crossing_pages() {
        let mut rows = Matches::default();
        let needle = normalize("海岛 ÉCOLE").to_lowercase();
        rows.add(0, "海", &needle);
        rows.add(1, "岛 école", &needle);
        rows.add(2, "海 岛  École、海岛\téCOLE", &needle);
        let result = rows.view();
        assert_eq!(
            result["entries"],
            json!([{"page":2,"snippet":"海岛 École、海岛 éCOLE","count":2,"matchStart":0,"matchEnd":8}])
        );
        assert_eq!(result["matchedPages"], 1);
        assert_eq!(result["total"], 2);
    }

    #[test]
    fn result_limit_keeps_true_totals_and_codepoint_boundaries() {
        let mut rows = Matches::default();
        let text = format!("{} North North {}", "İ🌊".repeat(62), "岸".repeat(120));
        for page in 0..512 {
            rows.add(page, &text, "north");
        }
        let result = rows.view();
        let entries = result["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 500);
        assert_eq!(entries[499]["page"], 499);
        let snippet = entries[0]["snippet"].as_str().unwrap();
        assert!(snippet.chars().count() <= 96);
        assert!(snippet.contains("North North"));
        assert_eq!(result["total"], 1024);
        assert_eq!(result["matchedPages"], 512);
        assert_eq!(result["limited"], true);
    }
}
