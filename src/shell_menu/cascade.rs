//! Optional classic Explorer cascade. A registration records its exact layout
//! so updates and removal only touch entries this installation can prove it owns.
use super::{Entry, Key, Menu, Result, Transaction, association, conflict, selection, t};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub(crate) fn choices() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("common", "locate", t("在青屿中定位", "Reveal in FileSkiff")),
        ("common", "preview", t("快速预览", "Quick Look")),
        ("common", "shelf", t("加入暂存", "Add to shelf")),
        ("common", "rename", t("批量重命名", "Batch rename")),
        ("common", "transfer", t("局域网发送", "Send over LAN")),
        ("folders", "open", t("打开此目录", "Open this folder")),
        (
            "folders",
            "new-tab",
            t("在新标签页中打开", "Open in new tab"),
        ),
        ("folders", "split", t("双栏打开", "Open in split view")),
        ("folders", "search", t("在此处搜索", "Search here")),
        ("folders", "monitor", t("监控此文件夹", "Watch this folder")),
        (
            "folders",
            "favorite",
            t("添加到常用位置", "Add to favorites"),
        ),
        (
            "folders",
            "map",
            t("在映射窗口打开", "Open in mapped window"),
        ),
        ("archives", "browse", t("浏览压缩包", "Browse archive")),
        ("archives", "smart-extract", t("智能解压", "Smart extract")),
        ("archives", "extract-here", t("解压到此处", "Extract here")),
        (
            "archives",
            "extract-to",
            t("解压到同名文件夹", "Extract to matching folder"),
        ),
        ("archives", "zip", t("压缩为 ZIP", "Compress to ZIP")),
        ("archives", "7z", t("压缩为 7z", "Compress to 7z")),
    ]
}

const DEFAULTS: &[&str] = &[
    "open",
    "new-tab",
    "search",
    "preview",
    "shelf",
    "browse",
    "smart-extract",
    "extract-here",
    "extract-to",
    "zip",
    "7z",
];
const TYPES: &[&str] = &["Directory", r"Directory\Background", "Drive", "*"];
const STATE: &str = "FileSkiff.MenuOptions";
const VERB: &str = "FileSkiff.Menu";

fn applies(class: &str, id: &str) -> bool {
    match id {
        "open" | "new-tab" | "search" | "monitor" | "favorite" | "map" => class != "*",
        "split" => class == "Directory",
        "browse" | "smart-extract" | "extract-here" | "extract-to" | "transfer" => class == "*",
        "zip" | "7z" | "preview" | "rename" | "shelf" | "locate" => {
            matches!(class, "Directory" | "*")
        }
        _ => false,
    }
}

