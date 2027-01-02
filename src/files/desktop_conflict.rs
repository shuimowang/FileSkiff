//! Desktop transfers run outside the main window's task centre. Resolve
//! collisions on the transfer worker, before publishing any of the batch.
use super::{copying, identity, path_key, transfer_control::describe, wide};
use crate::i18n::t;
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_READONLY, FILE_DISPOSITION_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_TRAVERSE, FileDispositionInfo, SetFileInformationByHandle,
    },
    UI::Controls::*,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum Choice {
    Replace,
    Keep,
    Skip,
    Cancel,
}
pub(super) type Prompt = fn(&Question<'_>) -> (Choice, bool);
pub(super) struct Question<'a> {
    pub source: &'a Path,
    pub target: &'a Path,
    pub existing: Option<&'a fs::Metadata>,
    pub can_replace: bool,
    pub repeated: bool,
    pub moving: bool,
    pub batch: bool,
}
// Replace-all on shortcuts must not authorize overwriting a regular file,
// nor should a second source with the same name overwrite the first.
pub(super) struct Batch {
    prompt: Prompt,
    moving: bool,
    multiple: bool,
    choices: [Option<Choice>; 3],
    pub replacements: Vec<Replacement>,
    pub numbered: HashSet<String>,
}
fn shortcut(p: &Path) -> bool {
    p.extension().is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
}
impl Batch {
    pub fn new(prompt: Prompt, moving: bool, multiple: bool) -> Self {
        Self {
            prompt,
            moving,
            multiple,
            choices: [None; 3],
            replacements: vec![],
            numbered: HashSet::new(),
        }
    }
    pub fn decide(
        &mut self,
        source: &Path,
        target: &Path,
        existing: Option<&fs::Metadata>,
        repeated: bool,
        parent: Option<identity::Identity>,
    ) -> Result<Choice, String> {
        // An in-place copy explicitly asks for a duplicate. Never offer to
        // replace the source itself, including through another folder alias.
        if !self.moving
            && !repeated
            && source.parent().is_some_and(|p| {
                target
                    .parent()
                    .is_some_and(|to| path_key(p) == path_key(to))
                    || (parent.is_some() && identity::inspect(p) == parent)
            })
        {
            self.numbered.insert(path_key(source));
            return Ok(Choice::Keep);
        }
        let replacement = if !repeated && existing.is_some() {
            Replacement::capture(source, target, self.moving)
        } else {
            None
        };
        let can_replace = replacement.is_some();
        let kind = if !can_replace {
            2
        } else if shortcut(target) {
            1
        } else {
            0
        };
        let choice = self.choices[kind].unwrap_or_else(|| {
            let (choice, all) = (self.prompt)(&Question {
                source,
                target,
                existing,
                can_replace,
                repeated,
                moving: self.moving,
                batch: self.multiple,
            });
            if self.multiple && all {
                self.choices[kind] = Some(choice);
            }
            choice
        });
        match choice {
            Choice::Replace => self.replacements.push(replacement.ok_or_else(stale)?),
            Choice::Keep => {
                self.numbered.insert(path_key(source));
            }
            _ => {}
        }
        Ok(choice)
    }
}
const REPLACE: i32 = 100;
const KEEP: i32 = 101;
const SKIP: i32 = 102;

