use crate::i18n::t;
use crate::quicker::parse_action;
use base64::{Engine, engine::general_purpose::STANDARD};
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};

const MAX_CONFIG: u64 = 1024 * 1024;
pub(super) const ALL_EVENTS: u8 = 15;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Rule {
    pub rule_id: String,
    pub folder: PathBuf,
    pub events: u8,
    pub enabled: bool,
    pub recursive: bool,
    pub notify: bool,
    pub quiet: bool,
    pub action: Option<String>,
}

impl Rule {
    pub fn sends_notice(&self) -> bool {
        self.notify && !self.quiet
    }
    pub fn trigger(&self) -> Option<&str> {
        self.action.as_deref().filter(|_| !self.quiet)
    }
    pub fn clipboard(&self) -> bool {
        self.action
            .as_deref()
            .is_some_and(super::is_clipboard_action)
    }

    pub fn key(&self) -> String {
        encode_path(&self.folder)
    }

    pub fn from_request(args: &Value, previous: Option<&Rule>) -> Result<Self, String> {
        let folder = args["folder"]
            .as_str()
            .ok_or(t("请输入监控文件夹。", "Enter the folder to monitor."))?;
        let folder = match previous {
            Some(rule) if rule.folder.to_string_lossy() == folder => rule.folder.clone(),
            _ => normalize(Path::new(folder.trim()))?,
        };
        let events = args["events"]
            .as_u64()
            .filter(|n| (1..=15).contains(n))
            .ok_or(t(
                "请至少勾选一种文件变化。",
                "Select at least one type of file change.",
            ))? as u8;
        let notify = args["notify"]
            .as_bool()
            .unwrap_or_else(|| previous.is_none_or(|p| p.notify));
        let quiet = args["quiet"]
            .as_bool()
            .unwrap_or_else(|| previous.is_some_and(|p| p.quiet));
        // A cleared ID is intentional. Only an omitted ID on a new notification
        // rule opts into the default. Never repopulate a saved blank field.
        let action = args
            .get("actionId")
            .map_or_else(
                || match previous {
                    Some(rule) => rule.action.as_deref(),
                    None => notify.then_some(super::CLIPBOARD_ACTION),
                },
                Value::as_str,
            )
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| {
                parse_action(id).ok_or(t(
                    "请输入有效的 Quicker 动作 ID。",
                    "Enter a valid Quicker action ID.",
                ))
            })
            .transpose()?;
        Ok(Self {
            rule_id: match previous {
                Some(rule) => rule.rule_id.clone(),
                None => {
                    let mut bytes = [0u8; 16];
                    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
                    format!("{:032x}", u128::from_be_bytes(bytes))
                }
            },
            folder,
            events,
            action,
            enabled: args["enabled"].as_bool().unwrap_or(true),
            recursive: args["recursive"].as_bool().unwrap_or(false),
            notify,
            quiet,
        })
    }

    pub fn view(&self, state: &str) -> Value {
        json!({
            "ruleId": self.rule_id, "key": self.key(), "folder": self.folder.to_string_lossy(), "events": self.events,
            "enabled": self.enabled, "recursive": self.recursive, "notify": self.notify,
            "actionId": self.action, "state": state,"quiet":self.quiet,
        })
    }
}

pub(super) fn normalize(folder: &Path) -> Result<PathBuf, String> {
    let prefix = folder.components().next();
    if !folder.is_absolute()
        || !prefix.is_some_and(|part| {
            matches!(part,
                Component::Prefix(p) if matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(_, _) |
                    Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_, _))
            )
        })
        || folder.as_os_str().encode_wide().any(|c| c == 0)
    {
        return Err(t("请输入完整的文件夹路径。", "Enter the full folder path.").into());
    }
    let full = std::path::absolute(folder).map_err(|error| error.to_string())?;
    // Drop an optional trailing separator while keeping drive and UNC roots absolute.
    Ok(full.components().collect())
}

pub(super) fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

pub(super) fn encode_path(path: &Path) -> String {
    if let Some(s) = path.to_str() {
        return STANDARD.encode(s);
    }
    let raw: Vec<_> = path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    format!("~{}", STANDARD.encode(raw))
}

fn decode_path(encoded: &str) -> Result<PathBuf, String> {
    if let Some(rest) = encoded.strip_prefix('~') {
        let raw = STANDARD.decode(rest).map_err(|error| error.to_string())?;
        if raw.len() % 2 != 0 {
            return Err(t(
                "监控目录编码无效。",
                "The monitored folder path has invalid text encoding.",
            )
            .into());
        }
        let units: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return normalize(Path::new(&OsString::from_wide(&units)));
    }
    let raw = STANDARD
        .decode(encoded)
        .map_err(|error| error.to_string())?;
    let path = String::from_utf8(raw).map_err(|error| error.to_string())?;
    normalize(Path::new(&path))
}

