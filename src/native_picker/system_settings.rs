//! The native settings center is a client of the existing per-profile services.
//! Reads never resume the resident, register a launcher or create a profile.
//! A separate index scope cannot write even if an obsolete control is invoked.
use super::{
    view::{Palette, action, glyph, icon_button},
    *,
};
use crate::window_context::{ProcessElevation, client_elevation};
use gpui_component::{Disableable, switch::Switch};
mod indexing;
mod pages;
mod registration;
mod summon;
use registration::{Choices, Editors};
type WindowIndex = std::sync::Weak<OnceLock<crate::index::IndexService>>;

#[derive(Clone, Copy, Default, PartialEq)]
enum Section {
    #[default]
    Hidden,
    General,
    Indexing,
    Desktop,
    Integration,
}
impl Section {
    fn from_name(name: &str) -> Self {
        match name {
            "general" => Self::General,
            "indexing" => Self::Indexing,
            "desktop" => Self::Desktop,
            "integration" => Self::Integration,
            _ => Self::Hidden,
        }
    }
}

#[derive(Clone)]
struct Services {
    storage: PathBuf,
    roots: Vec<String>,
    index: WindowIndex,
    hwnd: isize,
}

#[derive(Clone)]
enum Change {
    Enhanced {
        enable: bool,
        previous: Value,
    },
    Recheck,
    Background(Value),
    Layout(Value),
    Choices {
        kind: Choices,
        selected: Vec<String>,
        previous: Value,
    },
    DefaultApps,
    Direct {
        enable: bool,
        previous: Value,
    },
    Shell {
        path: bool,
        enable: bool,
        previous: Value,
    },
}

#[derive(Default)]
struct Snapshot {
    background: Value,
    enhanced: Value,
    index: Value,
    desktop: Value,
    shell: Value,
    issues: Vec<String>,
    can_write: bool,
}
impl Snapshot {
    fn busy(&self) -> bool {
        matches!(
            self.background["desktopState"].as_str(),
            Some("starting" | "stopping")
        )
    }
}

fn protected() -> &'static str {
    t(
        "独立索引范围内仅可查看，此处不会更改 Windows 或后台设置。",
        "System and background settings are read-only in a separate index scope.",
    )
}

fn system_access(elevation: ProcessElevation) -> Result<(), String> {
    match elevation {
        ProcessElevation::Standard => Ok(()),
        ProcessElevation::Elevated => Err(t(
            "青屿正以管理员权限运行，系统和后台设置只读。请退出青屿，再从文件资源管理器双击打开，勿选「以管理员身份运行」。",
            "FileSkiff is running as administrator. System and background settings are read-only. Quit FileSkiff and double-click it in File Explorer without choosing “Run as administrator”.",
        )
        .into()),
        ProcessElevation::Unknown(code) => Err(crate::i18n::fmt!(
            "无法确认青屿的运行权限（Windows 错误 {code}）。请点「刷新状态」重试。若仍失败，请反馈此错误码。",
            "FileSkiff could not check its permissions (Windows error {code}). Click Refresh status to try again. If this persists, report the error code."; code
        )),
    }
}

fn unavailable() -> String {
    t(
        "后台功能已由另一份青屿管理。",
        "Another FileSkiff installation manages standby.",
    )
    .into()
}

fn same_install(owner: &Value, target: &Path) -> bool {
    owner.is_null()
        || owner["owner"]
            .as_str()
            .is_some_and(|s| Path::new(s) == target)
}
fn shell_state(info: &Value, path: bool) -> Value {
    if path {
        return info["pathEntry"].clone();
    }
    json!({"enabled":info["enabled"],"partial":info["partial"],"stale":info["stale"],"conflict":info["conflict"],"menuError":info["menuError"],"menuItems":info["menuItems"]})
}
fn writable(info: &Value, path: bool) -> bool {
    let state = shell_state(info, path);
    state["enabled"].is_boolean()
        && state["conflict"] == false
        && state["error"].is_null()
        && state["menuError"].is_null()
}

// Capture both halves so a stale settings page cannot overwrite a newer
// association, a repaired server, or another installation.
fn direct_snapshot(info: &Value) -> Value {
    json!([info["direct"], info["adminFolders"]])
}

