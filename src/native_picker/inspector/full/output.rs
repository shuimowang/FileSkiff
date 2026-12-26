//! Export local still images through the existing bounded image decoder.
//! Use the original revision and actual page, never the resized GPUI bitmap.
use super::*;
use crate::native_picker::folder_dialog;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Output {
    Copy,
    Save,
}

impl Inspector {
    pub(super) fn can_output_image(&self) -> bool {
        self.full.is_some()
            && self.member.is_none()
            && self.row.is_some()
            && self.page.image.is_some()
            && self.page.picture_stamp.is_some()
    }

    pub(super) fn output_image(&mut self, how: Output, cx: &mut Context<Self>) {
        if self.copying || !self.can_output_image() {
            return;
        }
        let Some(reader) = &mut self.full else { return };
        if reader.pending || reader.turns != reader.wanted_turns {
            return;
        }
        let Some(row) = &self.row else { return };
        let Some(stamp) = self.page.picture_stamp.clone() else {
            return;
        };
        let path = row.path.clone();
        let turns = reader.turns;
        let page = self.page.current;
        let roots = self.roots.clone();
        let epoch = self.epoch.clone();
        let ticket = epoch.load(Ordering::Relaxed);
        let sequence = (how == Output::Copy).then(crate::files::clipboard_sequence);
        self.copy_error = None;
        self.copied = false;
        self.copying = true;
        let lease = Arc::new(folder_dialog::Lease::new());
        let weak = Arc::downgrade(&lease);
        reader.folder_lease = Some(lease);
        reader.output = Some(how);
        reader.saved_path = None;
        cx.notify();
        let work = cx.background_spawn(async move {
            let stale = || epoch.load(Ordering::Relaxed) != ticket;
            if stale() {
                return Ok(None);
            }
            let mut args = json!({"path":path,"stamp":stamp,"page":page,"turns":turns});
            let command = match how {
                Output::Copy => "picture_copy",
                Output::Save => {
                    let folder = Path::new(&path)
                        .parent()
                        .and_then(Path::to_str)
                        .unwrap_or("");
                    let Some(target) = folder_dialog::choose_for(folder, &roots, weak)? else {
                        return Ok(None);
                    };
                    if stale() {
                        return Ok(None);
                    }
                    args["destination"] = Value::String(target);
                    "picture_export"
                }
            };
            let stop = || {
                stale()
                    || sequence.is_some_and(|before| before != crate::files::clipboard_sequence())
            };
            previews::worker::request(command, &args, 0, &stop).map(Some)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                if s.epoch.load(Ordering::Relaxed) != ticket {
                    return;
                }
                s.copying = false;
                let Some(reader) = &mut s.full else { return };
                reader.output = None;
                reader.folder_lease = None;
                match result {
                    Ok(None) => {}
                    Ok(Some(_)) if how == Output::Copy => s.copied = reader.turns == turns,
                    Ok(Some(reply)) => {
                        reader.saved_path = reply["path"].as_str().map(str::to_owned)
                    }
                    Err(msg) => s.copy_error = Some(msg),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