pub(super) fn read(path: &Path) -> Result<Vec<Rule>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut xml = Vec::new();
    file.take(MAX_CONFIG + 1)
        .read_to_end(&mut xml)
        .map_err(|error| error.to_string())?;
    if xml.len() as u64 > MAX_CONFIG {
        return Err(t(
            "监控规则文件超过 1 MiB。",
            "The monitoring rules file exceeds 1 MiB.",
        )
        .into());
    }
    let xml = std::str::from_utf8(&xml).map_err(|error| error.to_string())?;
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    let mut rules = Vec::new();
    let mut ids = HashSet::new();
    let mut folders = HashSet::new();
    let mut depth = 0;
    let mut root_seen = false;
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Start(tag) => {
                if depth == 0 {
                    if root_seen || tag.name().as_ref() != b"folderMonitors" {
                        return Err(
                            t("监控规则格式不正确。", "Invalid monitoring rule format.").into()
                        );
                    }
                    root_seen = true;
                } else if depth == 1
                    && tag.name().as_ref() == b"folder"
                    && let Some(rule) = read_rule(&tag, path)?
                {
                    if !ids.insert(rule.rule_id.clone())
                        || !folders.insert(crate::files::path_key(&rule.folder))
                    {
                        return Err(t(
                            "监控规则包含重复的标识或文件夹。",
                            "Monitoring rules contain a duplicate ID or folder.",
                        )
                        .into());
                    }
                    rules.push(rule);
                }
                depth += 1;
            }
            Event::End(_) if depth > 0 => depth -= 1,
            Event::End(_) => {
                return Err(t("监控规则格式不正确。", "Invalid monitoring rule format.").into());
            }
            Event::DocType(_) => {
                return Err(t(
                    "监控规则不支持 DTD。",
                    "Monitoring rules cannot contain a DTD.",
                )
                .into());
            }
            Event::Eof if root_seen && depth == 0 => return Ok(rules),
            Event::Eof => {
                return Err(t("监控规则格式不正确。", "Invalid monitoring rule format.").into());
            }
            _ => {}
        }
    }
}

fn read_rule(tag: &BytesStart<'_>, config: &Path) -> Result<Option<Rule>, String> {
    let mut rule_id = None;
    let (mut plain, mut encoded, mut flags, mut action) = (None, None, 0, None);
    let (mut enabled, mut recursive, mut notify) = (false, false, false);
    let mut quiet = false;
    for item in tag.attributes() {
        let item = item.map_err(|error| error.to_string())?;
        let value = item
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|error| error.to_string())?;
        match item.key.as_ref() {
            b"ruleId" => {
                if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(t("监控规则标识无效。", "Invalid monitoring rule ID.").into());
                }
                rule_id = Some(value.to_ascii_lowercase());
            }
            b"path" => plain = Some(value.into_owned()),
            b"path64" => encoded = Some(value.into_owned()),
            b"events" => flags = value.parse::<u8>().unwrap_or(0),
            b"action" => action = parse_action(&value),
            b"enabled" => enabled = value == "1",
            b"recursive" => recursive = value == "1",
            b"notify" => notify = value == "1",
            b"quiet" => quiet = value == "1",
            _ => {}
        }
    }
    if flags == 0 || flags & !ALL_EVENTS != 0 {
        return Ok(None);
    }
    let folder = if let Some(encoded) = encoded.filter(|p| !p.is_empty()) {
        decode_path(&encoded)?
    } else {
        normalize(Path::new(plain.as_deref().unwrap_or_default()))?
    };
    // Old files have only a path key. Derive the same ID in the offline and
    // resident readers, scoped to this profile, until a normal edit saves it.
    let rule_id = rule_id.unwrap_or_else(|| {
        let digest = Sha256::new()
            .chain_update(crate::files::path_key(config))
            .chain_update([0])
            .chain_update(encode_path(&folder))
            .finalize();
        format!("{digest:x}")[..32].to_owned()
    });
    Ok(Some(Rule {
        rule_id,
        folder,
        events: flags,
        enabled,
        recursive,
        notify,
        quiet,
        action,
    }))
}