fn direct_writable(info: &Value) -> bool {
    let direct = &info["direct"];
    let bridge = &info["adminFolders"];
    info["directError"].is_null()
        && info["adminFoldersError"].is_null()
        && direct["enabled"].is_boolean()
        && direct["stale"].is_boolean()
        && direct["conflict"] == false
        && bridge["conflict"] == false
        && bridge["installed"].is_boolean()
        && bridge["enabled"].is_boolean()
}

fn direct_request(info: &Value, previous: &Value, enable: bool) -> Result<Value, String> {
    if !direct_writable(info) || direct_snapshot(info) != *previous {
        return Err(t(
            "系统设置已变化，请刷新状态后重试。",
            "System settings changed. Refresh the status and try again.",
        )
        .into());
    }
    Ok(json!({"action":"direct","enabled":enable}))
}

impl Services {
    fn scoped(&self) -> bool {
        !self.roots.is_empty()
    }
    fn profile(&self) -> Result<crate::background::Profile, String> {
        let target = if self.scoped() {
            std::env::current_exe().ok()
        } else {
            crate::packages::desktop::launcher(None)
        }
        .ok_or_else(unavailable)?;
        let owner = crate::preferences::background(&self.storage)?;
        // Guard dormant owners as well as live residents. Merely opening this
        // settings page in a portable copy cannot take over another instance.
        if !same_install(&owner, &target) {
            return Err(unavailable());
        }
        Ok(crate::background::Profile::new(
            self.storage.clone(),
            self.roots.clone(),
            Some(target),
        ))
    }

    fn read(&self, page: Section) -> Snapshot {
        let mut result = Snapshot::default();
        if page == Section::Hidden {
            return result;
        }
        // Recheck on refresh. Only the Windows controls require a standard process.
        if !self.scoped() {
            match system_access(client_elevation()) {
                Ok(()) => result.can_write = true,
                Err(e) => result.issues.push(e),
            }
        }
        if page == Section::Indexing {
            match crate::enhanced::status() {
                Ok(status) => result.enhanced = status,
                Err(message) => result.issues.push(message),
            }
            match self.index_status() {
                Ok(state) => result.index = state,
                Err(message) => result.issues.push(message),
            }
            return result;
        }
        match self.profile() {
            Err(e) => result.issues.push(e),
            Ok(host) => {
                match host.request(&json!({"action":"status"})) {
                    Ok(state) => result.background = state,
                    Err(e) => result.issues.push(e),
                }
                if page == Section::Desktop {
                    match host.desktop_preferences(&json!({"action":"status"})) {
                        Ok(state) => result.desktop = state,
                        Err(e) => result.issues.push(e),
                    }
                }
            }
        }
        if page == Section::Integration && !self.scoped() {
            match launch::integration(&json!({"action":"status"}), self.hwnd) {
                Ok(value) => result.shell = value,
                Err(e) => result.issues.push(e),
            }
        }
        result
    }

    fn apply(&self, change: Change) -> Result<(), String> {
        if self.scoped() {
            return Err(protected().into());
        }
        // A UI snapshot cannot authorize a later write.
        system_access(client_elevation())?;
        match change {
            Change::Enhanced { enable, previous } => self.set_enhanced(enable, &previous)?,
            Change::Recheck => self.recheck()?,
            Change::Background(args) => {
                let profile = self.profile()?;
                // A standalone window may be the first launch. Only a deliberate
                // edit requiring a background record needs a settings baseline.
                if matches!(
                    args["action"].as_str(),
                    Some("winE" | "dialogs" | "desktop")
                ) {
                    let prefs = Preferences::new(self.storage.clone(), true);
                    let (current, error) = prefs.load();
                    if let Some(e) = error {
                        return Err(e);
                    }
                    if current.is_null() {
                        let mut initial = super::favorites::load(&prefs, &self.roots)?;
                        initial["initial"] = true.into();
                        prefs.save(1, &initial)?;
                    }
                }
                profile.request(&args)?;
            }
            Change::Layout(args) => {
                // Revision and field validation runs again under the desktop
                // lock, preserving mappings, positions and other layout data.
                self.profile()?.desktop_preferences(&args)?;
            }
            Change::DefaultApps => {
                launch::integration(&json!({"action":"defaultApps"}), self.hwnd)?;
            }
            Change::Direct { enable, previous } => {
                let current = launch::integration(&json!({"action":"status"}), self.hwnd)?;
                let request = direct_request(&current, &previous, enable)?;
                launch::integration(&request, self.hwnd)?;
            }
            Change::Choices {
                kind,
                selected,
                previous,
            } => {
                let current = launch::integration(&json!({"action":"status"}), self.hwnd)?;
                let request = kind.request(&current, &previous, selected)?;
                launch::integration(&request, self.hwnd)?;
            }
            Change::Shell {
                path,
                enable,
                previous,
            } => {
                // Never turn a stale Repair click into an unintended rebind.
                let current = launch::integration(&json!({"action":"status"}), self.hwnd)?;
                if !writable(&current, path) || shell_state(&current, path) != previous {
                    return Err(t(
                        "系统设置已变化，请刷新状态后重试。",
                        "System settings changed. Refresh the status and try again.",
                    )
                    .into());
                }
                let request = if path {
                    json!({"action":"path","enabled":enable})
                } else {
                    json!({"action":"set","enabled":enable,"menuItems":previous["menuItems"]})
                };
                launch::integration(&request, self.hwnd)?;
            }
        }
        Ok(())
    }
}