pub(super) fn ask(q: &Question<'_>) -> (Choice, bool) {
    let name = q.target.file_name().unwrap_or_default().to_string_lossy();
    let title = wide(if q.moving {
        t("移动时遇到同名项目", "Move conflict")
    } else {
        t("复制时遇到同名项目", "Copy conflict")
    });
    let heading = wide(if q.repeated {
        crate::i18n::fmt!("本次操作中已有“{name}”","This batch already contains “{name}”";name)
    } else {
        crate::i18n::fmt!("目标文件夹已有“{name}”","“{name}” already exists at the destination";name)
    });
    let shortcut = shortcut(q.target);
    let from = fs::symlink_metadata(q.source)
        .as_ref()
        .map(describe)
        .unwrap_or_default();
    let to = q.existing.map(describe).unwrap_or_default();
    let note = if q.repeated {
        t(
            "同一批次的同名项目不能互相覆盖。",
            "Items in the same batch cannot overwrite each other.",
        )
    } else if !q.can_replace {
        t(
            "无法安全替换此项目。可以保留两者或跳过。",
            "This item cannot be safely replaced. Keep both or skip it.",
        )
    } else if shortcut {
        t(
            "只替换快捷方式，不会更改它指向的程序或文件。",
            "Only the shortcut will be replaced. Its target will not be changed.",
        )
    } else {
        t(
            "替换会覆盖目标中的原文件。",
            "Replacing will overwrite the existing file.",
        )
    };
    let body = wide(format!(
        "{}   {}\n{}\n\n{}   {}\n{}\n\n{}",
        t("来源", "Source"),
        from,
        q.source.parent().unwrap_or(q.source).display(),
        t("目标", "Destination"),
        to,
        q.target.parent().unwrap_or(q.target).display(),
        note
    ));
    let mut labels = Vec::with_capacity(3);
    if q.can_replace {
        labels.push((
            REPLACE,
            wide(if shortcut {
                t(
                    "替换目标中的快捷方式",
                    "Replace the shortcut in the destination",
                )
            } else {
                t("替换目标中的文件", "Replace the file in the destination")
            }),
        ));
    }
    labels.push((
        KEEP,
        wide(t(
            "保留两者\n自动为传入的项目改名",
            "Keep both\nRename the incoming item automatically",
        )),
    ));
    labels.push((SKIP, wide(t("跳过此项目", "Skip this item"))));
    let buttons = labels
        .iter()
        .map(|(id, s)| TASKDIALOG_BUTTON {
            nButtonID: *id,
            pszButtonText: s.as_ptr(),
        })
        .collect::<Vec<_>>();
    let all = wide(t(
        "对本次其余同类冲突执行相同操作",
        "Do the same for remaining conflicts of this kind",
    ));
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: title.as_ptr(),
        pszMainInstruction: heading.as_ptr(),
        pszContent: body.as_ptr(),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: windows_sys::Win32::UI::WindowsAndMessaging::IDCANCEL,
        pszVerificationText: if q.batch { all.as_ptr() } else { ptr::null() },
        cxWidth: 260,
        ..Default::default()
    };
    let (mut pressed, mut apply) = (0, 0);
    if unsafe { TaskDialogIndirect(&config, &mut pressed, ptr::null_mut(), &mut apply) } < 0 {
        return (Choice::Cancel, false);
    }
    let choice = match pressed {
        REPLACE if q.can_replace => Choice::Replace,
        KEEP => Choice::Keep,
        SKIP => Choice::Skip,
        _ => Choice::Cancel,
    };
    (choice, q.batch && apply != 0)
}

fn stale() -> String {
    t(
        "同名文件或所在目录已变化，请重新操作。",
        "A file or its folder changed. Try the operation again.",
    )
    .to_owned()
}

