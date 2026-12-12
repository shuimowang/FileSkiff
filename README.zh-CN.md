# 青屿文件管理器 · FileSkiff

[English](README.md) · [下载 Windows x64 版](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.14/FileSkiff.exe) · [版本说明与校验值](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.14)

青屿是一款用 Rust 开发的 Windows 文件管理器。你可以在全盘搜索里找到文件，按**空格**查看内容，再把它拖到另一栏已经打开的文件夹里。

**2.0.0-preview.14 新增[系统集成](#系统集成与外部调用)**。打开「设置 → 系统集成」，可为 Windows 的文件夹、文件夹空白处和磁盘添加「用青屿打开此目录」右键菜单。

- **Quicker**　直接复制「打开所在位置」和「打开文件夹」两条命令，青屿会自动填好当前 EXE 的完整路径。
- **终端**　可选将 `fileskiff` 加入用户 PATH。重新打开终端，运行 `fileskiff --select "D:\Work\Plan.pdf"` 即可定位并选中文件。
- **窗口信息**　按需允许本机程序[读取当前目录、选中路径和标签页](#只读窗口查询)。默认关闭，仅对当前窗口生效。Quicker 两条启动命令都无需此权限。

[开始使用](#开始使用) · [启动参数](#替换常用的-explorer-命令) · [电脑与手机局域网互传](#局域网互传)

![地址栏星标亮起，当前目录已加入左侧常用位置，右侧显示图片预览](docs/screenshots/zh-preview.png)

## 开始使用

1. 从 [2.0.0-preview.14 发布页](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.14) 下载 `FileSkiff.exe`，放到准备长期使用的目录，双击运行即可。预览版 EXE 未签名，发布页提供 `SHA256SUMS.txt` 供校验。
2. 打开**设置 → 语言**，选择 **简体中文** 或 **English**。切换立即生效，下次启动会记住你的选择。[查看语言设置](docs/screenshots/zh-settings.png)
3. 按 **Ctrl+F** 搜索文件名。首次运行时，青屿会在后台建立本机索引，结果会逐步出现。下次启动直接使用已保存的索引。可以试试 `报告 ext:pdf` 或 `folder: 设计`。[查看全盘搜索](docs/screenshots/zh-search.png)

应用面向 64 位 Windows，使用 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 和 [Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。界面已打包进 EXE。日常使用和电脑间互传都可直接运行。手机互传和文件夹监控中的动作联动需要安装并启动 Quicker。

## 检查更新

打开「设置 → 关于」，可以查看当前版本、打开或复制 GitHub 开源地址。点击「检查更新」后，预览版会同时检查正式版和预发布版。[查看关于页面](docs/screenshots/zh-about.png)

- **直接下载 EXE**　发现新版后点击「下载并更新」。青屿会按 GitHub 发布记录校验文件大小和 SHA-256，再替换原位置的程序。关闭并重新打开即可生效。使用 preview.11 或更早版本的用户，需要先从 Releases 手动升级一次。
- **通过 Quicker 启动**　发现新版后按提示打开[青屿动作页](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461)更新。首次下载完成或再次从缓存启动时，青屿都会直接最大化打开。

双击 EXE 仍按普通窗口打开。想让快捷方式也默认最大化，可以在程序路径后添加 `--maximized`。也可以同时指定目录，例如 `FileSkiff.exe --maximized "D:\工作资料"`。

## 系统集成与外部调用

打开「设置 → 系统集成」。Windows 右键菜单、用户 PATH 和窗口信息读取可以分别启用。三个开关都关闭时，仍然可以复制并使用两条 Quicker 命令。

![系统集成中的 Windows 右键菜单、Quicker 命令、用户 PATH 和窗口读取选项](docs/screenshots/zh-integration.png)

### 替换常用的 Explorer 命令

| 操作 | 命令示例 |
| --- | --- |
| 进入文件夹 | `FileSkiff.exe "D:\工作资料"` 或 `FileSkiff.exe --open "D:\工作资料"` |
| 定位文件，打开父目录并选中 | `FileSkiff.exe --select "D:\工作资料\项目计划.pdf"` |
| 定位文件夹，在上一级选中它 | `FileSkiff.exe --select "D:\工作资料"` |
| 沿用 Explorer 定位写法 | `FileSkiff.exe /select,"D:\工作资料\项目计划.pdf"` |
| 选中多个文件 | `FileSkiff.exe --select "D:\工作资料\A.txt" "D:\工作资料\B.txt"` |
| 快速预览 | `FileSkiff.exe --preview "D:\工作资料\项目计划.pdf"` |
| 最大化打开下载目录 | `FileSkiff.exe --maximized shell:Downloads` |

每次调用新开窗口。同目录的目标会一起选中，跨目录的目标分组到至多 24 个标签页。直接传文件路径会定位文件，不会运行它。定位隐藏文件时，只在当前窗格临时显示指定项目。可用 `--help` 查看参数。

支持普通文件系统路径，以及桌面、下载、文档、图片和用户目录等常用 `shell:` 别名。可识别 `/n`、`/e` 前缀。需要回收站、此电脑等虚拟目录、`/root` 限定浏览范围或特殊 Shell 对象时，请保留原来的 Explorer 调用。

### 配置 Quicker

在青屿的「Quicker 自定义命令」区域，分别点击两条命令旁的「复制」，粘贴到 Quicker 的「设置 → 动作 → 模块功能选项 → 资源管理器」对应设置项。下表以 EXE 放在 `D:\FileSkiff` 为例。保留引号和小写 `%path%`。

| 设置项 | 命令 |
| --- | --- |
| 自定义“打开所在位置”命令 | `"D:\FileSkiff\FileSkiff.exe" --select "%path%"` |
| 自定义“打开文件夹”命令 | `"D:\FileSkiff\FileSkiff.exe" --open "%path%"` |

[Quicker 的文件管理器说明](https://docs.getquicker.net/v2/features/settings/#file-managers)列出了每个内置选项的适配范围。移动 EXE 或升级 Quicker 动作导致缓存路径变化时，请从新位置打开青屿，重新复制两条命令，并修复已启用的右键菜单和 PATH 命令。

### Windows 右键菜单

启用后，当前 Windows 用户可右键单击文件夹、窗口内空白处或磁盘来打开相应目录。Windows 11 有时需要点击「显示更多选项」。默认打开方式保持不变。移动 EXE 后可以在原页面更新菜单，删除程序前可在此关闭菜单。

### 在终端里直接运行 fileskiff

在「设置 → 系统集成」中启用「将 fileskiff 加入用户 PATH」。重新打开终端后即可运行以下命令。若终端由常驻的编辑器或 Windows Terminal 启动，需要退出并重新打开相应程序，让它读取新的环境变量。

```powershell
fileskiff --version
fileskiff --open "D:\工作资料"
fileskiff --select "D:\工作资料\项目计划.pdf"
fileskiff --preview "D:\工作资料\项目计划.pdf"
```

开关默认关闭。启用后仅向当前账户的 PATH 追加专用目录 `%LOCALAPPDATA%\QingyuExplorer\Commands`，里面的启动程序把参数传给青屿。即使 EXE 改了名字，也能用同一个命令。青屿移动位置或 Quicker 缓存路径改变后，打开新位置的 EXE 并点击「修复命令」。删除青屿前请先关闭此开关，原有 PATH 条目会保留。若有同名程序，先用 `Get-Command fileskiff -All` 核对命令来源。Quicker 自定义命令仍建议使用完整路径。

### 只读窗口查询

在需要查询的窗口中进入「设置 → 系统集成」，开启「允许本机读取窗口信息」。此选项只对本窗口生效，默认关闭。启用期间，同一 Windows 用户会话中的其他程序也能读取当前目录、选中路径和标签页。关闭开关或窗口后立即停止提供信息。

展开「查询命令示例」，即可复制当前窗口的实际命令。使用同一路径的 EXE 调用 `FileSkiff.exe --query <HWND>`，通过管道读取标准输出中的一行 UTF-8 JSON。传入青屿顶层窗口句柄，接受十进制或 `0x` 前缀的十六进制。返回非零退出码及 `error` 表示读取失败。

```json
{"schema":1,"hwnd":123456,"view":"directory","path":"D:\\Work","selection":["D:\\Work\\A.txt"],"selectionCount":1,"truncated":false,"activeTab":0,"tabs":[{"left":"D:\\Work","right":null,"active":"left"}]}
```

`activeTab` 从 0 开始，`right` 为 `null` 表示单栏。`view` 为 `search` 时，选区来自搜索结果，`path` 仍是活动窗格的目录。选区过大时，`truncated` 为 `true`，只返回选中数量，调用方应停止文件操作并提示缩小选区。该接口不切换目录、不修改选区，也不使用剪贴板。

## 两个目录一起整理

点击**双栏**，用 **F6** 切换当前操作的窗格。左右两栏可以分别打开目录、选择文件、设置排序和视图。跨栏拖动默认复制，按住 **Shift** 拖放可移动文件。标签页可以拖动排序，误关后按 **Ctrl+Shift+T** 恢复。

点击地址栏星标或按 **Ctrl+D** 收藏当前目录，金色实心星表示已收藏，再点一次即可移除。星标会跟随当前标签页和活动窗格。「常用位置」支持拖动排序，重启后保留。

![青屿深色双栏视图，地址栏星标显示当前操作栏的收藏状态](docs/screenshots/zh-split.png)

| 想做什么 | 怎么操作 |
| --- | --- |
| 只筛选当前目录 | 按 **Ctrl+K** 开始筛选，按 **Esc** 清除。 |
| 从搜索结果回到文件所在位置 | 按 **Ctrl+Enter** 打开目录并选中文件，按 **Ctrl+Shift+Enter** 在新标签页定位。 |
| 连续查看文件 | **Alt+P** 开关右侧预览，按**空格**打开快速预览，用方向键切换相邻项目。 |
| 切换视图 | 通过「视图」、右下角按钮或 **Ctrl+滚轮**，切换详细信息、列表、小图标、中图标和大图标。 |
| 复制完整路径 | 选中一个或多个项目，按 **Ctrl+Shift+C**。 |
| 批量重命名 | 多选后按 **F2**，设置查找替换、前后缀和编号，预览结果后再应用。 |
| 解散文件夹 | 在右键菜单选「解散文件夹」，将内容移到上一级。同名项自动编号，源文件夹清空后才会删除。 |
| 监控文件夹 | 右键选择「监控文件夹…」，在青屿运行期间记录新建、修改、重命名和删除事件。 |

## 局域网互传

### 两台 Windows 电脑互传

两台电脑连到同一局域网，各自运行青屿 2.0.0-preview.13 或更高版本。直接使用 EXE 即可。

1. 接收方点击「互传 → 电脑接收」，选好保存目录，点击「开启接收」。六位接收码在 3 分钟内有效。
2. 发送方选中文件，右键选择「局域网发送…」，选中附近的接收端并填写接收码。未发现设备时可手动填写接收方显示的 IP 和端口。
3. 接收方在 90 秒内核对发送方 IP、文件名和大小，选择「接收」或「拒绝」。确认接收后才开始传输。文件加密直传，逐个校验并保存，遇到同名文件会自动编号，保留原件。

每批最多 **128 个本机普通文件**，发送文件夹请先压缩。关闭面板仍可传输，退出青屿会中止传输。设备发现使用局域网 IPv4 广播，只有在开启接收后才回应附近设备。接收码只告诉预期的发送方。

### 电脑与 Android 手机互传

手机只需安装 [Quicker Link 安卓版](https://github.com/shuimowang/QuickerLink/releases)。在电脑端的 Quicker 中启用安全 WebSocket，允许其他设备连接，并安装或更新 [Quicker Link 动作](https://getquicker.net/Sharedaction?code=b02b2732-f087-4e45-416d-08deee3e76ba)。首次配对时，手机和电脑连到同一局域网，在青屿中点击「互传 → 手机互传 → 接收与配对」，用手机上的 Quicker Link 扫码。

- **电脑发到手机**　选中文件，点击「互传 → 手机互传 → 加入发送队列」。**所有已连接的手机都可以接收邀请**，请先核对设备，再到 Quicker Link 中确认发送。队列最多容纳 **32 个文件**，单个文件上限 **256 MiB**，文件名最长 120 个字符。
- **手机传回电脑**　在 Android 分享菜单选择「Quicker Link」。电脑端的配对页可以设置接收目录。

![青屿手机互传面板，准备将旅行手册、视频和照片加入 Quicker Link 发送队列](docs/screenshots/zh-lan.png)

### 自定义手机收发动作

打开「设置 → 手机互传」。发送和接收分别有三个选项，可以沿用 Quicker Link、绑定其他 Quicker 动作，或关闭该方向。例如，发送时沿用 Quicker Link 的队列，接收时让自己的动作使用当前工作目录。

| 方向 | 自定义动作收到的参数 |
| --- | --- |
| 发送到手机 | 完整文件路径，每行一个（单文件直接传路径），或选择 JSON 字符串数组。每批最多 128 个本机普通文件，路径过长时需分批。 |
| 从手机接收 | 默认不传参数，也可以传入当前目录的完整路径。实际保存位置取决于接收动作如何使用这个参数。 |

粘贴已安装且信任的动作 ID、分享 ID 或分享链接，选择参数格式并保存。只有点击「运行发送动作」或「运行接收动作」才会执行。自定义动作自行处理传输与回执，请在对应动作中确认结果。电脑间直传始终可用。

![手机互传设置中可分别选择发送和接收动作](docs/screenshots/zh-transfer-settings.png)

## 预览、压缩与本机数据

- 可预览图片、文本、PDF 和 Word 正文。音视频播放取决于系统可用的解码器。缩略图和文件图标由 Windows Shell 提供。
- 支持创建 ZIP 和 7z，浏览 ZIP、7z、TAR、TAR.GZ 和 TGZ，按需预览和解压选中的条目。包内单个文件预览上限为 24 MiB。验证过的 ZIP 和 7z 密码可用 Windows 数据保护机制保存在本机。
- **RAR 支持取决于 Windows 版本和系统组件。** 系统具备相应读取能力时，可以浏览和解压未加密 RAR。加密 RAR 需要使用其他支持密码的解压工具。
- 设置和本机索引存放在 `%LOCALAPPDATA%\QingyuExplorer\Rust` 下。条件允许时，青屿会利用 NTFS 文件系统元数据和 USN 变更日志更新索引，也支持通过扫描目录建立索引。

## 从源码构建

在 Windows x64 上安装较新的 [Rust MSVC 稳定版工具链](https://rustup.rs/) 和 Visual Studio Build Tools，选择「使用 C++ 的桌面开发」以及 Windows SDK。在开发者 PowerShell 中运行以下命令。

```powershell
git clone https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

也可以直接运行 `cargo build --release --locked`，默认输出为 `target\release\fileskiff.exe`。构建时，`build.rs` 会自动编译 `tools/fileskiff_command.rs`。生成的命令启动器和 `ui/` 目录下的 HTML、CSS、JavaScript 一起嵌入主程序，便携版仍只需下载一个 EXE。

`cargo test --locked` 默认跳过两项测试。压缩包测试需要外部样本，命令启动器测试需要通过 `FILESKIFF_COMMAND_TEST_EXE` 指定实际的发布版 EXE。

## 许可证

青屿按 [GNU GPL 第 3 版（GPL-3.0-only）](LICENSE) 发布。Windows 构建所用依赖的许可见[第三方组件声明](THIRD-PARTY-NOTICES.txt)。
