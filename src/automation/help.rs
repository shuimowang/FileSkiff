//! The console alias, GUI executable and JSON response all use the same help.
//! Never interpret a help topic as a file to reveal or an operation to run.
mod topics;

use super::{Failure, Result, VERSION};
use crate::i18n::{self, t};
use serde::Serialize;
use serde_json::{Value, json};
use std::fmt::Write;

struct Group {
    title: &'static str,
    topics: Vec<Topic>,
}

#[derive(Serialize)]
struct Variant {
    syntax: &'static str,
    summary: &'static str,
}

#[derive(Serialize)]
struct ExitCode {
    code: i32,
    key: &'static str,
    description: &'static str,
}

#[derive(Serialize)]
struct Topic {
    name: &'static str,
    args: &'static str,
    summary: &'static str,
    aliases: &'static [&'static str],
    pairs: &'static [&'static str],
    conflicts: &'static [&'static str],
    examples: &'static [&'static str],
    result: &'static str,
}

#[derive(Serialize)]
struct CatalogTopic {
    #[serde(flatten)]
    topic: Topic,
    notes: Vec<&'static str>,
    sample: &'static str,
    variants: Vec<Variant>,
    errors: Vec<ExitCode>,
}

impl Topic {
    fn syntax(&self) -> String {
        if self.args.is_empty() {
            format!("--{}", self.name)
        } else {
            format!("--{} {}", self.name, self.args)
        }
    }

    fn variant(&self) -> Option<Variant> {
        (self.name == "query").then(|| Variant {
            syntax: "--query active",
            summary: t(
                "优先取前台青屿窗口，否则取最近使用的可见青屿窗口",
                "Prefer foreground FileSkiff, else last visible one",
            ),
        })
    }

    fn sample(&self) -> &'static str {
        match self.name {
            "pick-file" => r#"{"ok":true,"cancelled":false,"paths":["D:\\Photo.jpg"]}"#,
            "pick-folder" => r#"{"ok":true,"cancelled":false,"paths":["C:\\Windows"]}"#,
            "save-file" => r#"{"ok":true,"cancelled":false,"paths":["D:\\Report.pdf"]}"#,
            "select" => r#"{"ok":true,"status":"ready","selection":["C:\\Windows\\notepad.exe"]}"#,
            "archive" => r#"{"ok":true,"status":"ready","shellAction":"browse"}"#,
            "query" => r#"{"ok":true,"hwnd":"123456","path":"C:\\Windows","selection":[]}"#,
            "active-window" => r#"{"ok":false,"error":"window_not_found","safeToRetry":true}"#,
            "reuse" => r#"{"ok":true,"reused":true,"tabId":"tab2","createdTabs":[]}"#,
            "preview" => r#"{"ok":true,"status":"ready","previewed":true}"#,
            _ => "",
        }
    }

    fn notes(&self) -> Vec<&'static str> {
        let note = match self.name {
            "gpui" => t(
                "--gpui 必须放在首位。多个目录分别打开为标签页。紧跟 --split 时前两个目录并排显示。",
                "Put --gpui first. Each folder opens in its own tab. Add --split immediately after --gpui to show the first two folders side by side.",
            ),
            "pick-file" | "pick-folder" | "save-file" => t(
                "等待用户确认，默认返回一行 JSON。取消时 cancelled=true，退出码为 1。",
                "Waits for confirmation and prints one JSON line by default. Cancel returns cancelled=true and exit code 1.",
            ),
            "open" | "preview" => t(
                "路径含空格时请加双引号。使用 -- 后，剩余参数均按路径处理。",
                "Quote paths containing spaces. After -- all remaining arguments are paths.",
            ),
            "select" => t(
                "窗口模式只能选一种。--skip-missing 和 --if-missing parent 不能同时使用。",
                "Choose one window mode. Do not combine --skip-missing with --if-missing parent.",
            ),
            "window" | "tab" | "pane" | "activate" => t(
                "使用示例中的窗口或标签标识前，请换成 --list-windows 或 --query 返回的实际值。",
                "Replace example window and tab IDs with values from --list-windows or --query.",
            ),
            "list-windows" | "active-window" | "query" | "current-dir" | "selection" => t(
                "查询命令每次只用一个，不能与导航或窗口控制操作混用。",
                "Use one query per call, without navigation or window changes.",
            ),
            "wait-ready" | "request-id" | "no-dialog" => t(
                "仅在 safeToRetry=true 时考虑重新派发，超时后操作仍可能完成。",
                "Only retry if safeToRetry=true. A timed-out operation may still finish.",
            ),
            _ => return vec![],
        };
        let mut notes = vec![note];
        if matches!(self.name, "select" | "open" | "preview") {
            notes.push(t(
                "未指定窗口时默认新建窗口。使用 --reuse 优先复用。",
                "By default a new window opens. Use --reuse to prefer an existing one.",
            ));
        }
        notes
    }

    fn into_catalog(self) -> CatalogTopic {
        let errors = self.name == "errors";
        let notes = if errors {
            exit_notes().to_vec()
        } else if self.pairs.is_empty() {
            vec![t("单独使用", "Use on its own")]
        } else {
            self.notes()
        };
        CatalogTopic {
            notes,
            sample: self.sample(),
            variants: self.variant().into_iter().collect(),
            errors: if errors { exit_codes() } else { Vec::new() },
            topic: self,
        }
    }
}