pub(super) struct HelpTopic(pub(super) &'static str);
impl EventEmitter<HelpTopic> for SystemSettings {}
pub(super) struct SystemSettings {
    capturing_widget: bool,
    widget_error: Option<String>,
    focus_rows: super::settings::FocusRows,
    copied: Option<&'static str>,
    services: Services,
    page: Section,
    dark: bool,
    state: Snapshot,
    loading: bool,
    writing: bool,
    serial: u64,
    message: String,
    excluded: Entity<InputState>,
    show_exclusions: bool,
    editors: Editors,
}
impl SystemSettings {
    pub(super) fn new(
        focus_rows: super::settings::FocusRows,
        storage: PathBuf,
        roots: Vec<String>,
        index: WindowIndex,
        dark: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let excluded = cx.new(|cx| InputState::new(w, cx).placeholder("chrome.exe"));
        cx.subscribe_in(&excluded, w, |s, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::PressEnter { .. })
                && s.show_exclusions
                && s.page == Section::Integration
            {
                s.add_exclusion(cx);
            }
        })
        .detach();
        Self {
            capturing_widget: false,
            widget_error: None,
            focus_rows,
            services: Services {
                storage,
                roots,
                index,
                hwnd: placement::hwnd(w).unwrap_or(0),
            },
            page: Section::Hidden,
            copied: None,
            dark,
            state: Snapshot::default(),
            loading: false,
            writing: false,
            serial: 0,
            message: String::new(),
            excluded,
            show_exclusions: false,
            editors: Editors::default(),
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.writing
    }

    pub(super) fn can_refresh(&self) -> bool {
        !self.loading && !self.writing && self.page != Section::Hidden
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(None, cx);
    }

    pub(super) fn select(&mut self, section: &str, dark: bool, cx: &mut Context<Self>) {
        let page = Section::from_name(section);
        if self.page == page {
            if self.dark != dark {
                self.dark = dark;
                cx.notify();
            }
            return;
        }
        if page == Section::Indexing || self.page == Section::Indexing {
            self.state = Snapshot::default();
        }
        self.page = page;
        self.capturing_widget = false;
        self.widget_error = None;
        self.copied = None;
        self.dark = dark;
        self.message.clear();
        if self.writing {
            cx.notify();
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        self.loading = false;
        if self.page != Section::Hidden {
            self.run(None, cx);
        } else {
            cx.notify();
        }
    }

    fn can_edit(&self) -> bool {
        self.state.can_write
            && !self.services.scoped()
            && !self.loading
            && !self.writing
            && self.page != Section::Hidden
    }

    fn run(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        if self.loading || self.writing || self.page == Section::Hidden {
            return;
        }
        if change.is_some() && !self.can_edit() {
            return;
        }
        let page = self.page;
        let services = self.services.clone();
        self.capturing_widget = false;
        self.widget_error = None;
        let widget_change =
            matches!(&change,Some(Change::Layout(args)) if args.get("widgetShortcut").is_some());
        self.editors.saving = matches!(change, Some(Change::Choices { .. }));
        self.writing = change.is_some();
        self.loading = !self.writing;
        self.message.clear();
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let failure = change.and_then(|edit| services.apply(edit).err());
            (services.read(page), failure)
        });
        cx.spawn(async move |this, cx| {
            let (state, failure) = task.await;
            let _ = this.update(cx, |s, cx| {
                if serial != s.serial {
                    return;
                }
                s.writing = false;
                s.loading = false;
                s.editors.saving = false;
                if s.page != page {
                    s.run(None, cx);
                    // The parent may be waiting to close while a hidden page
                    // finishes its last system write.
                    cx.notify();
                    return;
                }
                s.message = failure
                    .filter(|error| !state.issues.contains(error))
                    .unwrap_or_default();
                if widget_change && !s.message.is_empty() {
                    s.widget_error = Some(std::mem::take(&mut s.message));
                }
                s.editors.observe(&state.shell);
                s.state = state;
                cx.notify();
                if s.page == Section::Indexing && s.state.index["building"] == true {
                    s.observe_index(serial, cx);
                }
                if s.page == Section::Desktop
                    && (s.state.busy() || (widget_change && s.widget_error.is_none()))
                {
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(420))
                            .await;
                        let _ = weak.update(cx, |s, cx| {
                            if s.page == Section::Desktop && s.serial == serial {
                                s.run(None, cx);
                            }
                        });
                    })
                    .detach();
                }
            });
        })
        .detach();
    }
    fn add_exclusion(&mut self, cx: &mut Context<Self>) {
        if !self.can_edit() || self.state.background["dialogs"] != true {
            return;
        }
        let name = self.excluded.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.change_exclusions(Some(name), None, cx);
    }
    fn change_exclusions(
        &mut self,
        name: Option<String>,
        remove: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let previous = &self.state.background["dialogExcluded"];
        let Some(mut list) = previous.as_array().cloned() else {
            return;
        };
        if let Some(app) = name {
            list.push(json!(app));
        }
        if let Some(app) = remove {
            list.retain(|v| v.as_str() != Some(app));
        }
        self.run(
            Some(Change::Background(
                json!({"action":"dialogs","dialogExcluded":list,"previousExcluded":previous}),
            )),
            cx,
        );
    }
}

