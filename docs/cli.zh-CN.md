# FileSkiff 命令行与第三方接入

**适用版本**　2.0.0-preview.54 开发版，命令能力版本 `apiVersion=1`。桌面程序内置这套接口，调用端不需要安装 Quicker、插件、常驻服务或 SDK。本文中的 HWND 和标签 ID 是示例值。

## 最短接入路径

在「设置 → 系统集成」启用用户 PATH 后，重新打开终端。已有固定入口的用户直接运行以下命令。

```powershell
fileskiff --capabilities --json
fileskiff --open "C:\Windows" --reuse --wait-ready --json --no-dialog
fileskiff --select "C:\Windows\notepad.exe" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog --request-id clip-123
fileskiff --list-windows --json
fileskiff --query active --json
```

1. 程序优先使用可信的固定入口 `%LOCALAPPDATA%\QingyuExplorer\Commands\fileskiff.exe`。也可以使用已确认来源的主程序绝对路径。工作目录由外部文件决定时，避免从该目录查找同名程序。不要记录含版本号的缓存文件名，也不要把任务栏的图形启动器当作命令行入口。
2. 用 `--capabilities --json` 检查入口。要求退出码 0、`ok=true`、`apiVersion=1`，并检查实际需要的 `commands` 和 `options`。`version` 表示程序版本，`executable` 是此次解析出的主程序路径，`limits` 给出批量、快照和超时上限。安装或更新后重新探测。缺少程序和缺少某一项能力应分别记录。
3. 传入独立的 argv 参数。路径使用绝对路径，保留空格、逗号、百分号、中文及 Emoji。避免经过 cmd 或拼接脚本。相对路径以客户端的工作目录为基准，`--` 之后的所有参数均作字面路径。JSON 清单中的反斜杠遵循 JSON 转义。
4. 同时读取 stdout 和 stderr，等待**命令进程**结束。`--json` 在重定向的 stdout 上写一行 UTF-8 JSON，无 BOM，诊断走 stderr。`--wait-ready` 等待真实目录数据、选区和指定的预览视图。程序无需关闭。直接运行主程序且只传普通图形参数时，进程就是窗口本身。自动化调用请显式使用 `--json --no-dialog`。
5. 导航命令以退出码、`requestId`、`ok` 和 `status` 联合判断。要让用户亲自选择文件，请使用[交互式文件选择器](#交互式文件选择器)，检查 `cancelled` 和 `paths`。请允许回执出现新字段，避免把包含私人路径的 stdout 直接记录到公共日志。

## 在青屿中查看帮助

打开「设置 → 系统集成 → 命令帮助」，按命令名、关键词或错误码搜索，例如 `select` 或「定位」。点选 `--select` 查看详细用法，点击任一示例旁的复制按钮即可单独复制该示例。

也可以在「系统集成」的命令示例中直接点击命令查看详情，点击右侧图标复制。查看或复制示例不会执行命令，也无需配置 `PATH`。要在终端中使用复制的 `fileskiff` 短命令，请先将它加入用户 `PATH` 并重新打开终端。

## 在终端查看帮助

`fileskiff --help` 按功能分组显示命令。帮助文字跟随「设置 → 常规 → 语言」的选择，支持简体中文、繁体中文、英语、日语和韩语。选择「跟随系统」时，返回的 `language` 是实际显示语言的代码。命令名、选项名和 JSON 字段名保持不变。

| 想了解什么 | 在终端运行 |
| --- | --- |
| 全部命令和选项 | `fileskiff --help` |
| 对照退出码和 JSON 错误名 | `fileskiff --help errors` |
| 怎样定位一个或多个文件 | `fileskiff --help select` |
| 如何让用户选择文件或保存路径 | `fileskiff --help pick-file`、`fileskiff --help save-file` |
| 如何选择复用的窗口和标签 | `fileskiff --help reuse` |
| 如何读取标签和选区 | `fileskiff --help query` |
| 如何只查询真正处于前台的青屿窗口 | `fileskiff --help active-window` |

单项帮助说明用途、可组合和互斥的选项、示例及返回结果。主题名可带或省略 `--`，例如 `fileskiff --help --select`、`fileskiff --help select` 和 `fileskiff --help=select` 等效。查询选项本身时，建议省略开头的两个短横线。例如 `fileskiff --help json` 解释 JSON 选项，`fileskiff --help --json` 则以 JSON 输出帮助总览。查看帮助不会执行示例中的操作。也可用 `-h` 或 `/?` 打开帮助。

**终端在前台时，用哪个查询命令？** 如果你刚从青屿切换到 PowerShell，`fileskiff --query active --json` 会查找最近使用的可见青屿窗口。此时 `fileskiff --active-window --json` 会返回 `window_not_found`（退出码 6），因为系统前台窗口是终端。青屿在前台时，两条命令都查询该窗口。最小化窗口仍可能被 `--query active` 选中，此时 `minimized=true`、`foreground=false`。`--active-window` 不返回最小化窗口。

程序可用 `fileskiff --help <主题> --json` 获取本地化帮助。下面的 PowerShell 示例直接显示帮助正文。

```powershell
$reply = fileskiff --help select --json | ConvertFrom-Json
$reply.help
```

返回的单行 JSON 包含 `ok`、`requestId`、`version`、`language`、`topic` 和 `help`。`language` 表示帮助语言，如 `zh-CN`。`topic` 是不带 `--` 的标准名称，如 `select`，查看总览时为 `null`。未知主题返回退出码 2，加 `--json` 时可读取 `error=invalid_argument`。判断程序是否支持某项功能时使用 `--capabilities --json`，避免依赖本地化帮助的具体措辞。

命令行与 `Win+E` 相互独立。按 `Ctrl+Shift+P` 可修改应用内快捷键。若要从其他应用唤出青屿，可在「设置 → 系统集成」开启「使用 Win+E 打开青屿」。窗口全部关闭后，青屿仍在托盘运行。选择「退出青屿」才会停止后台服务。

## 交互式文件选择器

从 `2.0.0-preview.54` 起，调用程序可以打开青屿的独立选择窗口。先运行 `fileskiff --capabilities --json`，确认 `commands` 包含所需命令。程序已经知道目标路径时用 `--select` 定位，需要用户决定选哪些文件时用 `--pick-file`。这组命令需要调用方主动发起，不会改变其他程序的默认对话框。

```powershell
fileskiff --pick-file --filter "*.zip;*.7z" --source downloads --json
fileskiff --pick-file --multiple --source shelf --json
fileskiff --pick-folder --initial-dir "C:\Windows" --json
fileskiff --save-file --name "项目资料" --filter "*.zip" --json
```

| 参数 | 作用 |
| --- | --- |
| `--pick-file` | 选择一个已有文件。加 `--multiple` 可多选，重复路径只返回一次。可以从暂存清单中选取不同目录的文件。 |
| `--pick-folder` | 选择一个已有文件夹，或直接确认当前目录。 |
| `--save-file` | 选择保存位置和文件名。加 `--name "项目资料.zip"` 可预填文件名，目录用 `--initial-dir` 指定。 |
| `--filter "*.png;*.jpg"` | 用于选文件和另存。按分号分隔扩展名模式，支持 `*.tar.gz`，忽略大小写。省略参数或单独用 `*.*` 可接受所有文件。请在命令行中给整个模式加引号。 |
| `--initial-dir DIR` | 设置起始目录，目录必须已存在。 |
| `--source NAME` | 指定起始视图。可选 `shelf` 暂存、`search` 搜索、`recent` 最近、`favorites` 常用位置、`tabs` 已打开的目录、`downloads` 下载。 |
| `--index-root DIR` | 可重复指定，限定索引范围并使用对应的配置范围。用户仍可浏览其他目录。 |

**返回时机。** 三个模式互斥，每次调用独立等待用户确认或取消。请在后台任务中等待进程结束。默认输出一行 UTF-8 JSON，兼容 `--json` 和 `--no-dialog`，后者仍会显示选择器。请勿混用导航与窗口路由选项，选择器也不接受 `--wait-ready`、`--timeout-ms` 或 `--request-id`。

**确认时**退出码为 0，`paths` 包含一个或多个绝对路径。添加 `--filter "*.zip"` 后，另存文件名若没有扩展名，青屿会补上 `.zip`。多个扩展名时使用第一项。已有同名文件时，青屿会请求确认。**青屿只返回路径，不创建或覆盖文件。** 调用程序应在实际读写前再检查目标，处理权限、文件变化和同名冲突。

```json
{"ok":true,"cancelled":false,"paths":["D:\\资料\\项目资料.zip","E:\\归档\\演示.7z"]}
```

**取消或关闭窗口时**退出码为 1。此时应停止操作，保留原有选择，避免重复弹窗。参数错误返回 2，窗口启动失败返回 8。失败时检查 `error` 和 `message`，不要把空输出或损坏的 JSON 当成用户确认。

```json
{"ok":false,"cancelled":true,"error":"cancelled","paths":[]}
```

PowerShell 7 调用示例。只有用户确认后才把文件路径传给后续步骤。

```powershell
$exe = Join-Path $env:LOCALAPPDATA 'QingyuExplorer\Commands\fileskiff.exe'
$raw = & $exe --pick-file --multiple --filter '*.zip;*.7z' --json
$code = $LASTEXITCODE
if (-not $raw) { throw '青屿未返回选择结果' }
$result = $raw | ConvertFrom-Json -ErrorAction Stop
if ($code -eq 1 -and $result.cancelled -eq $true) { return }
if ($code -ne 0 -or $result.ok -ne $true -or -not $result.paths.Count) {
    throw "未能选择文件 $($result.error) $($result.message)"
}
$result.paths
```

## 命令与组合

| 命令 | 行为 |
| --- | --- |
| `--open DIR...` | 在目标目录浏览。直接传目录也可以。传文件时在上一级定位，不执行该文件。 |
| `--select PATH...`、`--locate PATH...` | 在各自的父目录中选中文件或文件夹，包括 EXE、快捷方式和隐藏项。直接传文件路径行为相同。 |
| `--pick-file`、`--pick-folder`、`--save-file` | [等待用户确认路径或取消](#交互式文件选择器)，独立于下面的导航路由、超时和重试规则。 |
| `--preview PATH` | 在目录中定位单个文件或文件夹，并打开快速预览。要求等待时确认预览界面已打开，检查 `previewed`。不保证视频首帧解码或全部内容读取完成。 |
| `--activate --window HWND [--tab ID] [--pane left/right]` | 激活指定窗口、标签或栏，保留已有选区。无路径时指定标签或栏也可激活。 |
| `--query HWND`、`--query active` | 读取完整窗口快照。`active` 优先选前台青屿，其次取最近使用且可见的青屿窗口，包含最小化窗口。 |
| `--list-windows` | `windows` 数组包含同一主程序、用户配置及会话内可访问的窗口。无窗口时返回空数组。 |
| `--active-window` | 仅在系统前台窗口确实是青屿时返回其快照。其他程序在前台时返回 `window_not_found`。 |
| `--current-dir [--window HWND]`、`--selection [--window HWND]` | 返回活动栏的 `path`、`view`、窗口及标签标识。后者还返回 `selection`。省略句柄时采用 `--query active` 的窗口选择规则。 |
| `--capabilities`、`--version`、`--help [主题]` | 查询能力、版本或[命令帮助](#在终端查看帮助)。可加 `--json`。 |
| `--uninstall` | 单独使用，交互式打开清理与卸载向导。 |
| `/select,PATH`、`/open,PATH`、`/e`、`/n` | 常用 Explorer 调用形式。逗号只分隔开关前缀。支持 `shell:Desktop`、`shell:Downloads`、`shell:Documents`、`shell:Pictures`、`shell:Profile` 等文件系统别名。侧栏可打开内置回收站。要从命令行直接指定回收站、此电脑等虚拟 Shell 对象，或使用 `/root`，仍需 Explorer。 |

查询类命令每次选一个，不能和导航、选区修改、等待就绪参数混用。`--query` 自带句柄或 `active`，不要再附加 `--window`。独立的 `--quicker-fm describe` 和 `--quicker-fm call --request-file FILE` 沿用[已有接入协议](../README.zh-CN.md)，不与本表的 JSON 回执参数混用。程序内部通信和维护开关不对外提供。

### 路由优先级

| 参数 | 规则 |
| --- | --- |
| `--new-window` | 强制新建窗口。未指定模式且未指定 HWND 时采用此行为。 |
| `--reuse` | 优先匹配第一个目标目录，检查各窗口活动及非活动标签、双栏。激活命中的栏，刷新并滚动到选中项。没有命中时在最近使用的可见窗口新增标签，没有可用窗口才新建。 |
| `--new-tab` | 即使目录已经打开也新建标签。选择最近使用的可见窗口，无可用窗口时新建窗口。 |
| `--window HWND` | 仅操作指定的顶层窗口，十进制或 `0x` 十六进制正整数。默认在该窗口复用，也可和 `--new-tab` 组合。无效、已关闭、不可访问的窗口直接失败。 |
| `--tab ID`、`--pane left` 或 `--pane right` | 要求 `--window`。优先使用指定标签或指定栏，允许把它导航到新目录。未指定栏时用该标签的活动栏。不能一次操作多个目录组，右栏必须已存在。 |
| `--split` | 恰好两个不同目录组，按传入顺序在一个新双栏标签左右打开。 |
| `--background` | 避免主动抢前台，在已有窗口新建标签时保留原活动标签。复用已有活动栏时其内容仍可变化。要保持当前内容，用 `--new-tab --background`。 |
| `--maximized` | 请求最大化窗口。Windows 按前台权限和显示器状态决定实际焦点，以快照为准。 |
| `--index-root DIR` | 可重复，用于限制索引范围和分离测试会话。自动复用匹配相同索引范围的窗口。显式指定句柄并给定范围时也校验该范围。这不是文件访问沙箱。 |

三个窗口模式互斥。`--new-window` 和 `--window` 互斥。`--tab`、`--pane`、`--activate` 不能和 `--split`、`--new-tab` 组合。`--activate` 不带路径。`--background` 不和激活、最大化、预览组合。显式句柄可恢复隐藏窗口，自动复用跳过隐藏窗口。最小化窗口可以命中，前台请求会尝试恢复，后台请求不主动恢复。

批量命令只选择一个窗口，各组在这个窗口中独立处理，避免把一个请求拆散到多个窗口。同路径有多个候选时优先当前标签和活动栏。普通浏览不会关闭已有标签以腾出空间，单个窗口最多 24 个标签。UI 正在处理其他模态操作或未保存预览编辑时，引导用户处理后再试。

```powershell
fileskiff --select "D:\下载\A.zip" --reuse --wait-ready --json
fileskiff --open "D:\图片" --new-tab --background --wait-ready --json
fileskiff --open "D:\下载" "D:\图片" --split --new-window --wait-ready --json
fileskiff --window 123456 --tab tab2 --pane right --select "D:\图片\A.png" --wait-ready --json
fileskiff --window 123456 --activate --tab tab1 --wait-ready --json
fileskiff --selection --window 123456 --json
```

### 批量定位和失效路径

默认遇到缺失路径会在派发前整批失败。按首次出现的顺序分组，同目录项一起选中，同一路径去重。第一组是前台目标。不同目录默认使用不同标签。`--skip-missing` 与 `--if-missing parent` 互斥，都不能用于快速预览。

```powershell
fileskiff --select "D:\A.txt" "D:\B.txt" "D:\C.txt" --skip-missing --reuse --wait-ready --json --no-dialog
fileskiff --select "D:\项目\已删除\旧文件.txt" --if-missing parent --wait-ready --json
fileskiff --select --paths-file "D:\请求\files.json" --reuse --wait-ready --timeout-ms 15000 --json
```

- `--skip-missing` 只跳过找不到的目标。成功时 `partial=true` 表示有遗漏，`skipped` 给出路径。所有目标都缺失时返回 `not_found` 和 `skipped`。权限、格式、容量错误会单独报错。
- `--if-missing parent` 向上查找最近仍存在的父目录，打开实际目录，不伪造原文件的选区。查看 `fallback` 中的 `requested` 和 `path`。若目录内还有其他有效请求，仍会选中这些有效项。
- `--paths-file FILE` 在所在参数位置插入路径。用 `--paths-file -` 从 stdin 读取至 EOF，写完及时关闭。内容是 UTF-8 JSON 非空字符串数组，可带 UTF-8 BOM。用私有的临时文件时由调用者删除。每次至多一份清单，清单及解析后的通信请求各限 8 MiB，最多 20,000 个路径，实际还受快照大小限制。长路径列表应分批处理。

```json
["D:\\项目\\A.txt","D:\\项目\\有 空格, & 100% 🚀.txt","D:\\图片\\B.png"]
```

## 回执、超时和重试

| 开关 | 约定 |
| --- | --- |
| `--wait-ready` | 窗口加载真实目录并核对本次各组选区后再回执。后台请求也会加载目标标签。没有此参数时只承诺成功派发。 |
| `--timeout-ms N` | 1 至 120000 毫秒，默认 5000。覆盖客户端解析、读取清单、路由、派发及等待。外层创建进程和回收输出也有耗时，调用端总超时应留出余量，如 10 秒。 |
| `--json` | 导航、能力查询、版本、帮助及错误均返回一行 JSON。旧查询命令已有 JSON 输出。 |
| `--no-dialog` | 由调用者处理失败。自动化参数错误不会触发错误弹窗。Windows 的系统权限提示不受此参数控制。 |
| `--request-id ID` | 1 至 128 个 ASCII 字符，可用字母、数字、点、短横线、下划线和冒号。省略时主程序自动生成。建议每个请求使用独立的 UUID。 |

以下 JSON 是便于阅读的字段节选。实现输出单行。等待就绪成功的例子使用普通文件定位。

```json
{
  "ok":true, "status":"ready", "requestId":"clip-123", "safeToRetry":false,
  "hwnd":"123456", "pid":5804, "visible":true, "foreground":true, "minimized":false,
  "reused":true, "tabId":"tab1", "createdTabs":[], "activeTab":0, "activeTabId":"tab1",
  "activePane":"left", "view":"directory", "path":"C:\\Windows",
  "selection":["C:\\Windows\\notepad.exe"], "selectionCount":1, "truncated":false,
  "ready":true, "previewed":false, "partial":false, "skipped":[], "fallback":[],
  "results":[{"tabId":"tab1","pane":"left","path":"C:\\Windows","selectionCount":1,"ready":true}]
}
```

没有要求等待时，退出码 0 和 `accepted` 只确认已派发。需要定位保证时，请在原请求中加 `--wait-ready`。

```json
{"ok":true,"requestId":"clip-124","status":"accepted","ready":false,"hwnd":"123456","pid":5804,"safeToRetry":false}
```

缺失路径与派发后超时的处理不同。

```json
{"ok":false,"requestId":"clip-125","error":"not_found","message":"D:\\deleted.txt: file not found","safeToRetry":true,"skipped":[]}
```

```json
{"ok":false,"requestId":"clip-126","error":"timeout","message":"The command deadline expired.","safeToRetry":false,"skipped":[]}
```

```json
{"ok":true,"status":"ready","partial":true,"skipped":[],"path":"D:\\项目","selection":[],"fallback":[{"requested":"D:\\项目\\旧文件.txt","path":"D:\\项目"}]}
```

### 读取标签与双栏

```json
{
  "ok":true,"schema":2,"hwnd":"123456","pid":5804,
  "activeTab":0,"activeTabId":"tab1","activePane":"left","path":"D:\\下载",
  "selection":["D:\\下载\\A.zip"],"ready":true,"minimized":false,"foreground":true,
  "tabs":[
    {"id":"tab1","title":"下载","path":"D:\\下载","active":true,"activePane":"left",
     "ready":true,"split":true,"selection":["D:\\下载\\A.zip"],
     "panes":{"left":{"path":"D:\\下载","selection":["D:\\下载\\A.zip"],"ready":true},
              "right":{"path":"D:\\图片","selection":["D:\\图片\\B.png"],"ready":true}}},
    {"id":"tab2","title":"文档","path":"D:\\文档","active":false,"activePane":"left",
     "ready":true,"split":false,"selection":["D:\\文档\\C.txt"],
     "panes":{"left":{"path":"D:\\文档","selection":["D:\\文档\\C.txt"],"ready":true},"right":null}}
  ]
}
```

- `hwnd` 为十进制字符串，`pid` 为数值。`activeTab` 从 0 开始。`activeTabId` 和 `tabs[].id` 在窗口内标识标签，拖动排序时仍然有效。标签关闭或窗口重启后应重新查询。不要跨窗口单独存储标签 ID。
- `tabId` 表示首个目标标签，`createdTabs` 表示新增标签，`reused` 指是否复用窗口。`results` 按请求中的目录组给出实际标签、栏、路径、数量和就绪状态。需要核对后台请求时，用 `results[i].tabId` 找到 `tabs[].id`，再按 `results[i].pane` 取 `panes.left/right.selection`。顶层 `path/selection/ready` 代表用户当前视图，可能与后台目标不同。
- 在「最近」或「回收站」页调用 `--query HWND --json` 时，`view` 分别为 `recent` 或 `recycleBin`。此时 `path=null`、`ready=false`、`selection=[]`，不会返回下方目录的原选区。`--current-dir` 和 `--selection` 会返回 `not_ready`。
- `tabs[].selection` 和 `ready` 是各自活动栏的状态。`left/right` 是兼容字段，保存目录路径。`panes.right=null` 表示没有右栏。恢复会话中尚未加载的标签可出现 `ready=false`。`view=search` 时顶层选区来自搜索结果，实际栏的选区看 `panes`。`--query` 读取最近公布的快照，手工交互到快照发布有很短的异步间隔。
- `selectionCount` 为真实数量。共享快照上限为 1 MiB，预留序列化空间后可能提前截断。`truncated=true` 时不可把空数组当作没有选择。`--selection` 及涉及该组的等待请求会报告 `too_large`。自动化程序应缩小批次，判断是否已经派发。
- `--list-windows` 只给出 `hwnd/pid/visible/foreground/minimized/ready/path/tabCount/activeTabId/activePane` 等摘要。`--query HWND` 不加 `--json` 保留原先的数字 HWND、`tabs[].active` 栏名和失败退出码 1。新程序加 `--json`，此时 `tabs[].active` 为布尔值。
- Windows 句柄可能被系统重新分配。长期保存的句柄在使用前先查 PID 和标签信息。同用户、会话、普通权限、相同主程序路径的窗口间可通信。不同版本和不同目录的 EXE 互相隔离。窗口暴露本地状态，谨慎处理选区和路径。

### 返回码

| 退出码 | `error` | 建议处理 |
| ---: | --- | --- |
| 0 | 无 | 检查 `status`、`partial` 和实际结果。 |
| 1 | `cancelled`、旧查询失败或未分类 | 选择器返回 `cancelled=true` 时停止操作。新接入使用 `--json`，不要依靠退出码单独判断取消。 |
| 2 | `invalid_argument` | 修正参数、范围、清单、参数组合或 HWND 格式。 |
| 3 | `not_found` | 确认路径，按需求使用跳过或上溯策略。 |
| 4 | `access_denied` | 检查目录读取权限、会话、程序路径及权限级别。 |
| 5 | `not_ready` | 快照尚未就绪，视图在加载时变化，或无法核对选区。 |
| 6 | `window_not_found` | 重新列举窗口，检查前台或句柄。不要私自改投其他窗口。 |
| 7 | `timeout` | 查看 `safeToRetry`，窗口可能稍后显示。 |
| 8 | `launch_failed` | 检查命令绑定、程序位置和通信回执。 |
| 9 | `tab_not_found` | 重新查询标签，避免使用旧 ID。 |
| 10 | `too_large` | 减少清单、选区或通信数据大小。 |
| 11 | `tab_limit` | 减少目录组，或由用户选择其他窗口。 |
| 12 | `preview_failed` | 目标可能已经定位，快速预览没有成功显示。 |
| 13 | `busy` | 窗口有对话框或预览编辑，请先处理。 |

`message` 供用户查看，系统语言和具体文本可变化。程序请匹配 `error`。`safeToRetry=true` 的含义仅为当前请求没有留下待执行的导航操作，可以考虑重新派发。参数错误、文件缺失或权限不足时重试未必有用。

### 可靠回退

- 创建命令进程前确认入口不存在、探测时能力不满足或进程创建明确失败，可使用现有 Explorer 方案。只读能力探测不导航。
- 已启动时先核对请求 ID。退出码 0、`ok=true` 且 `status=ready` 时消费结果，部分成功不重做整批。只派发的 `accepted` 也不要立即回退。
- 非零退出且关联正确的失败明确给出 `safeToRetry=true` 时，才按产品策略回退一次。缺失文件可直接用 `--if-missing parent`。不要对参数错误或无权访问的路径无限重试。
- `safeToRetry=false`、空输出、非 JSON、外层超时、ID 不匹配、结果矛盾时，操作可能已经生效。可查询 `--list-windows` 和 `--query` 向用户展示状态，避免再次打开。查询只表示当前状态，无法证明某个历史请求未执行。
- 路由使用本机窗口、短时互斥和命名管道。冷启动走专用管道，窗口按顺序处理导航。客户端在派发前与超时线程仲裁，跨过派发点后保守处理。超时不会撤销已接收的操作。`requestId` 仅供关联，相同 ID 不去重。并发调用以各自的就绪回执为准，稍后的同栏请求可能改变选区。

## 可运行示例

示例以绝对文件路径为首个参数，可选第二个参数为可信入口绝对路径，可选第三个参数为隔离索引目录。示例打印或返回成功回执，失败交给上层按前述规则处理。实际接入时在后台任务执行，避免阻塞界面。

### Rust

[完整 Rust 示例](../examples/reveal.rs) 只额外使用 `serde_json = "1"`。在仓库中执行 `cargo run --example reveal -- "C:\Windows\notepad.exe"`。分开处理 `spawn` 与回收输出阶段的失败。核心写法如下。

```rust
let output = std::process::Command::new("fileskiff.exe")
    .arg("--select").arg(path)
    .args(["--reuse", "--wait-ready", "--timeout-ms", "5000", "--json",
           "--no-dialog", "--request-id", &id])
    .output()?;
let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
```

### C#

[完整 C# 示例](examples/Reveal.cs) 可作为 .NET 8 及以上控制台项目的 `Program.cs`，使用 `ProcessStartInfo.ArgumentList` 逐项传参。外层异步等待上限 10 秒，超时只报告结果未知。

```csharp
using var p = Process.Start(start) ?? throw new Exception("FileSkiff not started");
var stdout = p.StandardOutput.ReadToEndAsync();
var stderr = p.StandardError.ReadToEndAsync();
await Task.WhenAll(stdout, stderr, p.WaitForExitAsync()).WaitAsync(TimeSpan.FromSeconds(10));
using var doc = JsonDocument.Parse(await stdout);
```

### PowerShell

[完整 PowerShell 示例](examples/Reveal.ps1) 要求 PowerShell 7.2 或更高版本，显式按 UTF-8 读取两个流，返回可继续处理的对象。PowerShell 进程若还要把对象写给外部工具，记得指定它自己的输出编码。

```powershell
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$result = & .\docs\examples\Reveal.ps1 -File 'C:\Windows\notepad.exe'
$result.tabs | Select-Object id, path, ready, selection
$result | ConvertTo-Json -Depth 20 -Compress
```

### Quicker 或其他动作工具

启动程序填写固定 `fileskiff.exe`，开启等待命令结束、捕获标准输出和退出码。将实际路径作为单独参数传入，参数模板可用 `--select "目标文件完整路径" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog`。动作中解析返回 JSON，依据上面的可靠回退规则处理。路径来自变量时使用开发工具的参数传递接口，避免把路径手工拼入 PowerShell 或 cmd 源码。