const ERRORS_EXAMPLE: &str = "fileskiff --help errors";

fn errors_topic() -> Topic {
    Topic {
        name: "errors",
        args: "",
        summary: t("退出码", "Exit codes"),
        aliases: &["exit-codes"],
        pairs: &[],
        conflicts: &[],
        examples: &[ERRORS_EXAMPLE],
        result: "",
    }
}

/// Build the settings reference on demand from the same localized fields
/// used by --help. No command is launched and no terminal text is parsed.
pub(crate) fn help_catalog() -> Value {
    let groups = topics::groups()
        .into_iter()
        .map(|group| {
            let mut topics = Vec::with_capacity(group.topics.len());
            for item in group.topics {
                let is_help = item.name == "help";
                topics.push(item.into_catalog());
                // "errors" is a help topic alongside --help, never an --errors switch.
                if is_help {
                    topics.push(errors_topic().into_catalog());
                }
            }
            json!({"title":group.title,"topics":topics})
        })
        .collect::<Vec<_>>();
    json!({"version":VERSION,"language":i18n::tag(),"groups":groups})
}

pub(super) fn is_help(arg: &str) -> bool {
    matches!(arg, "--help" | "-h" | "/?") || arg.starts_with("--help=")
}

// Remove only the topic. The regular parser still validates global options,
// detects conflicting actions and retains the caller's timeout and request ID.
pub(super) fn extract(args: &[String], index: usize) -> Result<(Vec<String>, Option<String>)> {
    let mut flags = args[..index].to_vec();
    flags.push("--help".into());
    let mut topic = args[index].strip_prefix("--help=").map(str::to_owned);
    let mut rest = args[index + 1..].iter().peekable();
    while let Some(word) = rest.next() {
        let (name, inline) = word
            .split_once('=')
            .map_or((word.as_str(), false), |(s, _)| (s, true));
        if matches!(name, "--json" | "--no-dialog") {
            flags.push(word.clone());
        } else if matches!(name, "--request-id" | "--index-root" | "--timeout-ms")
            && (inline || rest.peek().is_some() || topic.is_some())
        {
            flags.push(word.clone());
            if !inline && let Some(value) = rest.next() {
                flags.push(value.clone());
            }
        } else if matches!(topic.as_deref(), Some("query" | "--query")) && word == "active" {
            // "query active" and "query" explain both query forms together.
            topic = Some("query active".into());
        } else if topic.replace(word.clone()).is_some() {
            return Err(Failure::invalid(t(
                "一次只能查询一个帮助主题。请试试 fileskiff --help select",
                "Use one help topic at a time. Try fileskiff --help select.",
            )));
        }
    }
    Ok((flags, topic))
}

fn canonical(name: &str) -> &str {
    let clean = name.trim();
    match clean.strip_prefix("--").unwrap_or(clean) {
        "locate" | "/select" | "/select," => "select",
        "/open" | "/open," => "open",
        "query active" => "query",
        "-h" | "/?" => "help",
        "exit-codes" => "errors",
        other => other,
    }
}

// The localized argument labels use ASCII, CJK and Hangul. Rust's default
// padding counts code points, which misaligns double-width console glyphs.
fn cells(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe10..=0xfe6f
        | 0xff01..=0xff60
        | 0xffe0..=0xffe6 => 2,
        _ => 1,
    }
}
fn width(text: &str) -> usize {
    text.chars().map(cells).sum()
}