/// The wizard stages opt-ins. Replaying it must never disable an existing
/// feature, take over another installation or silently repair a registration.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SetupOption {
    Path,
    Desktop,
    Dialogs,
    Direct,
}

#[derive(Clone)]
pub(super) struct Setup {
    services: Services,
    shell: Value,
    background: Value,
}

// The regular settings page and setup guide use the same conditional write.
// Leave the user's automatic/keyboard modes and excluded applications alone.
fn dialog_change(state: &Value, key: &str, enable: bool) -> Value {
    json!({"action":"dialogs",(key):enable,
        "previous":{"dialogs":state["dialogs"],"dialogAuto":state["dialogAuto"],"dialogKeys":state["dialogKeys"]}})
}

fn setup_path(info: &Value) -> Option<bool> {
    let p = &info["pathEntry"];
    if !writable(info, true) || ["stale", "shadowed"].iter().any(|key| p[*key] == true) {
        return None;
    }
    if p["enabled"] == true {
        return Some(true);
    }
    (p["available"] != true && p["external"] != true).then_some(false)
}
impl SystemSettings {
    pub(super) fn setup(&self) -> Setup {
        Setup {
            services: self.services.clone(),
            shell: Value::Null,
            background: Value::Null,
        }
    }
}
impl Setup {
    pub(super) fn read(mut self) -> Self {
        if self.services.scoped() || !crate::window_context::ordinary_client() {
            return self;
        }
        let snapshot = self.services.read(Section::Integration);
        if !snapshot.can_write {
            return self;
        }
        self.background = snapshot.background;
        self.shell = snapshot.shell;
        self
    }

    pub(super) fn status(&self, item: SetupOption) -> Option<bool> {
        match item {
            SetupOption::Path => setup_path(&self.shell),
            SetupOption::Desktop => self.background["desktop"]
                .as_bool()
                .map(|v| v || self.background["desktopActive"] == true),
            SetupOption::Dialogs => {
                let bg = &self.background;
                if bg["dialogs"] == true || bg["dialogsActive"] == true {
                    return Some(true);
                }
                (bg["dialogs"] == false
                    && bg["dialogAuto"].is_boolean()
                    && bg["dialogKeys"].is_boolean()
                    && (bg["dialogAuto"] == true || bg["dialogKeys"] == true))
                    .then_some(false)
            }
            SetupOption::Direct => {
                if !direct_writable(&self.shell) || self.shell["direct"]["stale"] != false {
                    return None;
                }
                let enabled = self.shell["direct"]["enabled"].as_bool()?;
                // Partial installations need the detailed status and repair
                // controls in System Integration, not a blanket consent.
                (self.shell["adminFolders"]["enabled"] == enabled
                    && self.shell["adminFolders"]["installed"] == enabled)
                    .then_some(enabled)
            }
        }
    }

