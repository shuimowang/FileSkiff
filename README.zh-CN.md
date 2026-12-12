# 青屿文件管理器 · FileSkiff

[English](README.md) · [下载 Windows x64 版](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.16/FileSkiff.exe) · [版本说明与校验值](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.16)

青屿是一款用 Rust 开发的 Windows 文件管理器。你可以在全盘搜索里找到文件，按**空格**查看内容，再把它拖到另一栏已经打开的文件夹里。

**2.0.0-preview.16 新增[跨目录暂存清单](#跨目录暂存清单)**。例如，要交付一套活动资料，可以从策划目录挑出 PDF，从设计目录选中海报，再从搜索结果里找到视频。把它们放进同一张清单，核对后一次复制、压缩或发送。

按 **Alt+S** 加入选中项，按 **Ctrl+Shift+S** 打开清单。清单只在当前窗口保存引用，原件仍留在原处。

[开始使用](#开始使用) · [系统集成](#系统集成与外部调用) · [操作记录与搜索](#文件操作记录与搜索) · [局域网互传](#局域网互传) · [压缩包预览](#预览压缩与本机数据)

![暂存清单中来自不同目录的五个文件，可批量复制、压缩、发到电脑或手机](docs/screenshots/zh-shelf.png)

## 开始使用

1. 从 [2.0.0-preview.16 发布页](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.16) 下载 `FileSkiff.exe`，放到准备长期使用的目录，双击运行即可。预览版 EXE 未签名，发布页提供 `SHA256SUMS.txt` 供校验。
2. 打开「设置 → 常规 → 语言」，选择 **简体中文** 或 **English**。切换立即生效，下次启动会记住你的选择。[查看常规设置](docs/screenshots/zh-settings.png)
3. 按 **Ctrl+F** 搜索文件名。首次运行时，青屿会在后台建立本机索引，结果会逐步出现。下次启动直接使用已保存的索引。可以试试 `报告 ext:pdf` 或 `folder: 设计`。[查看全盘搜索](docs/screenshots/zh-search.png)

应用面向 64 位 Windows，使用 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 和 [Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。界面已打包进 EXE。日常使用和电脑间互传都可直接运行。手机互传和文件夹监控中的动作联动需要安装并启动 Quicker。

## 检查更新

打开「设置 → 关于」，可以查看当前版本、打开或复制 GitHub 开源地址。点击「检查更新」后，预览版会同时检查正式版和预发布版。[查看关于页面](docs/screenshots/zh-about.png)

- **直接下载 EXE**　发现新版后点击「下载并更新」。青屿会按 GitHub 发布记录校验文件大小和 SHA-256，再替换原位置的程序。关闭并重新打开即可生效。使用 preview.11 或更早版本的用户，需要先从 Releases 手动升级一次。
- **通过 Quicker 启动**　发现新版后按提示打开[青屿动作页](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461)更新。首次下载完成或再次从缓存启动时，青屿都会直接最大化打开。

双击 EXE 仍按普通窗口打开。想让快捷方式也默认最大化，可以在程序路径后添加 `--maximized`。也可以同时指定目录，例如 `FileSkiff.exe --maximized "D:\工作资料"`。

## 系统集成与外部调用

打开「设置 → 系统集成」。Windows 右键菜单、用户 PATH 和窗口信息读取可以分别启用。三个开关都关闭时，仍然可以复制并使用两条 Quicker 命令。

![系统集成中已启用用户 PATH，下面两条 Quicker 命令可以直接复制](docs/screenshots/zh-integration.png)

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

先在「设置 → 系统集成」启用用户 PATH，完全退出并重开一次 Quicker。在「Quicker 自定义命令」下复制以下命令，粘贴到 Quicker「设置 → 动作 → 模块功能选项 → 资源管理器」对应位置。之前填写过含版本号路径的用户，只需手动替换一次。

| 设置项 | 命令 |
| --- | --- |
| 自定义“打开所在位置”命令 | `fileskiff --select "%path%"` |
| 自定义“打开文件夹”命令 | `fileskiff --open "%path%"` |

[Quicker 文件管理器说明](https://docs.getquicker.net/v2/features/settings/#file-managers)列出了各内置选项的适配范围。暂时无法重启 Quicker 时，可展开「暂时无法重启 Quicker？」复制使用固定启动器路径的命令。未启用 PATH 时，命令使用当前 EXE 的完整路径，动作升级后路径可能变化。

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

开关默认关闭。启用后，在当前用户 PATH 末尾添加专用目录 `%LOCALAPPDATA%\QingyuExplorer\Commands`。同一 Quicker 动作的新版 EXE 首次启动时只更新转发目标，不会改写 PATH。旧版本不会接管新版本的命令。独立 EXE 在原位置更新也可继续使用。手动移动 EXE、换到另一份安装或切换动作后，可选择「修复命令」或「绑定当前版本」。用 `Get-Command fileskiff -All` 可排查同名命令。关闭开关会移除青屿注册的命令并保留原有 PATH 条目。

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

## 文件操作记录与搜索

点击状态栏的「操作记录」，可查看本次运行最近 100 条复制、移动、粘贴、重命名和回收操作。按 **Ctrl+Z** 撤销、**Ctrl+Y** 重做。仅支持可验证的单项重命名和同卷移动，包括在同一卷内剪切并粘贴单个项目。

复制、删除、批量重命名和跨卷移动不能在这里撤销。如果 **Ctrl+Z** 需要跳过较新的操作，青屿会先打开记录，让你核对可撤销的项目。遇到目标位置被占用、无法核实原项目或父目录等情况，青屿会停止操作。「清空记录」会移除撤销历史，保留文件。

按 **Ctrl+F** 打开搜索，再选择「全盘」或「当前目录及子目录」。可组合使用 `报告 ext:pdf size:>10mb` 等条件，鼠标悬停在大小上可查看完整字节数。两种范围共用本机索引，当前目录未收录时会有提示。

## 跨目录暂存清单

1. **收集项目**　在文件列表或搜索结果中选中文件或文件夹，按 **Alt+S**。也可以右键选择「加入暂存清单」，或将选中项拖到状态栏的「暂存」上。
2. **核对来源**　点击「暂存」或按 **Ctrl+Shift+S** 打开清单。每一行都显示来源目录。用方向键上下切换，按**空格**预览，或点击「定位到来源」在新标签页打开所在目录。
3. **处理所选项目**　勾选要处理的项目，选择「当前目录」、双栏模式下的「另一栏」，或点击「浏览…」选择其他位置。点击「复制到目录」即可集中复制，点击「压缩…」可合并打包成 ZIP 或 7z。也可以通过「发到电脑」「发到手机」使用下文的[局域网互传](#局域网互传)，各自的数量和大小限制仍然适用。发送文件夹前请先压缩。

同一路径只收录一次，已加入父目录时会合并其子项。不同目录里的同名文件都会保留，青屿只在复制目标或压缩包内自动编号，源文件名不变。例如，合包时清单里有两份 `计划.pdf` 和一份 `计划 (2).pdf`，重名的那份会在包内命名为 `计划 (3).pdf`。

执行前，青屿会重新核验来源。文件变更或被替换时，请核对后选择「重新收录」或取消勾选。文件夹按操作时的实际内容处理。

每个窗口最多暂存 **500 项**，支持本机 NTFS 或 ReFS 卷上可核验的普通文件和文件夹，暂不支持链接。关闭清单面板后仍可继续收集，关闭青屿窗口后清单清空。移出项目或清空清单都会保留原件。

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

- 可预览[图片](docs/screenshots/zh-preview.png)、文本、PDF 和 Word 正文。缩略图和文件图标由 Windows Shell 提供。
- 在[设置 → 文件与预览](docs/screenshots/zh-files.png)中，可分别设置「悬停时显示信息」和「预览时自动播放音视频」。关闭自动播放后，侧栏、空格预览和压缩包内的音视频都可以手动播放。播放能力取决于 Windows 可用的解码器。
- 支持创建 ZIP 和 7z，浏览 ZIP、7z、TAR、TAR.GZ、TAR.BZ2、TAR.XZ 和 TAR.ZST。单文件 GZ、BZ2、XZ、ZST 可直接解压为文件。包内单个文件的预览上限为 24 MiB。验证过的 ZIP 和 7z 密码可用 Windows 数据保护机制保存在本机。
- 打开压缩包后，用 **Ctrl+F** 按文件名或路径跨目录查找。选中结果即可预览，按 **Ctrl+Enter** 定位到包内原目录。「全选结果」可选中所有页面的匹配文件，再点「解压所选到…」即可保留目录结构，只提取所选内容。[查看 ZIP 内的 PDF 预览](docs/screenshots/zh-archive.png)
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