// Wrap explanations only. Commands stay on one logical line for copying.
fn paragraph(out: &mut String, text: &str, indent: usize) {
    let mut at = indent;
    let mut buf = String::new();
    let mut emit = |word: &str| {
        let len = width(word);
        if word == " " && at == indent {
            return;
        }
        if at + len > 80 && at > indent && !word.starts_with(['。', '，', '、', '.', ',']) {
            if out.ends_with(' ') {
                out.pop();
            }
            out.push('\n');
            out.push_str(&" ".repeat(indent));
            at = indent;
            if word == " " {
                return;
            }
        }
        out.push_str(word);
        at += len;
    };
    for c in text.chars() {
        if c == ' ' || cells(c) == 2 {
            emit(&buf);
            buf.clear();
            emit(c.encode_utf8(&mut [0; 4]));
        } else {
            buf.push(c);
        }
    }
    emit(&buf);
    out.push('\n');
}
fn line(out: &mut String, text: &str) {
    out.push_str("  ");
    paragraph(out, text, 2);
}
fn block(out: &mut String, label: &str, value: &str) {
    if !value.is_empty() {
        let _ = writeln!(out, "\n{label}");
        line(out, value);
    }
}
fn overview(groups: &[Group]) -> String {
    let mut text = format!("FileSkiff {VERSION}\n");
    block(
        &mut text,
        t("用法", "Usage"),
        t(
            "fileskiff <命令> [参数] [选项]",
            "fileskiff <command> [arguments] [options]",
        ),
    );
    let column = groups
        .iter()
        .flat_map(|group| &group.topics)
        .map(|topic| width(&topic.syntax()))
        .max()
        .unwrap_or(0)
        + 4;
    for group in groups {
        let _ = writeln!(text, "\n{}", group.title);
        for topic in &group.topics {
            let mut row = |syntax: &str, description: &str| {
                let spaces = " ".repeat(column - 2 - width(syntax));
                let _ = write!(text, "  {syntax}{spaces}");
                paragraph(&mut text, description, column);
            };
            row(&topic.syntax(), topic.summary);
            if let Some(variant) = topic.variant() {
                row(variant.syntax, variant.summary);
            }
        }
    }
    block(
        &mut text,
        t("单项帮助", "Help on a command"),
        "fileskiff --help select",
    );
    line(&mut text, "fileskiff --help reuse");
    line(&mut text, "fileskiff --help query");
    line(&mut text, "fileskiff --help pick-file");
    line(&mut text, ERRORS_EXAMPLE);
    text
}
fn exit_codes() -> Vec<ExitCode> {
    let mut rows = vec![
        ExitCode {
            code: 0,
            key: "-",
            description: t("成功", "Success"),
        },
        ExitCode {
            code: 1,
            key: "-",
            description: t(
                "旧式查询失败或未分类错误",
                "Legacy query failure or other error",
            ),
        },
    ];
    for (key, description) in [
        (
            "invalid_argument",
            t(
                "参数无效或选项冲突",
                "Invalid arguments or conflicting options",
            ),
        ),
        (
            "not_found",
            t("找不到文件或目录", "File or folder not found"),
        ),
        ("access_denied", t("访问被拒绝", "Access denied")),
        (
            "not_ready",
            t("窗口或选区尚未就绪", "Window or selection not ready"),
        ),
        (
            "window_not_found",
            t("找不到符合条件的青屿窗口", "No matching FileSkiff window"),
        ),
        ("timeout", t("等待超时", "Timed out")),
        (
            "launch_failed",
            t("启动或通信失败", "Launch or communication failed"),
        ),
        ("tab_not_found", t("找不到指定标签页", "Tab not found")),
        (
            "too_large",
            t("请求或选区过大", "Request or selection too large"),
        ),
        ("tab_limit", t("标签页数量达到上限", "Tab limit reached")),
        (
            "preview_failed",
            t("无法显示预览", "Preview could not be displayed"),
        ),
        ("busy", t("窗口正在处理其他操作", "Window is busy")),
    ] {
        rows.push(ExitCode {
            code: super::exit_code(key),
            key,
            description,
        });
    }
    rows
}

fn exit_notes() -> [&'static str; 3] {
    [
        t(
            "选择器取消时返回 1 和 cancelled=true，请停止操作。",
            "Picker cancellation returns 1 and cancelled=true. Stop the operation.",
        ),
        t(
            "未加 --json 的旧式 --query 查询失败时返回 1。",
            "Legacy --query without --json returns 1 on failure.",
        ),
        t(
            "仅在 safeToRetry=true 时考虑重新派发，超时后操作仍可能完成。",
            "Only retry if safeToRetry=true. A timed-out operation may still finish.",
        ),
    ]
}