    fn opt_in(&self, item: SetupOption) -> Option<Change> {
        if self.status(item) != Some(false) {
            return None;
        }
        Some(match item {
            SetupOption::Path => Change::Shell {
                path: true,
                enable: true,
                previous: shell_state(&self.shell, true),
            },
            SetupOption::Desktop => Change::Background(json!({"action":"desktop","value":true})),
            SetupOption::Dialogs => {
                Change::Background(dialog_change(&self.background, "dialogs", true))
            }
            SetupOption::Direct => Change::Direct {
                enable: true,
                previous: direct_snapshot(&self.shell),
            },
        })
    }

    pub(super) fn apply(&self, selected: &BTreeSet<SetupOption>) -> Result<(), String> {
        // Prompt for the privileged integration last. A cancelled prompt leaves
        // completed choices intact; the guide refreshes and shows their state.
        for &item in selected {
            let Some(change) = self.opt_in(item) else {
                continue;
            };
            if item == SetupOption::Desktop {
                let current = self
                    .services
                    .profile()?
                    .request(&json!({"action":"status"}))?;
                if current["desktop"] == true || current["desktopActive"] == true {
                    continue;
                }
                if current["desktop"] != false {
                    return Err(unavailable());
                }
            }
            self.services.apply(change)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Section, Services, same_install, shell_state, writable};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn only_verified_standard_access_allows_edits() {
        use super::{ProcessElevation, Snapshot, system_access};
        assert!(!Snapshot::default().can_write);
        assert!(system_access(ProcessElevation::Standard).is_ok());
        let admin = system_access(ProcessElevation::Elevated).unwrap_err();
        let unknown = system_access(ProcessElevation::Unknown(12345)).unwrap_err();
        assert!(!admin.is_empty());
        assert_ne!(admin, unknown);
        assert!(unknown.contains("12345"));
    }
    #[test]
    fn setup_stages_only_explicit_safe_enables() {
        use super::SetupOption::{Dialogs, Direct};
        let mut guide = super::Setup {
            services: Services {
                storage: Default::default(),
                roots: vec!["isolated".into()],
                index: Default::default(),
                hwnd: 0,
            },
            background: json!({"dialogs":false,"dialogAuto":false,"dialogKeys":true,"dialogExcluded":["keep.exe"]}),
            shell: json!({"direct":{"enabled":false,"conflict":false,"stale":false},
              "adminFolders":{"enabled":false,"installed":false,"conflict":false}}),
        };
        assert!(guide.apply(&Default::default()).is_ok());
        let Some(Change::Background(args)) = guide.opt_in(Dialogs) else {
            panic!()
        };
        assert_eq!(
            args,
            json!({"action":"dialogs","dialogs":true,
            "previous":{"dialogs":false,"dialogAuto":false,"dialogKeys":true}})
        );
        let Some(Change::Direct { enable, previous }) = guide.opt_in(Direct) else {
            panic!()
        };
        assert!(enable);
        assert_eq!(previous, super::direct_snapshot(&guide.shell));
        // The service still enforces the scope guard at commit time.
        assert!(guide.apply(&[Dialogs].into()).is_err());
        assert!(guide.apply(&[Direct].into()).is_err());
        guide.background["dialogsActive"] = true.into();
        guide.shell["adminFolders"]["installed"] = true.into();
        assert_eq!(guide.status(Direct), None);
        guide.shell["direct"]["enabled"] = true.into();
        assert_eq!(guide.status(Direct), None);
        guide.shell["adminFolders"]["enabled"] = true.into();
        for item in [Dialogs, Direct] {
            assert_eq!(guide.status(item), Some(true));
            assert!(guide.opt_in(item).is_none());
        }
        guide.shell["direct"]["conflict"] = true.into();
        guide.background = serde_json::Value::Null;
        assert_eq!(guide.status(Direct), None);
        assert_eq!(guide.status(Dialogs), None);
    }

    #[test]
    fn welcome_never_reassigns_a_foreign_command() {
        let mut state = json!({"pathEntry":{"enabled":false,"conflict":false}});
        assert_eq!(super::setup_path(&state), Some(false));
        for key in ["external", "stale", "available", "shadowed", "conflict"] {
            state["pathEntry"][key] = true.into();
            assert_eq!(super::setup_path(&state), None);
            state["pathEntry"][key] = false.into();
        }
        state["pathEntry"]["enabled"] = true.into();
        assert_eq!(super::setup_path(&state), Some(true));
    }

    #[test]
    fn isolated_clients_cannot_change_system_or_desktop() {
        let profile = tempfile::tempdir().unwrap();
        let s = Services {
            storage: profile.path().to_owned(),
            roots: vec!["sandbox".into()],
            index: Default::default(),
            hwnd: 0,
        };
        assert!(s.apply(Change::Recheck).is_err());
        assert!(s.apply(Change::DefaultApps).is_err());
        assert!(
            s.apply(Change::Direct {
                enable: true,
                previous: json!({})
            })
            .is_err()
        );
        for kind in [super::Choices::Formats, super::Choices::Menu] {
            assert!(
                s.apply(Change::Choices {
                    kind,
                    selected: vec!["zip".into()],
                    previous: json!({})
                })
                .is_err()
            );
        }
        assert!(
            s.apply(Change::Enhanced {
                enable: true,
                previous: json!({})
            })
            .is_err()
        );
        for action in ["startup", "desktop", "winE", "dialogs", "retry"] {
            assert!(
                s.apply(Change::Background(json!({"action":action,"value":true})))
                    .is_err()
            );
        }
        assert!(
            s.apply(Change::Layout(
                json!({"action":"set","revision":0,"hidden":true})
            ))
            .is_err()
        );
        for path in [true, false] {
            assert!(
                s.apply(Change::Shell {
                    path,
                    enable: true,
                    previous: json!({})
                })
                .is_err()
            );
        }
        assert_eq!(std::fs::read_dir(profile.path()).unwrap().count(), 0);
        assert_eq!(Section::from_name("about") as u8, Section::Hidden as u8);
    }
    #[test]
    fn a_foreign_background_owner_is_never_adopted() {
        let target = Path::new("own.exe");
        assert!(same_install(&json!(null), target));
        assert!(same_install(&json!({"owner":"own.exe"}), target));
        assert!(!same_install(&json!({"owner":"other.exe"}), target));
        assert!(!same_install(&json!({}), target));
    }
    #[test]
    fn menu_and_command_conflicts_are_independent() {
        let mut data =
            json!({"enabled":true,"conflict":false,"pathEntry":{"enabled":false,"conflict":true}});
        assert!(writable(&data, false));
        assert!(!writable(&data, true));
        let old = shell_state(&data, false);
        data["stale"] = true.into();
        assert_ne!(shell_state(&data, false), old);
        assert!(!writable(&json!({"menuError":"failed"}), false));
    }

    #[test]
    fn direct_open_checks_both_components_and_permits_repair_or_removal() {
        let mut info = json!({
            "direct":{"enabled":false,"conflict":false,"stale":false},
            "adminFolders":{"enabled":false,"installed":false,"conflict":false}
        });
        let off = super::direct_snapshot(&info);
        assert_eq!(
            super::direct_request(&info, &off, true).unwrap(),
            json!({"action":"direct","enabled":true})
        );
        info["direct"]["enabled"] = true.into();
        assert!(super::direct_request(&info, &off, true).is_err());
        let legacy = super::direct_snapshot(&info);
        for enable in [true, false] {
            assert!(super::direct_request(&info, &legacy, enable).is_ok());
        }
        info["adminFolders"]["installed"] = true.into();
        assert!(super::direct_request(&info, &legacy, true).is_err());
        for key in ["direct", "adminFolders"] {
            let mut changed = info.clone();
            changed[key]["conflict"] = true.into();
            assert!(!super::direct_writable(&changed));
            changed[key]["conflict"] = false.into();
            changed[format!("{key}Error")] = "unavailable".into();
            assert!(!super::direct_writable(&changed));
        }
        assert!(!super::direct_writable(&json!({})));
    }
}