pub(super) fn save(path: &Path, rules: &[Rule]) -> Result<(), String> {
    let mut content =
        String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<folderMonitors>\n");
    for rule in rules {
        let path = rule.key();
        let action = rule
            .action
            .as_ref()
            .map_or(String::new(), |id| format!(" action=\"{id}\""));
        let quiet = if rule.quiet { r#" quiet="1""# } else { "" };
        // Paths are base64, rule IDs are hex and actions are validated GUIDs.
        content.push_str(&format!(
            "  <folder path64=\"{path}\" ruleId=\"{}\" events=\"{}\" enabled=\"{}\" recursive=\"{}\" notify=\"{}\"{action}{quiet} />\n",
            rule.rule_id, rule.events, u8::from(rule.enabled), u8::from(rule.recursive), u8::from(rule.notify)
        ));
    }
    content.push_str("</folderMonitors>\n");
    if content.len() as u64 > MAX_CONFIG {
        return Err(t(
            "监控规则超过保存上限。",
            "The monitoring rules exceed the storage limit.",
        )
        .into());
    }
    let parent = path.parent().ok_or(t(
        "未设置监控规则目录。",
        "The monitoring rules folder is not set.",
    ))?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let scratch = parent.join(format!(
        ".folder-monitors-{}-{}.tmp",
        std::process::id(),
        super::clock_millis()
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&scratch)
        .map_err(|error| {
            crate::i18n::fmt!(
                "无法创建规则临时文件：{error}",
                "Could not create a temporary rules file: {error}"; error
            )
        })?;
    let wrote = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    let saved = wrote.and_then(|_| fs::rename(&scratch, path));
    if let Err(error) = saved {
        let _ = fs::remove_file(&scratch);
        return Err(crate::i18n::fmt!(
            "无法保存监控规则：{error}",
            "Could not save monitoring rules: {error}"; error
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_or_ambiguous_rule_identities_are_rejected() {
        let work = tempfile::tempdir().unwrap();
        let config = work.path().join("monitors.xml");
        let id = "0123456789abcdef0123456789abcdef";
        let first = format!(r#"<folder path="D:\A" events="1" ruleId="{id}" />"#);
        for second in [
            format!(r#"<folder path="D:\B" events="1" ruleId="{id}" />"#),
            r#"<folder path="D:\A" events="2" />"#.into(),
            r#"<folder path="D:\B" events="1" ruleId="&quot; notify=&quot;1" />"#.into(),
        ] {
            let xml = format!("<folderMonitors>{first}{second}</folderMonitors>");
            fs::write(&config, &xml).unwrap();
            assert!(read(&config).is_err());
            assert_eq!(fs::read_to_string(&config).unwrap(), xml);
        }
    }

    #[test]
    fn quiet_survives_reopening_without_losing_the_notification_setup() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("monitors.xml");
        let mut args = json!({"folder":dir.path(),"events":15,"quiet":true,"notify":true});
        let suppressed = Rule::from_request(&args, None).unwrap();
        assert!(
            suppressed.clipboard() && !suppressed.sends_notice() && suppressed.trigger().is_none()
        );
        save(&config, std::slice::from_ref(&suppressed)).unwrap();
        let saved = read(&config).unwrap().pop().unwrap();
        assert_eq!(saved, suppressed);
        assert_eq!(saved.view("running")["quiet"], true);
        args["quiet"] = false.into();
        let restored = Rule::from_request(&args, Some(&saved)).unwrap();
        assert!(
            restored.sends_notice() && restored.trigger() == Some(super::super::CLIPBOARD_ACTION)
        )
    }

    #[test]
    fn default_notification_respects_clearing_editing_and_silent_rules() {
        let mut args = json!({"folder":r"D:\测试","events":15});
        let rule = Rule::from_request(&args, None).unwrap();
        assert_eq!(
            rule.action.as_deref(),
            Some(crate::monitor::CLIPBOARD_ACTION)
        );
        assert!(rule.clipboard() && rule.notify);
        args["actionId"] = json!("");
        let cleared = Rule::from_request(&args, Some(&rule)).unwrap();
        assert!(cleared.action.is_none());
        args.as_object_mut().unwrap().remove("actionId");
        assert!(
            Rule::from_request(&args, Some(&cleared))
                .unwrap()
                .action
                .is_none()
        );
        args["notify"] = json!(false);
        assert!(Rule::from_request(&args, None).unwrap().action.is_none());
        args["actionId"] = json!("{06563728-27BE-49AE-27C7-08DE9AFCB260}");
        let normalized = Rule::from_request(&args, None).unwrap();
        assert!(normalized.clipboard() && !normalized.notify);
        args["actionId"] = json!("784c1896-def1-4c9e-8ad8-ec5e18d06784");
        let other = Rule::from_request(&args, Some(&rule)).unwrap();
        assert!(!other.clipboard() && other.action.is_some());
    }
}
