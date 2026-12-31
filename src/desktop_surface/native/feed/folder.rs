//! All activity cards in one desktop share this client. Only the resident
//! monitor may own a directory watch, write a rule, notify or run an action.
use super::*;
use crate::background::Profile;

pub(super) fn root(path: &Path, roots: &[String]) -> Option<PathBuf> {
    if !in_scope(path, roots) || !files::identity::local(path) {
        return None;
    }
    let resolved = PathBuf::from(crate::clean_path(&fs::canonicalize(path).ok()?));
    (in_scope(&resolved, roots) && files::identity::local(&resolved) && resolved.is_dir())
        .then_some(resolved)
}

fn find_directory<'a>(answer: &'a Value, path: &str) -> Option<&'a Value> {
    let key = files::path_key(Path::new(path));
    array(&answer["rules"])
        .iter()
        .find(|r| files::path_key(Path::new(strval(r, "folder"))) == key)
}

fn quiet_rule(path: &str) -> Value {
    json!({"action":"save","folder":path,"enabled":true,"events":15,
        "recursive":false,"quiet":true,"notify":false,"actionId":""})
}

// Only a deliberate folder pick can create a rule. Returning to an existing
// folder, even a paused one, must not silently change its settings.
fn bind(profile: &Profile, roots: &[String], path: &str) -> Result<(Value, String, bool), String> {
    let folder = Path::new(path);
    let invalid = || t("请选择要监控的文件夹。", "Choose a folder to monitor.").to_owned();
    if !in_scope(folder, roots) {
        return Err(invalid());
    }
    let current = profile.monitor(&json!({"action":"status"}))?;
    if let Some(rule) = find_directory(&current, path) {
        let id = strval(rule, "ruleId").to_owned();
        return Ok((current, id, false));
    }
    let resolved = root(folder, roots).ok_or_else(invalid)?;
    if let Some(rule) = resolved.to_str().and_then(|s| find_directory(&current, s)) {
        let id = strval(rule, "ruleId").to_owned();
        return Ok((current, id, false));
    }
    // If another window added it while the directory was being checked, read
    // back the winner. Never replay a write after a pipe timeout.
    let (answer, created) = match profile.monitor(&quiet_rule(path)) {
        Ok(answer) => (answer, true),
        Err(error) => {
            let Ok(data) = profile.monitor(&json!({"action":"status"})) else {
                return Err(error);
            };
            if find_directory(&data, path).is_none() {
                return Err(error);
            }
            (data, false)
        }
    };
    let id = find_directory(&answer, path)
        .map(|r| strval(r, "ruleId"))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| t("所选规则已更新。", "The selected rule has changed.").to_owned())?
        .to_owned();
    Ok((answer, id, created))
}

pub(super) enum Command {
    Bind(String, String),
    SetEnabled(Value, bool),
    Open,
    Refresh,
}

#[derive(Default)]
pub(super) struct Reply {
    pub(super) data: Option<Snapshot>,
    pub(super) selected: Option<(String, String)>,
    pub(super) note: Option<String>,
}

fn send_command(profile: &Profile, roots: &[String], cmd: Command) -> Result<Reply, String> {
    let mut reply = Reply::default();
    let data = match cmd {
        Command::Refresh => profile.monitor(&json!({"action":"status"}))?,
        Command::Open => {
            profile.show_monitor()?;
            return Ok(reply);
        }
        Command::SetEnabled(rule, enabled) => {
            let args = json!({"action":"save","key":rule["key"],"expectedRuleId":rule["ruleId"],
                "setEnabledOnly":true,"enabled":enabled});
            profile.monitor(&args)?
        }
        Command::Bind(win, path) => {
            let (data, id, created) = bind(profile, roots, &path)?;
            reply.selected = Some((win, id));
            if created {
                reply.note = Some(
                    t(
                        "已添加静默监控，可在「文件夹监控」中编辑。",
                        "Silent rule added. Edit it in Folder monitor.",
                    )
                    .into(),
                );
            }
            data
        }
    };
    reply.data = Some(Snapshot::from(&data, roots));
    Ok(reply)
}

pub(super) struct Client {
    pub(super) tx: mpsc::SyncSender<Command>,
    pub(super) rx: mpsc::Receiver<Reply>,
}

impl Client {
    pub(super) fn new(storage: &Path, roots: &[String]) -> Self {
        let (tx, commands) = mpsc::sync_channel(8);
        let (send, rx) = mpsc::sync_channel(2);
        let (storage, roots) = (storage.to_owned(), roots.to_vec());
        let _ = thread::Builder::new()
            .name("fileskiff-activity-client".into())
            .spawn(move || {
                let target = if roots.is_empty() {
                    crate::packages::desktop::launcher(None)
                } else {
                    std::env::current_exe().ok()
                };
                let profile = Profile::new(storage, roots.clone(), target);
                let mut version = None;
                let mut last_offline = Value::Null;
                let mut command = None;
                loop {
                    let update = if let Some(cmd) = command.take() {
                        last_offline = Value::Null;
                        match send_command(&profile, &roots, cmd) {
                            Ok(reply) => Some(reply),
                            Err(e) => {
                                version = None;
                                Some(Reply {
                                    note: Some(e),
                                    ..Reply::default()
                                })
                            }
                        }
                    } else {
                        match profile.monitor(&json!({"action":"status","version":version})) {
                            Ok(data) if data["events"].is_array() => {
                                if data["version"] == 0 && last_offline == data {
                                    None
                                } else {
                                    last_offline = if data["version"] == 0 {
                                        data.clone()
                                    } else {
                                        Value::Null
                                    };
                                    Some(Reply {
                                        data: Some(Snapshot::from(&data, &roots)),
                                        ..Reply::default()
                                    })
                                }
                            }
                            Ok(_) => None,
                            Err(_) => {
                                last_offline = Value::Null;
                                Some(Reply {
                                    data: Some(Snapshot::unavailable()),
                                    ..Reply::default()
                                })
                            }
                        }
                    };
                    if let Some(reply) = update {
                        if let Some(snapshot) = &reply.data {
                            version = snapshot.version;
                        }
                        if send.send(reply).is_err() {
                            return;
                        }
                    }
                    let delay = if version.is_some() { 750 } else { 1500 };
                    command = match commands.recv_timeout(Duration::from_millis(delay)) {
                        Ok(cmd) => Some(cmd),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    };
                }
            });
        Self { tx, rx }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn widget_rule_never_enables_notifications_or_quicker() {
        let args = quiet_rule("C:\\workspace");
        assert_eq!(args["quiet"], true);
        assert_eq!(args["notify"], false);
        assert_eq!(args["actionId"], "");
        assert_eq!(args["events"], 15);
        assert_eq!(args["recursive"], false);
        assert!(args.get("key").is_none());
    }
}