// Authorization applies to one pair of regular files, not to a filename.
// Include the change stamp so a write with a restored last-modified time
// does not carry old consent into a new decision.
struct Version {
    path: PathBuf,
    id: identity::Identity,
    parent: identity::Identity,
    stamp: i64,
}
impl Version {
    fn capture(path: &Path) -> Option<Self> {
        let path = identity::canonical(path)?;
        let file = identity::open(
            &path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok()?;
        if !copying::regular(file.metadata().ok()?.file_attributes()) {
            return None;
        }
        let id = identity::stable(&file)?;
        let parent = identity::inspect(path.parent()?)?;
        if parent.volume != id.volume {
            return None;
        }
        Some(Self {
            path,
            id,
            parent,
            stamp: identity::change_time(&file)?,
        })
    }
    fn pin_parent(&self) -> Result<File, String> {
        let parent = self.path.parent().ok_or_else(stale)?;
        let lock = identity::open(parent, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)
            .map_err(copying::copy_error)?;
        if identity::identify(&lock) != Some(self.parent) || identity::canonical(parent).is_none() {
            return Err(stale());
        }
        Ok(lock)
    }
    fn matches(&self, file: &File) -> bool {
        identity::identify(file) == Some(self.id)
            && identity::change_time(file) == Some(self.stamp)
            && identity::inspect(&self.path) == Some(self.id)
            && self.path.parent().and_then(identity::inspect) == Some(self.parent)
    }
    fn open(&self, access: u32, share: u32) -> Result<File, String> {
        let f = identity::open(&self.path, access, share).map_err(copying::copy_error)?;
        if !self.matches(&f) {
            return Err(stale());
        }
        Ok(f)
    }
}

pub(super) struct Pinned<'a> {
    original: &'a Version,
    file: File,
}
impl Pinned<'_> {
    pub(super) fn validate(&self, path: &Path) -> io::Result<()> {
        if copying::extended(&self.original.path) != path || !self.original.matches(&self.file) {
            return Err(io::Error::other(stale()));
        }
        Ok(())
    }
}

pub(super) struct Replacement {
    source: Version,
    dest: Version,
    moving: bool,
}

impl Replacement {
    pub(super) fn capture(source: &Path, target: &Path, moving: bool) -> Option<Self> {
        let source = Version::capture(source)?;
        let dest = Version::capture(target)?;
        if source.id == dest.id
            || path_key(&source.path) == path_key(&dest.path)
            || fs::symlink_metadata(&dest.path).ok()?.file_attributes() & FILE_ATTRIBUTE_READONLY
                != 0
        {
            return None;
        }
        Some(Self {
            source,
            dest,
            moving,
        })
    }

    pub(super) fn apply(self) -> Result<String, String> {
        let Self {
            source,
            dest,
            moving,
        } = self;
        let _from = source.pin_parent()?;
        let _to = dest.pin_parent()?;
        let dir = dest.path.parent().ok_or_else(stale)?;
        let output = copying::extended(&dest.path);
        let rename = moving && source.id.volume == dest.id.volume;
        let input = source.open(if rename { DELETE } else { GENERIC_READ }, FILE_SHARE_READ)?;
        // A read-only source cannot be removed after a cross-volume copy.
        // Detect this before replacing a good destination, not at cleanup.
        if moving
            && !rename
            && input
                .metadata()
                .map_err(copying::copy_error)?
                .permissions()
                .readonly()
        {
            return Err(t(
                "源文件为只读，未替换目标。可按住 Ctrl 拖放来复制。",
                "The source is read-only. The destination was not replaced. Hold Ctrl while dragging to copy.",
            ).to_owned());
        }
        // Stage and flush a complete verified copy first. A failed read,
        // cancelled copy or sharing violation must leave the old file alone.
        let mut stage = if rename {
            None
        } else {
            Some(copying::stage_for_sync(&source.path, &input, dir, &|_| {
                false
            })?)
        };
        let input = if moving && !rename {
            drop(input);
            source.open(DELETE, FILE_SHARE_READ)?
        } else {
            input
        };
        let old = Pinned {
            original: &dest,
            file: dest.open(DELETE, FILE_SHARE_READ | FILE_SHARE_DELETE)?,
        };
        if !source.matches(&input) {
            return Err(stale());
        }
        if let Some(stage) = &mut stage {
            stage
                .replace(&dest.path, &old)
                .map_err(copying::copy_error)?;
            if moving {
                let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
                if unsafe {
                    SetFileInformationByHandle(
                        input.as_raw_handle(),
                        FileDispositionInfo,
                        (&raw const delete).cast(),
                        size_of::<FILE_DISPOSITION_INFO>() as u32,
                    )
                } == 0
                {
                    return Err(t(
                        "目标文件已替换，源文件未能移除。",
                        "The destination was replaced, but the source could not be removed.",
                    )
                    .to_owned());
                }
            }
        } else {
            super::rename_handle(&input, &output, Some(&old)).map_err(copying::copy_error)?;
        }
        Ok(dest.path.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests;
