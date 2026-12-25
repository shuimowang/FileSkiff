// The heading and each virtualized row must drop/resize exactly the same
// columns, whichever pane has focus. Widths are in logical pixels.
#[derive(Clone, Copy)]
struct DetailColumns {
    modified: f32,
    kind: f32,
    size: f32,
}
impl DetailColumns {
    fn new(width: f32, browse: bool) -> Self {
        let (modified, kind, size) = if !browse {
            (164., 0., 95.)
        } else if width >= 700. {
            (144., 116., 87.)
        } else if width >= 540. {
            (132., 84., 78.)
        } else if width >= 435. {
            (96., 84., 78.)
        } else if width >= 310. {
            (0., 79., 78.)
        } else if width >= 228. {
            (0., 76., 0.)
        } else {
            (0., 0., 0.)
        };
        Self {
            modified,
            kind,
            size,
        }
    }
    fn date<'a>(&self, value: &'a str) -> &'a str {
        if self.modified < 120. {
            value.split_once(' ').map_or(value, |(date, _)| date)
        } else {
            value
        }
    }
}

impl Browser {
    pub(super) fn detail_row_height(&self) -> f32 {
        let multi = !self.source.is_empty() && self.source != "downloads";
        match (self.session.mode == Mode::Browse, multi) {
            (true, false) => 32.,
            (true, true) => 45.,
            (false, false) => 36.,
            (false, true) => 50.,
        }
    }
}

fn suffix(row: &Row) -> &str {
    if row.dir {
        return "";
    }
    Path::new(&row.name)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
}

// No shell lookups on the render path, including unmounted search results.
// Showing a type must still work when the extension is hidden in the name.
pub(super) fn type_name(row: &Row) -> String {
    if row.dir {
        return t("文件夹", "Folder").into();
    }
    let ext = suffix(row).to_uppercase();
    match ext.as_str() {
        "" => t("文件", "File").into(),
        "LNK" => t("快捷方式", "Shortcut").into(),
        "URL" => t("Internet 快捷方式", "Internet shortcut").into(),
        "EXE" => t("应用程序", "Application").into(),
        "MP4" | "M4V" | "MOV" | "AVI" | "MKV" | "WMV" | "WEBM" | "MPG" | "MPEG" | "FLV" | "3GP" => {
            crate::i18n::fmt!("{ext} 视频","{ext} video";ext)
        }
        "MP3" | "FLAC" | "WAV" | "OGG" | "M4A" | "WMA" | "AAC" | "OPUS" => {
            crate::i18n::fmt!("{ext} 音频","{ext} audio";ext)
        }
        "BMP" | "PNG" | "JPEG" | "JPG" | "GIF" | "SVG" | "ICO" | "WEBP" | "HEIC" | "AVIF"
        | "TIF" | "TIFF" => crate::i18n::fmt!("{ext} 图片","{ext} image";ext),
        "ZIP" | "7Z" | "RAR" | "TAR" | "GZ" | "XZ" | "BZ2" => {
            crate::i18n::fmt!("{ext} 压缩包","{ext} archive";ext)
        }
        _ => crate::i18n::fmt!("{ext} 文件","{ext} file";ext),
    }
}

// Cache each key once per user-initiated sort. Preserve natural filename order
// for ties, and keep directories together regardless of direction.
pub(super) fn order_by_type(shown: &mut [usize], rows: &[Row], descending: bool) {
    let key = |&i: &usize| suffix(&rows[i]).to_uppercase();
    if descending {
        shown.sort_by_cached_key(|idx| (!rows[*idx].dir, std::cmp::Reverse(key(idx))));
    } else {
        shown.sort_by_cached_key(|idx| (!rows[*idx].dir, key(idx)));
    }
}

#[cfg(test)]
mod detail_tests {
    use super::{DetailColumns, Row, order_by_type, suffix};
    #[test]
    fn widths_keep_space_for_the_name_and_compact_date() {
        for w in [228., 309., 310., 400., 435., 540., 700., 1200.] {
            let cols = DetailColumns::new(w, true);
            assert!(w - cols.modified - cols.kind - cols.size >= 150.);
            assert!(cols.kind > 0.);
        }
        assert_eq!(
            DetailColumns::new(450., true).date("2026-01-03 18:30"),
            "2026-01-03"
        );
        assert_eq!(
            DetailColumns::new(800., true).date("2026-01-03 18:30"),
            "2026-01-03 18:30"
        );
        assert_eq!(DetailColumns::new(750., false).kind, 0.);
    }
    #[test]
    fn type_groups_do_not_depend_on_extension_visibility() {
        let mut rows = vec![Row::folder("notes.log".into())];
        for name in ["a.TXT", "b.mp4", "c.txt", "d.tar.gz", ".gitignore"] {
            let mut file = Row::folder(name.into());
            file.dir = false;
            rows.push(file);
        }
        assert_eq!(suffix(&rows[0]), "");
        assert_eq!(suffix(&rows[5]), "");
        let mut ids: Vec<_> = (0..rows.len()).collect();
        order_by_type(&mut ids, &rows, false);
        assert_eq!(ids, [0, 5, 4, 2, 1, 3]);
        order_by_type(&mut ids, &rows, true);
        assert_eq!(ids, [0, 1, 3, 2, 4, 5]);
    }
}
