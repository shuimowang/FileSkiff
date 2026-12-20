//! Restore through the existing standby owner. Shell verbs and the tray must
//! not create unmanaged desktop surfaces or steal another installation's state.
use super::*;

impl Profile {
    fn show_desktop(&self) -> Result<()> {
        let _guard = crate::uninstall::Guard::desktop()?;
        let initial = self.desktop_preferences(&json!({"action":"status"}))?;
        if initial["hidden"] == true {
            self.desktop_preferences(&json!({
                "action":"set","revision":initial["revision"],"hidden":false
            }))?;
        }
        let result = self.request(&json!({"action":"desktop","value":true}))?;
        if result["desktopActive"] == true {
            return Ok(());
        }
        // If clicked immediately after disabling, the previous child can
        // still be stopping. Surface::apply requests a restart in that case.
        let deadline = Instant::now() + Duration::from_secs(20);
        let owner = self.window();
        while !owner.is_null() && Instant::now() < deadline && Self::owner(owner) {
            match self.message(owner, surface::STATE)? {
                surface::ACTIVE => return Ok(()),
                surface::STARTING | surface::STOPPING => {
                    std::thread::sleep(Duration::from_millis(80))
                }
                _ => break,
            }
        }
        Err(t(
            "未能恢复青屿桌面。请在设置中检查青屿桌面后重试。",
            "Could not restore the FileSkiff desktop. Check Desktop in Settings and try again.",
        )
        .into())
    }

    // ATTACHED runs on the standby window thread. Wait for the profile
    // lock on a worker so we cannot deadlock a caller waiting for APPLY.
    pub(super) fn desktop_attached(&self) {
        if !self.roots.is_empty() {
            return;
        }
        let profile = self.clone();
        let _ = std::thread::Builder::new()
            .name("fileskiff-desktop-ready".into())
            .spawn(move || {
                let Ok(_lock) = profile.lock() else { return };
                let Ok((_, settings)) = profile.read() else {
                    return;
                };
                if settings.desktop {
                    let _ = crate::shell_menu::restore::set(&settings.owner, false);
                }
            });
    }

    pub(super) fn restore_from_tray(&self) {
        let profile = self.clone();
        let _ = std::thread::Builder::new()
            .name("fileskiff-restore".into())
            .spawn(move || {
                if let Err(err) = profile.show_desktop() {
                    crate::launch::print_message(&err, true);
                }
            });
    }
}

pub(crate) fn restore_desktop() -> Result<()> {
    let storage = crate::get_profile().join("Rust");
    i18n::select(preferences::saved_language(&storage).unwrap_or(i18n::FOLLOW_SYSTEM));
    let profile = Profile::new(storage, Vec::new(), packages::desktop::launcher(None));
    profile.show_desktop()
}