fn errors() -> String {
    let mut text = format!("FileSkiff {VERSION}\n");
    let _ = writeln!(text, "\n{}", errors_topic().summary);
    for ExitCode {
        code,
        key,
        description,
    } in exit_codes()
    {
        let _ = writeln!(text, "  {code:>2}  {key:<18}{description}");
    }
    text.push('\n');
    for note in exit_notes() {
        line(&mut text, note);
    }
    text
}

fn detail(topic: &Topic) -> String {
    let mut text = format!("FileSkiff {VERSION}   {}\n", topic.syntax());
    line(&mut text, topic.summary);
    if let Some(variant) = topic.variant() {
        block(&mut text, variant.syntax, variant.summary);
    }
    block(&mut text, t("别名", "Aliases"), &topic.aliases.join("  "));
    if topic.pairs.is_empty() {
        line(&mut text, t("单独使用", "Use on its own"));
    } else {
        block(
            &mut text,
            t("可搭配", "Combine with"),
            &topic.pairs.join(" "),
        );
    }
    block(
        &mut text,
        t("互斥选项", "Conflicts with"),
        &topic.conflicts.join(" "),
    );
    let notes = topic.notes();
    if !notes.is_empty() {
        let _ = writeln!(text, "\n{}", t("注意", "Notes"));
        for note in notes {
            line(&mut text, note);
        }
    }
    let _ = writeln!(text, "\n{}", t("示例", "Examples"));
    for example in topic.examples {
        let _ = writeln!(text, "  {example}");
    }
    let _ = writeln!(text, "\n{}", t("返回结果", "Result"));
    for sentence in topic.result.split_inclusive(['。', '！']) {
        line(&mut text, sentence);
    }
    let sample = topic.sample();
    if !sample.is_empty() {
        let _ = writeln!(
            text,
            "\n{}\n  {sample}",
            t("返回示例（节选）", "Sample response (excerpt)")
        );
    }
    text
}
pub(super) fn response(topic: Option<&str>) -> Result<Value> {
    let topic = topic.map(canonical);
    let groups = topics::groups();
    let text = match topic {
        None => overview(&groups),
        Some("errors") => errors(),
        Some(name) => {
            let row = groups
                .iter()
                .flat_map(|g| &g.topics)
                .find(|t| t.name == name)
                .ok_or_else(|| {
                    Failure::invalid(t(
                        "未找到该帮助主题。运行 fileskiff --help 查看命令列表。",
                        "Unknown help topic. Run fileskiff --help to list commands.",
                    ))
                })?;
            detail(row)
        }
    };
    Ok(
        json!({"ok":true,"version":VERSION,"language":i18n::tag(),"topic":topic,"help":text.trim_end()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{Budget, options, perform};
    use std::{
        collections::HashSet,
        time::{Duration, Instant},
    };

    fn help_for(args: &str) -> Result<Value> {
        let parsed = options(
            &args
                .split_ascii_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )?;
        assert_eq!(parsed.mode_query.as_deref(), Some("--help"));
        assert!(parsed.launch.is_empty());
        response(parsed.help_topic.as_deref())
    }

    #[test]
    fn the_overview_matches_every_advertised_command_and_option() {
        let budget = Budget {
            start: Instant::now(),
            limit: Duration::from_secs(2),
            state: Default::default(),
        };
        let caps = perform(
            options(&["--capabilities".into()]).unwrap(),
            String::new(),
            &budget,
        )
        .unwrap();
        let groups = topics::groups();
        let all = groups.iter().flat_map(|g| &g.topics);
        let mut names = HashSet::new();
        for entry in all {
            assert!(names.insert(entry.name), "duplicate {}", entry.name);
            let page = help_for(&format!("--help {}", entry.name)).unwrap();
            assert_eq!(page["topic"], entry.name);
            assert!(page["help"].as_str().unwrap().contains(entry.examples[0]));
            assert!(!entry.result.is_empty());
            for row in page["help"].as_str().unwrap().lines().map(str::trim) {
                if row.starts_with('{') {
                    serde_json::from_str::<Value>(row).unwrap();
                }
            }
        }
        for key in ["commands", "options"] {
            for name in caps[key].as_array().unwrap() {
                assert!(names.contains(name.as_str().unwrap()), "missing {name}");
            }
        }
        let doc = help_for("--help").unwrap();
        assert_eq!(doc["topic"], Value::Null);
        let text = doc["help"].as_str().unwrap();
        assert!(text.contains("--query active") && text.contains("--active-window"));
        assert_eq!(text.matches(&format!("FileSkiff {VERSION}")).count(), 1);
        assert!(!text.contains("FileSkiff command interface v1"));
        assert_eq!(width("--open <目录>"), 13);
        let errors = errors();
        for n in 0..=13 {
            assert_eq!(
                errors
                    .lines()
                    .filter(|l| l.starts_with(&format!("  {n:>2}  ")))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn catalog_uses_the_complete_localized_console_reference() {
        let catalog = help_catalog();
        assert_eq!(catalog["version"], VERSION);
        assert_eq!(catalog["language"], i18n::tag());
        let groups = catalog["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 6);
        let mut names = HashSet::new();
        for group in groups {
            assert!(!group["title"].as_str().unwrap().is_empty());
            for topic in group["topics"].as_array().unwrap() {
                let name = topic["name"].as_str().unwrap();
                assert!(names.insert(name), "duplicate {name}");
                let cli = help_for(&format!("--help {name}")).unwrap();
                let text = cli["help"].as_str().unwrap();
                for field in ["args", "summary", "result", "sample"] {
                    let expected = topic[field]
                        .as_str()
                        .unwrap()
                        .split_whitespace()
                        .collect::<String>();
                    let visible = text.split_whitespace().collect::<String>();
                    assert!(visible.contains(&expected), "{name} missing {field}");
                }
                for field in ["aliases", "pairs", "conflicts", "examples", "notes"] {
                    let values = topic[field].as_array().unwrap();
                    assert!(values.iter().all(|item| item.is_string()));
                }
                for example in topic["examples"].as_array().unwrap() {
                    let command = example.as_str().unwrap();
                    assert!(command.starts_with("fileskiff "));
                    if name != "errors" {
                        assert!(text.contains(command), "{name} example");
                    }
                }
                if name == "query" {
                    assert_eq!(topic["variants"][0]["syntax"], "--query active");
                    assert!(text.contains("--query active"));
                    assert!(topic["variants"][0]["summary"].is_string());
                } else {
                    assert_eq!(topic["variants"], json!([]));
                }
                if name == "errors" {
                    let rows = topic["errors"].as_array().unwrap();
                    assert_eq!(rows.len(), 14);
                    for (expected, row) in rows.iter().enumerate() {
                        assert_eq!(row["code"].as_u64(), Some(expected as u64));
                        assert!(text.contains(row["key"].as_str().unwrap()));
                        assert!(text.contains(row["description"].as_str().unwrap()));
                    }
                } else {
                    assert_eq!(topic["errors"], json!([]));
                }
                if name == "select" {
                    assert_eq!(topic["aliases"], json!(["--locate", "/select,"]));
                    assert_eq!(topic["notes"].as_array().unwrap().len(), 2);
                }
            }
        }
        assert_eq!(names.len(), 45);
        assert!(names.contains("errors"));
    }

    #[test]
    fn topics_are_never_dispatched_as_commands() {
        for name in [
            "gpui",
            "mappings",
            "pick-file",
            "pick-folder",
            "save-file",
            "initial-dir",
            "close-on-stdin-eof",
            "multiple",
            "filter",
            "name",
            "source",
        ] {
            let page = help_for(&format!("--help --{name} --json")).unwrap();
            assert_eq!(page["topic"], name);
            if matches!(name, "pick-file" | "pick-folder" | "save-file") {
                let detail = page["help"].as_str().unwrap();
                assert!(detail.contains("cancelled=true"));
                assert!(detail.contains("\"paths\""));
            }
        }
        let expected = help_for("--help select").unwrap();
        for arg in [
            "-h select",
            "/? select",
            "--help=select",
            "--help --select",
            "--help /select,",
            "--help locate",
            "--json --help select",
            "--help select --json --no-dialog",
        ] {
            assert_eq!(help_for(arg).unwrap(), expected, "{arg}");
        }
        for arg in [
            "--help query active",
            "--help --query active",
            "--help --query",
        ] {
            assert_eq!(help_for(arg).unwrap(), help_for("--help query").unwrap());
        }
        assert_eq!(
            help_for("--help --uninstall").unwrap()["topic"],
            "uninstall"
        );
        for bad in [
            "--help unknown",
            "--help select reuse",
            "--help=----open",
            "--help=",
        ] {
            assert_eq!(help_for(bad).unwrap_err().code, "invalid_argument");
        }
        let literal = options(&["--select".into(), "--".into(), "--help".into()]).unwrap();
        assert!(literal.mode_query.is_none());
    }
}
