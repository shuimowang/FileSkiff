//! Virtual archive entries never enter ordinary file or Shell paths.
use super::*;
use crate::archive::{self, Activity};
use std::path::PathBuf;

pub(super) struct MemberSource {
    args: Value,
    home: PathBuf,
}
impl MemberSource {
    pub(super) fn read(
        &self,
        page: usize,
        sheet_stamp: Option<String>,
        renderer: SvgRenderer,
        job: Arc<Activity>,
    ) -> Result<Page, String> {
        let office = sheet_stamp.map(|stamp| json!({"stamp":stamp,"sheet":page,"start":0}));
        let (payload, bytes) = self.payload(page, office, job)?;
        let mut page = Page::from_payload(&payload, renderer, true)?;
        page.media_bytes = bytes;
        if page.lines.is_empty()
            && page.image.is_none()
            && page.text.is_none()
            && page.media_bytes.is_none()
            && page.grid.is_none()
        {
            return Err(t(
                "此格式可解压后用默认程序打开。",
                "Extract this entry and open it in its default app.",
            )
            .to_owned());
        }
        Ok(page)
    }
    pub(super) fn payload(
        &self,
        page: usize,
        office: Option<Value>,
        job: Arc<Activity>,
    ) -> Result<(Value, Option<Vec<u8>>), String> {
        let mut args = self.args.clone();
        args["page"] = json!(page);
        if let Some(office) = office {
            args["office"] = office;
        }
        let _guard = if args["shelf"].is_object() {
            Some(crate::shelf::hold(
                &args,
                &[args["path"].as_str().unwrap_or_default().to_owned()],
            )?)
        } else {
            None
        };
        let (mut output, bytes) = archive::inspect_member(&args, &self.home, job).map_err(|e| {
            if e.starts_with("ARCHIVE_PASSWORD_") {
                e.split_once(':')
                    .map_or(e.as_str(), |(_, v)| v.trim())
                    .to_owned()
            } else {
                e
            }
        })?;
        Ok((output["preview"].take(), bytes))
    }
}

impl Inspector {
    pub(in super::super) fn for_member(
        row: Row,
        dark: bool,
        autoplay: bool,
        args: Value,
        home: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut s = Self::new_full(dark, vec![], cx);
        let supported = previews::supports_member(&row.name);
        s.autoplay = autoplay;
        s.row = Some(row);
        s.member = Some(Arc::new(MemberSource { args, home }));
        if supported {
            s.fetch(0, None, cx)
        } else {
            s.error = Some(
                t(
                    "此格式可解压后用默认程序打开。",
                    "Extract this entry and open it in its default app.",
                )
                .to_owned(),
            );
        }
        cx.on_release(|i, cx| {
            if let Some(image) = i.page.image.take() {
                cx.drop_image(image, None);
            }
            if let Some(bitmap) = i.full.as_mut().and_then(|f| f.rotated.take()) {
                cx.drop_image(bitmap, None);
            }
        })
        .detach();
        s
    }
}
