//! One row per public command or option. The overview and the topic pages
//! share the spelling, translation and argument syntax in this table.
use super::{Group, Topic};
use crate::i18n::t;

pub(super) fn groups() -> Vec<Group> {
    vec![
        Group {
            title: t("文件操作", "File operations"),
            topics: vec![
                Topic {
                    name: "open",
                    args: t("<目录>...", "<folder>..."),
                    summary: t(
                        "打开文件夹，省略命令也可直接传路径",
                        "Open folders or pass paths directly",
                    ),
                    aliases: "/open,  /n  /e",
                    pairs: "--reuse --new-tab --new-window --window --background --split --if-missing --wait-ready",
                    conflicts: "--activate",
                    examples: &[
                        "fileskiff --open .",
                        "fileskiff --open \"C:\\Windows\" --reuse --wait-ready --json",
                    ],
                    result: t(
                        "目录在标签页中打开。传入文件时会选中它，不会运行它。",
                        "Folders open in tabs. A file is selected without running it.",
                    ),
                },
                Topic {
                    name: "select",
                    args: t("<路径>...", "<path>..."),
                    summary: t(
                        "定位并选中文件或文件夹",
                        "Reveal and select files or folders",
                    ),
                    aliases: "--locate  /select,",
                    pairs: "--reuse --new-tab --new-window --window --tab --pane --skip-missing --if-missing --paths-file --wait-ready --json --no-dialog",
                    conflicts: "--activate",
                    examples: &[
                        "fileskiff --select \"C:\\Windows\\notepad.exe\" --wait-ready --json",
                        "fileskiff --select \"D:\\A.txt\" \"D:\\B.txt\" --skip-missing --reuse",
                    ],
                    result: t(
                        "同目录项目一起选中，跨目录按标签分组。等待就绪后，selection 是活动选区，tabs 是各标签的状态。",
                        "Items in one folder are selected together. Other folders get separate tabs. After readiness, selection contains the active selection and tabs contains each tab's state.",
                    ),
                },
                Topic {
                    name: "preview",
                    args: t("<路径>", "<path>"),
                    summary: t("快速预览一个文件或文件夹", "Open Quick Look for one item"),
                    aliases: "",
                    pairs: "--reuse --new-tab --new-window --window --tab --wait-ready --json",
                    conflicts: "--background --activate --skip-missing --if-missing --split",
                    examples: &["fileskiff --preview \"C:\\Windows\\win.ini\" --wait-ready --json"],
                    result: t(
                        "预览视图打开后返回 previewed=true。无法显示时返回 preview_failed，文件可能已选中。",
                        "An open preview reports previewed=true. On preview_failed the file may already be selected.",
                    ),
                },
                Topic {
                    name: "skip-missing",
                    args: "",
                    summary: t("批量定位时跳过失效路径", "Skip missing paths in a batch"),
                    aliases: "",
                    pairs: "--select --open --paths-file --wait-ready --json",
                    conflicts: "--if-missing --preview",
                    examples: &[
                        "fileskiff --select \"C:\\Windows\\win.ini\" \"C:\\missing.txt\" --skip-missing --wait-ready --json",
                    ],
                    result: t(
                        "skipped 列出缺失项。部分成功时 partial=true，全部缺失时返回 not_found。",
                        "skipped lists missing items. Partial success sets partial=true. If all are missing, the error is not_found.",
                    ),
                },
                Topic {
                    name: "if-missing",
                    args: "parent",
                    summary: t(
                        "目标失效时打开最近存在的父目录",
                        "Open the nearest existing parent",
                    ),
                    aliases: "",
                    pairs: "--select --open --reuse --wait-ready --json",
                    conflicts: "--skip-missing --preview",
                    examples: &[
                        "fileskiff --select \"C:\\Windows\\old\\missing.txt\" --if-missing parent --wait-ready --json",
                    ],
                    result: t(
                        "fallback 列出原路径和实际目录，缺失的文件不会被选中。",
                        "fallback lists requested and actual paths. Missing files are never selected.",
                    ),
                },
                Topic {
                    name: "paths-file",
                    args: t("<文件>|-", "<file>|-"),
                    summary: t(
                        "从 JSON 清单或标准输入读取路径",
                        "Read paths from a JSON file or stdin",
                    ),
                    aliases: "",
                    pairs: "--select --open --skip-missing --if-missing --wait-ready --json",
                    conflicts: "--activate",
                    examples: &[
                        "fileskiff --select --paths-file \"D:\\files.json\" --skip-missing --wait-ready --json",
                        "fileskiff --select --paths-file - --wait-ready --json",
                    ],
                    result: t(
                        "按命令行中的路径处理。清单为 UTF-8 字符串数组，最多 20000 项、8 MiB。用 - 时写完须关闭输入流。",
                        "Paths are processed like arguments. Use a UTF-8 array of strings, up to 20000 paths and 8 MiB. Close stdin after writing to -.",
                    ),
                },
            ],
        },
        Group {
            title: t("窗口控制", "Window controls"),
            topics: vec![
                Topic {
                    name: "reuse",
                    args: "",
                    summary: t(
                        "优先复用已打开相同目录的标签",
                        "Prefer a tab already showing the folder",
                    ),
                    aliases: "",
                    pairs: "--open --select --preview --window --background --wait-ready --json",
                    conflicts: "--new-tab --new-window",
                    examples: &[
                        "fileskiff --open \"C:\\Windows\" --reuse",
                        "fileskiff --select \"C:\\Windows\\notepad.exe\" --reuse --wait-ready --json",
                    ],
                    result: t(
                        "先查找相同目录，包括双栏。未命中时在最近使用的可见窗口新增标签，没有可用窗口才新建窗口。reused 表示是否复用了窗口，createdTabs 列出新增标签。",
                        "Both panes are searched. If no tab matches, a tab opens in the most recent visible window. A new window opens only if needed. reused refers to the window and createdTabs lists new tabs.",
                    ),
                },
                Topic {
                    name: "new-tab",
                    args: "",
                    summary: t(
                        "在已有窗口中新建标签页",
                        "Open a new tab in an existing window",
                    ),
                    aliases: "",
                    pairs: "--open --select --preview --window --background --split --wait-ready",
                    conflicts: "--reuse --new-window --tab --pane --activate",
                    examples: &["fileskiff --open \"C:\\Windows\" --new-tab --background"],
                    result: t(
                        "即使目录已打开也会新增标签。没有可用窗口时新建窗口。",
                        "A fresh tab opens even if the folder is already open. A window is created if needed.",
                    ),
                },
                Topic {
                    name: "new-window",
                    args: "",
                    summary: t(
                        "强制新建窗口，默认采用此方式",
                        "Force a new window (the default)",
                    ),
                    aliases: "",
                    pairs: "--open --select --preview --split --background --maximized --wait-ready",
                    conflicts: "--reuse --new-tab --window --tab --pane --activate",
                    examples: &["fileskiff --open . --new-window"],
                    result: t(
                        "返回新窗口的 hwnd 和 pid。现有窗口不受影响。",
                        "Returns the new hwnd and pid. Existing windows are unchanged.",
                    ),
                },
                Topic {
                    name: "window",
                    args: "<HWND>",
                    summary: t("指定窗口，默认在该窗口内复用", "Target a window by handle"),
                    aliases: "",
                    pairs: "--open --select --preview --activate --tab --pane --new-tab --current-dir --selection",
                    conflicts: "--new-window --query",
                    examples: &[
                        "fileskiff --list-windows --json",
                        "fileskiff --open . --window 123456 --new-tab",
                    ],
                    result: t(
                        "先用 --list-windows 取得十进制或十六进制句柄。目标失效时返回 window_not_found，不会改用其他窗口。",
                        "Get a handle with --list-windows. Decimal and hexadecimal handles work. A missing target returns window_not_found without switching to another window.",
                    ),
                },
                Topic {
                    name: "tab",
                    args: "<ID>",
                    summary: t("指定标签页，需配合 --window", "Target a tab with --window"),
                    aliases: "",
                    pairs: "--window --activate --open --select --preview --pane",
                    conflicts: "--new-tab --new-window --split",
                    examples: &[
                        "fileskiff --query 123456 --json",
                        "fileskiff --activate --window 123456 --tab tab2",
                    ],
                    result: t(
                        "使用 tabs 中的 id。标识只在所属窗口内有效，标签关闭后返回 tab_not_found。",
                        "Use an id from tabs. It is local to its window. Closed tabs return tab_not_found.",
                    ),
                },
                Topic {
                    name: "pane",
                    args: "<left|right>",
                    summary: t(
                        "指定左栏或右栏，需配合 --window",
                        "Target a pane with --window",
                    ),
                    aliases: "",
                    pairs: "--window --tab --activate --open --select",
                    conflicts: "--new-tab --new-window --split",
                    examples: &["fileskiff --activate --window 123456 --pane right"],
                    result: t(
                        "activePane 表示活动栏。right 要求标签已经启用双栏。",
                        "activePane identifies the active pane. The right pane requires a split tab.",
                    ),
                },
                Topic {
                    name: "activate",
                    args: "",
                    summary: t("激活指定窗口、标签页或栏", "Activate a window, tab or pane"),
                    aliases: "",
                    pairs: "--window --tab --pane --wait-ready --json",
                    conflicts: "--open --select --preview --background --new-tab --new-window --split",
                    examples: &[
                        "fileskiff --activate --window 123456 --tab tab2 --wait-ready --json",
                    ],
                    result: t(
                        "必须指定 --window。激活后保留原选区。",
                        "Requires --window. The existing selection is preserved.",
                    ),
                },
                Topic {
                    name: "split",
                    args: "",
                    summary: t("在双栏中并排打开两个目录", "Open two folders side by side"),
                    aliases: "",
                    pairs: "--open --select --new-window --new-tab --window",
                    conflicts: "--tab --pane --activate --preview",
                    examples: &[
                        "fileskiff --open \"C:\\Windows\" \"C:\\Windows\\System32\" --split",
                    ],
                    result: t(
                        "需要两个不同的目录组，按顺序放入新标签的左右栏。",
                        "Exactly two distinct folder groups open in order in a new tab's left and right panes.",
                    ),
                },
                Topic {
                    name: "background",
                    args: "",
                    summary: t("后台打开，避免抢占焦点", "Open without requesting focus"),
                    aliases: "",
                    pairs: "--open --select --new-tab --new-window --reuse --window",
                    conflicts: "--activate --maximized --preview",
                    examples: &["fileskiff --open . --new-tab --background"],
                    result: t(
                        "新增后台标签时保留原活动标签。复用活动栏仍可能改变其内容，目标信息见 results。",
                        "A new background tab keeps the active tab in place. Reusing the active pane can change its contents. See results for the target.",
                    ),
                },
                Topic {
                    name: "maximized",
                    args: "",
                    summary: t("最大化打开窗口", "Maximize the window"),
                    aliases: "",
                    pairs: "--open --select --preview --new-window --window",
                    conflicts: "--background",
                    examples: &["fileskiff --open . --maximized"],
                    result: t(
                        "请求最大化窗口。实际焦点由 Windows 决定。",
                        "Requests a maximized window. Windows controls foreground focus.",
                    ),
                },
            ],
        },
        Group {
            title: t("状态查询", "Status queries"),
            topics: vec![
                Topic {
                    name: "list-windows",
                    args: "",
                    summary: t("列出可访问的青屿窗口", "List accessible FileSkiff windows"),
                    aliases: "",
                    pairs: "--json --index-root",
                    conflicts: "--window --wait-ready",
                    examples: &["fileskiff --list-windows --json"],
                    result: t(
                        "windows 包含窗口句柄、进程号、目录和标签数量。没有窗口时返回空数组。",
                        "windows lists handles, process IDs, paths and tab counts. An empty array means no windows.",
                    ),
                },
                Topic {
                    name: "query",
                    args: "<HWND>",
                    summary: t("读取指定窗口的完整状态", "Read a window by handle"),
                    aliases: "",
                    pairs: "--json --request-id --timeout-ms",
                    conflicts: "--window --active-window --wait-ready",
                    examples: &[
                        "fileskiff --query active --json",
                        "fileskiff --query 123456 --json",
                    ],
                    result: t(
                        "返回 path、selection 和 tabs，可读取各标签和双栏的独立选区。只接受前台青屿窗口时，请用 --active-window。",
                        "Returns path, selection and tabs, including selections in both panes. Use --active-window to require foreground FileSkiff.",
                    ),
                },
                Topic {
                    name: "active-window",
                    args: "",
                    summary: t(
                        "仅当前台窗口是青屿时成功，不回退",
                        "Require FileSkiff in front. No fallback.",
                    ),
                    aliases: "",
                    pairs: "--json --request-id --timeout-ms",
                    conflicts: "--query --window --wait-ready",
                    examples: &["fileskiff --active-window --json"],
                    result: t(
                        "若终端等其他应用在前台，返回 window_not_found（退出码 6）。需要最近使用的可见青屿窗口时，用 --query active。",
                        "If a terminal or another app is in front, the error is window_not_found (exit 6). Use --query active for the most recent visible FileSkiff window.",
                    ),
                },
                Topic {
                    name: "current-dir",
                    args: "",
                    summary: t("读取活动栏的当前目录", "Get the active folder"),
                    aliases: "",
                    pairs: "--window --json --request-id",
                    conflicts: "--wait-ready --tab --pane",
                    examples: &[
                        "fileskiff --current-dir --json",
                        "fileskiff --current-dir --window 123456 --json",
                    ],
                    result: t(
                        "path 为目录，view 表示目录或搜索视图。未指定句柄时按 --query active 选择窗口。",
                        "path is the folder and view indicates a directory or search. Without a handle this follows --query active.",
                    ),
                },
                Topic {
                    name: "selection",
                    args: "",
                    summary: t("读取当前选中的文件和文件夹", "Get the current selection"),
                    aliases: "",
                    pairs: "--window --json --request-id",
                    conflicts: "--wait-ready --tab --pane",
                    examples: &[
                        "fileskiff --selection --json",
                        "fileskiff --selection --window 123456 --json",
                    ],
                    result: t(
                        "selection 为完整路径数组。选区过大时返回 too_large。未指定句柄时按 --query active 选择窗口。",
                        "selection is an array of full paths. Oversized selections return too_large. Without a handle this follows --query active.",
                    ),
                },
            ],
        },
        Group {
            title: t("自动化", "Automation"),
            topics: vec![
                Topic {
                    name: "wait-ready",
                    args: "",
                    summary: t(
                        "等待目录加载、选区或预览就绪",
                        "Wait for the folder, selection or preview",
                    ),
                    aliases: "",
                    pairs: "--open --select --preview --activate --timeout-ms --json --no-dialog",
                    conflicts: "--query --list-windows --active-window --current-dir --selection",
                    examples: &[
                        "fileskiff --select \"C:\\Windows\\notepad.exe\" --wait-ready --timeout-ms 5000 --json --no-dialog",
                    ],
                    result: t(
                        "status=ready 表示操作已确认，无需关闭窗口。省略时通常只确认已派发，status=accepted。",
                        "status=ready confirms completion without waiting for the window to close. Without this option status=accepted confirms dispatch only.",
                    ),
                },
                Topic {
                    name: "timeout-ms",
                    args: t("<毫秒>", "<ms>"),
                    summary: t(
                        "设置超时，默认 5000 毫秒",
                        "Set the timeout in ms (default 5000)",
                    ),
                    aliases: "",
                    pairs: "--wait-ready --json --no-dialog --request-id",
                    conflicts: "",
                    examples: &["fileskiff --open . --wait-ready --timeout-ms 5000 --json"],
                    result: t(
                        "范围为 1 到 120000 毫秒。超时返回 timeout。仅在 safeToRetry=true 时考虑重试。",
                        "Valid range is 1 to 120000 ms. A timeout returns timeout. Only consider retrying when safeToRetry=true.",
                    ),
                },
                Topic {
                    name: "json",
                    args: "",
                    summary: t(
                        "输出一行 UTF-8 JSON",
                        "Write one UTF-8 JSON object per line",
                    ),
                    aliases: "",
                    pairs: "--wait-ready --request-id --no-dialog --query --help",
                    conflicts: "",
                    examples: &[
                        "fileskiff --query active --json",
                        "fileskiff --help select --json",
                    ],
                    result: t(
                        "标准输出只含 JSON，诊断写入标准错误。根据 ok、error 和退出码判断结果。",
                        "Only JSON goes to stdout. Diagnostics go to stderr. Check ok, error and the exit code.",
                    ),
                },
                Topic {
                    name: "no-dialog",
                    args: "",
                    summary: t("禁止弹出命令错误提示", "Suppress command error dialogs"),
                    aliases: "",
                    pairs: "--open --select --preview --wait-ready --json",
                    conflicts: "",
                    examples: &[
                        "fileskiff --select \"C:\\missing.txt\" --wait-ready --no-dialog --json",
                    ],
                    result: t(
                        "失败返回非零退出码。配合 --json 可读取 error、message 和 safeToRetry。",
                        "Failures return nonzero. Add --json for error, message and safeToRetry.",
                    ),
                },
                Topic {
                    name: "request-id",
                    args: "<ID>",
                    summary: t(
                        "指定请求标识，关联并发回执",
                        "Correlate requests and replies",
                    ),
                    aliases: "",
                    pairs: "--json --wait-ready --query --timeout-ms",
                    conflicts: "",
                    examples: &["fileskiff --query active --json --request-id app-1"],
                    result: t(
                        "回执包含 requestId。使用 1 到 128 个 ASCII 字母、数字或 . _ : -。重复的标识不会合并请求。",
                        "Replies include requestId. Use 1 to 128 ASCII letters, digits or . _ : -. Repeated IDs do not merge requests.",
                    ),
                },
                Topic {
                    name: "capabilities",
                    args: "",
                    summary: t(
                        "查询版本、命令和功能限制",
                        "List version, commands and limits",
                    ),
                    aliases: "",
                    pairs: "--json --request-id",
                    conflicts: "--wait-ready --window",
                    examples: &["fileskiff --capabilities --json"],
                    result: t(
                        "返回 apiVersion、version、commands、options 和 limits，不打开窗口。",
                        "Returns apiVersion, version, commands, options and limits without opening a window.",
                    ),
                },
                Topic {
                    name: "index-root",
                    args: t("<目录>", "<folder>"),
                    summary: t(
                        "限定索引和窗口复用范围",
                        "Limit indexing and window reuse to a scope",
                    ),
                    aliases: "",
                    pairs: "--open --select --reuse --list-windows",
                    conflicts: "",
                    examples: &["fileskiff --open . --index-root ."],
                    result: t(
                        "可以重复指定目录。限定索引范围不会限制文件访问。",
                        "Repeat to include more folders. Index scope does not restrict file access.",
                    ),
                },
            ],
        },
        Group {
            title: t("其他", "Other"),
            topics: vec![
                Topic {
                    name: "help",
                    args: t("[命令]", "[command]"),
                    summary: t(
                        "查看概览或单个命令的帮助",
                        "Show all commands or help on one topic",
                    ),
                    aliases: "-h  /?",
                    pairs: "--json --request-id --no-dialog",
                    conflicts: "",
                    examples: &[
                        "fileskiff --help select",
                        "fileskiff --help reuse",
                        "fileskiff --help query --json",
                    ],
                    result: t(
                        "帮助跟随应用语言。使用 --json 时，help 字段包含相同的帮助文字。",
                        "Help follows the app language. With --json the help field contains the same text.",
                    ),
                },
                Topic {
                    name: "version",
                    args: "",
                    summary: t("显示当前版本", "Show the current version"),
                    aliases: "",
                    pairs: "--json --request-id",
                    conflicts: "--wait-ready --window",
                    examples: &["fileskiff --version"],
                    result: t(
                        "显示 FileSkiff 版本号。加 --json 可同时读取命令能力。",
                        "Shows the FileSkiff version. Add --json for capabilities.",
                    ),
                },
                Topic {
                    name: "quicker-fm",
                    args: t("<操作>", "<operation>"),
                    summary: t(
                        "调用 Quicker 文件管理器协议",
                        "Use the Quicker file manager protocol",
                    ),
                    aliases: "",
                    pairs: "",
                    conflicts: "",
                    examples: &[
                        "fileskiff --quicker-fm describe",
                        "fileskiff --quicker-fm call --request-file \"D:\\request.json\"",
                    ],
                    result: t(
                        "使用独立的协议回执。describe 查询能力，call 从指定文件读取请求。",
                        "Uses a separate protocol. describe reports capabilities and call reads the specified request file.",
                    ),
                },
                Topic {
                    name: "uninstall",
                    args: "",
                    summary: t(
                        "打开清理与卸载向导",
                        "Open the cleanup and uninstall wizard",
                    ),
                    aliases: "",
                    pairs: "",
                    conflicts: "",
                    examples: &["fileskiff --uninstall"],
                    result: t(
                        "单独使用。打开向导后需要用户确认才能卸载。",
                        "Use alone. The wizard asks for confirmation before removal.",
                    ),
                },
            ],
        },
    ]
}