fn command(id: &str, class: &str, exe: &str) -> String {
    let arg = match class {
        r"Directory\Background" => r#""%V\.""#,
        "Drive" => r#""%1\.""#,
        _ => r#""%1""#,
    };
    let args = match id {
        "open" => "--open --reuse".to_owned(),
        "new-tab" => "--open --new-tab".to_owned(),
        "split" => "--open --split --new-window".to_owned(),
        "locate" => "--select --reuse".to_owned(),
        "preview" => "--preview --reuse".to_owned(),
        "map" => "--gpui --mappings --open".to_owned(),
        "browse" => "--archive".to_owned(),
        _ => format!("--shell-action {id}"),
    };
    format!(r#""{exe}" {args} {arg}"#)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    pub(super) exe: String,
    enabled: bool,
    title: String,
    items: Vec<(String, String)>,
}

#[derive(Default, PartialEq, Eq, Debug)]
struct Node {
    fields: Vec<(&'static str, String)>,
    children: u32,
}
type Tree = BTreeMap<String, Node>;
fn branch(tree: &mut Tree, key: &str, fields: Vec<(&'static str, String)>, children: u32) {
    tree.insert(key.into(), Node { fields, children });
}

impl Plan {
    fn new(exe: &str, enabled: bool, ids: &[String]) -> Result<Self> {
        let items = choices()
            .into_iter()
            .filter(|(_, id, _)| ids.iter().any(|s| s == id))
            .map(|(_, id, label)| (id.to_owned(), label.to_owned()))
            .collect::<Vec<_>>();
        if items.len() != ids.len() || items.is_empty() {
            return Err(t("请至少选择一个菜单项。", "Choose at least one menu item.").into());
        }
        Ok(Self {
            exe: exe.into(),
            enabled,
            title: t("青屿", "FileSkiff").into(),
            items,
        })
    }
    fn ids(&self) -> Vec<String> {
        self.items.iter().map(|(id, _)| id.clone()).collect()
    }
    fn tree(&self, root: &str) -> Result<Tree> {
        let mut tree = Tree::new();
        branch(
            &mut tree,
            &format!(r"{root}\{STATE}"),
            vec![(
                "Configuration",
                serde_json::to_string(self).map_err(|_| conflict())?,
            )],
            0,
        );
        if !self.enabled {
            return Ok(tree);
        }
        let exe = &self.exe;
        let icon = format!(r#""{exe}",0"#);
        let ext_query = association::FORMATS
            .iter()
            .map(|s| format!(r#"System.FileExtension:=".{s}""#))
            .collect::<Vec<_>>()
            .join(" OR ");
        for class in TYPES {
            let mut items = self
                .items
                .iter()
                .filter(|(id, _)| applies(class, id))
                .collect::<Vec<_>>();
            if items.is_empty() {
                continue;
            }
            items.sort_by_key(|(id, _)| match id.as_str() {
                "open" | "new-tab" | "split" | "browse" => 0,
                "smart-extract" | "extract-here" | "extract-to" => 1,
                _ => 2,
            });
            let path = format!(r"{root}\{class}\shell\{VERB}");
            let mut fields = vec![
                ("MUIVerb", self.title.clone()),
                ("Icon", icon.clone()),
                ("NeverDefault", String::new()),
                ("MultiSelectModel", "Player".into()),
                ("SubCommands", String::new()),
            ];
            if class == &"*" && items.iter().all(|(id, _)| is_extract(id)) {
                fields.push(("AppliesTo", ext_query.clone()));
            }
            branch(&mut tree, &path, fields, 1);
            branch(
                &mut tree,
                &format!(r"{path}\shell"),
                vec![],
                items.len() as u32,
            );
            for (i, (id, label)) in items.into_iter().enumerate() {
                let verb = format!(r"{path}\shell\FileSkiff.{i:02}.{id}");
                let clsid = selection::clsid(id);
                let mut fields = vec![
                    ("MUIVerb", label.clone()),
                    ("NeverDefault", String::new()),
                    (
                        "MultiSelectModel",
                        if clsid.is_some() { "Player" } else { "Single" }.into(),
                    ),
                ];
                if is_extract(id) {
                    fields.push(("AppliesTo", ext_query.clone()));
                }
                branch(&mut tree, &verb, fields, 1);
                let mut cmd = vec![("", command(id, class, exe))];
                if let Some(guid) = clsid {
                    let reg = format!(r"{root}\CLSID\{guid}");
                    branch(&mut tree, &reg, vec![("", format!("FileSkiff {id}"))], 1);
                    branch(
                        &mut tree,
                        &format!(r"{reg}\LocalServer32"),
                        vec![("", format!(r#""{exe}" --fileskiff-selection {id}"#))],
                        0,
                    );
                    cmd.push(("DelegateExecute", guid));
                }
                branch(&mut tree, &format!(r"{verb}\command"), cmd, 0);
            }
        }
        Ok(tree)
    }
}
fn is_extract(id: &str) -> bool {
    matches!(
        id,
        "browse" | "smart-extract" | "extract-here" | "extract-to"
    )
}

fn validate(tree: &Tree, tx: Option<&Transaction>) -> Result<()> {
    for (path, node) in tree {
        let k = Key::open(path, tx)?.ok_or_else(conflict)?;
        let fields = node
            .fields
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect::<Vec<_>>();
        if k.inspect(&fields, node.children)? != Entry::Current {
            return Err(conflict());
        }
    }
    Ok(())
}

fn read(root: &str, tx: Option<&Transaction>) -> Result<Option<Plan>> {
    let Some(key) = Key::open(&format!(r"{root}\{STATE}"), tx)? else {
        return Ok(None);
    };
    let data = key.read("Configuration")?.ok_or_else(conflict)?;
    let plan: Plan = serde_json::from_str(&data).map_err(|_| conflict())?;
    if !Path::new(&plan.exe).is_absolute()
        || plan.exe.contains(['"', '\0'])
        || plan.items.iter().any(|(_, label)| label.contains('\0'))
    {
        return Err(conflict());
    }
    Plan::new(&plan.exe, plan.enabled, &plan.ids())?;
    validate(&plan.tree(root)?, tx)?;
    Ok(Some(plan))
}

fn replace(root: &str, old: Option<&Plan>, new: Option<&Plan>, tx: &Transaction) -> Result<()> {
    if read(root, Some(tx))?.as_ref() != old {
        return Err(conflict());
    }
    let prior = old.map(|p| p.tree(root)).transpose()?.unwrap_or_default();
    let next = new.map(|p| p.tree(root)).transpose()?.unwrap_or_default();
    // In a shared namespace create_new fails on any existing unowned key.
    for (path, node) in &next {
        let key = if let Some(was) = prior.get(path) {
            if was.fields == node.fields {
                continue;
            }
            Key::open(path, Some(tx))?.ok_or_else(conflict)?
        } else {
            Key::create(path, tx)?
        };
        for (name, value) in &node.fields {
            key.set(name, value)?;
        }
        if let Some(was) = prior.get(path) {
            for (name, _) in &was.fields {
                if !node.fields.iter().any(|(n, _)| n == name) {
                    crate::user_registry::check(unsafe {
                        windows_sys::Win32::System::Registry::RegDeleteValueW(
                            key.0,
                            super::wide(name).as_ptr(),
                        )
                    })?;
                }
            }
        }
    }
    for path in prior.keys().rev() {
        if !next.contains_key(path) {
            Key::delete(path, tx)?;
        }
    }
    validate(&next, Some(tx))
}

pub(super) fn status(menu: &Menu<'_>) -> Result<Value> {
    let mut v = menu.status()?;
    let defaults: Vec<_> = DEFAULTS.iter().map(|v| v.to_string()).collect();
    v["menuItems"] = json!(defaults);
    match read(menu.root, None) {
        Ok(Some(p)) => {
            if v["enabled"] == true || v["partial"] == true {
                v["conflict"] = true.into();
            }
            v["enabled"] = p.enabled.into();
            v["stale"] =
                (p.exe != menu.exe || Plan::new(menu.exe, p.enabled, &p.ids())? != p).into();
            v["menuItems"] = json!(p.ids());
        }
        Ok(None) => {
            if v["enabled"] == true {
                v["stale"] = true.into();
            }
            for class in TYPES {
                if Key::open(&format!(r"{}\{class}\shell\{VERB}", menu.root), None)?.is_some() {
                    v["conflict"] = true.into();
                }
            }
        }
        Err(_) => v["conflict"] = true.into(),
    }
    Ok(v)
}

pub(super) fn set(menu: &Menu<'_>, enabled: bool, requested: Option<Vec<String>>) -> Result<Value> {
    let state = status(menu)?;
    if state["conflict"] == true {
        return Err(conflict());
    }
    let ids = requested
        .unwrap_or_else(|| serde_json::from_value(state["menuItems"].clone()).unwrap_or_default());
    let plan = Plan::new(menu.exe, enabled, &ids)?;
    let tx = Transaction::begin()?;
    let prev = read(menu.root, Some(&tx))?;
    if let Some(stored) = &prev
        && (state["enabled"] != stored.enabled || state["menuItems"] != json!(stored.ids()))
    {
        return Err(conflict());
    }
    let (mask, skipped) = menu.cleanup_mask(Some(&tx))?;
    if skipped {
        return Err(conflict());
    }
    if mask != 0 {
        menu.stage_cleanup(mask, &tx)?;
    }
    replace(menu.root, prev.as_ref(), Some(&plan), &tx)?;
    tx.commit()?;
    if menu.root == super::CLASSES {
        super::notify();
    }
    status(menu)
}

// An automatic upgrade is strictly narrower than an interactive settings
// change. Read every existing verb in the transaction, including the label
// and command shape. Never enable a missing menu, even on a concurrent edit.
pub(super) fn migrate(menu: &Menu<'_>) -> Result<()> {
    if Key::open(&menu.path("Directory"), None)?.is_none() {
        return Ok(());
    }
    let tx = Transaction::begin()?;
    if read(menu.root, Some(&tx))?.is_some()
        || !menu
            .upgrade_plan(Some(&tx))?
            .is_some_and(|p| p.labels.iter().all(Option::is_some))
    {
        return Ok(());
    }
    let ids: Vec<_> = DEFAULTS.iter().map(|s| s.to_string()).collect();
    let target = Plan::new(menu.exe, true, &ids)?;
    menu.stage_cleanup((1 << super::TARGETS.len()) - 1, &tx)?;
    replace(menu.root, None, Some(&target), &tx)?;
    tx.commit()?;
    if menu.root == super::CLASSES {
        super::notify();
    }
    Ok(())
}

pub(super) fn owned(root: &str, exe: &str) -> Result<Option<Plan>> {
    Ok(read(root, None)?.filter(|p| p.exe.eq_ignore_ascii_case(exe)))
}
impl Plan {
    pub(super) fn stage(&self, root: &str, new: Option<&Path>, tx: &Transaction) -> Result<()> {
        let mut next = None;
        if let Some(path) = new {
            let mut p = self.clone();
            p.exe = path.to_str().ok_or_else(conflict)?.into();
            next = Some(p);
        }
        replace(root, Some(self), next.as_ref(), tx)
    }
}

pub(crate) fn references() -> Vec<(String, &'static str)> {
    let mut paths: Vec<_> = TYPES
        .iter()
        .map(|c| (format!(r"{}\{c}\shell\{VERB}", super::CLASSES), "Icon"))
        .collect();
    for (_, id, _) in choices() {
        if let Some(g) = selection::clsid(id) {
            paths.push((format!(r"{}\CLSID\{g}\LocalServer32", super::CLASSES), ""));
        }
    }
    paths.push((
        format!(r"{}\FileSkiff.Archive\shell\open\command", super::CLASSES),
        "",
    ));
    paths.push((
        format!(
            r"{}\Applications\FileSkiff.exe\shell\open\command",
            super::CLASSES
        ),
        "",
    ));
    paths
}
