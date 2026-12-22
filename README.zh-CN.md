# 青屿文件管理器 · FileSkiff

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

[下载 FileSkiff.exe · Windows x64 · 27.04 MiB](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.89/FileSkiff.exe) · [2.0.0-preview.89 发布说明](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.89) · [SHA256SUMS.txt](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.89/SHA256SUMS.txt)

青屿把文件搜索、预览和整理放在同一个 Windows 窗口里。按 **Ctrl+F** 找文件，按 **空格** 看内容，用 **F3** 把散落在不同目录的项目放到暂存栏，最后选好目标文件夹再一起复制。

![青屿原生主窗口，详细信息视图显示文件夹大小](docs/screenshots/zh-native-82.png)

## 首次使用

1. 把 `FileSkiff.exe` 放在准备长期使用的目录，双击启动。独立版只需一个 EXE。主界面使用 Rust + GPUI，桌面使用 Windows 原生透明图层，无需 WebView2。若缺少运行库，请安装 [Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。
2. 此预览版未签名，Windows 可能提示「未知发布者」。可用 PowerShell 运行 `Get-FileHash .\FileSkiff.exe -Algorithm SHA256`，与下方校验值核对。
3. 首次向导可选择启用青屿桌面、将 `fileskiff` 加入用户 PATH。也可以先跳过，之后点侧栏底部的「设置」或按 **F10**。语言默认跟随系统，支持简体中文、繁体中文、英语、日语和韩语。

**2.0.0-preview.89 · SHA-256**

`FA831F15B214B0DDD8E113343650D6848E1A79A6FDFB8000708F58B985FB19CB`

## 本次更新 · 用鼠标侧键前进和后退

在文件列表里按鼠标的**后退键（X1）**，就能回到上一处并恢复之前的选区。按**前进键（X2）**可重新进入刚才的目录。

- 双栏浏览时，把指针移到想操作的那一栏，直接按侧键即可。每个标签页都有独立的浏览历史。
- 青屿的「打开文件」「另存为」和「选择文件夹」窗口也支持侧键。拖放文件、查看空格预览或确认覆盖时，侧键不会切换底层目录。
- 改动键盘快捷键不影响侧键。如果侧键没有反应，请检查鼠标驱动是否把它们分配给了其他操作。

## 自定义键盘快捷键

按 **F10** 打开「设置 → 键盘快捷键」，搜索「新建标签页」或 `Ctrl+T`。点该行右侧的 **＋**，再按 **F1**，就能用 **Ctrl+T** 和 **F1** 两种方式新建标签页。录制和冲突提示都在当前行，按 **Esc** 可取消。

![青屿简体中文设置中，「新建标签页」同时绑定 Ctrl+T 和 F1。](docs/screenshots/zh-shortcuts-88.png)

- 点已有按键可重新录制，点旁边的 **×** 只移除这个按键。若组合键已被占用，青屿会指出对应命令，原有绑定保持不变。
- 点命令旁的还原按钮可恢复这一行的默认按键，点「恢复全部默认」并确认可重置所有快捷键。
- 鼠标悬停在工具栏按钮上可查看功能和当前快捷键，改键后提示同步更新。下文列出的是默认按键。

## 常规设置与权限

在「设置 → 常规」中，语言和启动时的窗口状态都可以从下拉框选择。窗口状态与「启动时恢复标签页」分别保存。

- **记住上次的窗口状态**（默认）　恢复主窗口的大小、位置和最大化状态。最小化后关闭窗口，下次会按最小化前的状态打开。
- **最大化**　每次新建主窗口时自动最大化。
- **默认大小并居中**　按默认尺寸在屏幕工作区中央打开主窗口。

系统和后台设置只读时，青屿会提示具体原因。若正以管理员身份运行，请退出青屿，再从文件资源管理器双击 EXE 正常打开。若权限检查失败，青屿会显示 Windows 错误码，点「刷新状态」可重试。

## 查看文件夹大小

打开本地目录后，文件列表先显示，青屿在后台分批统计可见文件夹。单击「大小」时，屏幕外的文件夹也会加入统计。右侧预览显示统计时间，多选时底栏显示合计。完整结果在本机缓存最多 10 分钟，深层文件变更后可按 **F5** 立即重算。

| 显示 | 含义 |
| --- | --- |
| `0 B` | 已统计的文件长度合计为零 |
| `…` | 等待或正在统计 |
| `≥ 100 MB` | 至少已统计到 100 MB，有项目尚未计入 |
| `—` | 暂时没有可靠数值 |

大小按文件逻辑长度相加，包含隐藏文件，可能与磁盘实际占用量不同。青屿跳过目录联接、需要从云端取回的项目及无法读取的内容，不自动遍历网络盘。

## 浏览与整理

| 操作 | 用法 |
| --- | --- |
| 搜索 | **Ctrl+F** 打开本机索引。可叠加范围、类型、时间、大小和排除词。**Ctrl+Enter** 定位结果，**Alt+←** 返回。首次建库需要时间，支持的 NTFS 卷会利用文件系统元数据和 USN 日志。 |
| 预览 | **F8** 切换右侧预览。选中文件按 **空格**，用 **← / →** 切换，按 **Esc** 返回。预览多选时只在选区内切换。 |
| 双栏与暂存 | **F9** 打开双栏，**F6** 切换焦点。**F3** 切换暂存栏。拖入暂存只添加引用。跨栏拖放默认复制，按住 **Shift** 移动。 |
| 视图与排序 | **F7** 切换五种视图。点「类型」按扩展名排序，再点一次反向排列。 |
| 批量改名 | 多选后按 **F2**，核对新旧文件名，再确认。右键「解散文件夹」会把内容移到上一级并移除空文件夹。 |
| 文件操作 | **F12** 查看复制、移动、压缩和解压任务。在「操作记录」中可查看未完成的复制项并选择重试。 |
| 目录比较 | 打开两个目录后，在「互传 → 目录比较」核对差异，勾选项目并预览同步计划，最后确认写入。 |

### 预览与压缩包

- 图片可按 **R** 旋转预览。可编辑的文本按 **Ctrl+E** 编辑、**Ctrl+S** 保存。若外部程序已改写文件，青屿会保留草稿并停止覆盖。
- 支持 PDF、DOCX、XLSX 和 PPTX 内容预览。复杂排版可能与 Office 不同。旧版 DOC、XLS、PPT 不提供完整内容预览。音视频播放取决于 Windows 解码器。
- 可创建 ZIP、7z。双击支持的压缩包，按空格预览条目，勾选后可单独解压。单项预览上限为 24 MiB，包内音视频需先解压。可在本机记住验证通过的 ZIP 和 7z 密码。未加密 RAR 读取能力取决于 Windows 组件，加密 RAR 需要其他工具。

## 青屿桌面

在「设置 → 青屿桌面」启用后，右键桌面空白处选择「映射文件夹」。用 **＋** 添加标签，把文件拖到标签上并停留即可切换目标。桌面内跨目录拖放时，同卷默认移动，跨卷默认复制。可按 **Ctrl** 强制复制或 **Shift** 强制移动。

![桌面组件使用三个标签整理文件夹，示例壁纸与图标](docs/screenshots/desktop-mappings.png)

组件映射到实际文件夹，重命名和删除会作用于原文件。关闭标签只移除映射。双击空白处可隐藏或显示图标和组件。切换到「恢复 Windows 桌面」后，在桌面空白处或托盘图标上右键选择「恢复青屿桌面」即可返回。Windows 11 可能需先点「显示更多选项」。

## 与其他应用协作

- **打开和保存**　「设置 → 系统集成 → 用青屿选择文件」默认关闭。在识别出的标准文件框中，确认后会把选择直接提交给原应用。网页可能立即开始上传，请先核对接收方。**Esc** 取消，**F12** 切回系统文件框。自绘窗口和管理员窗口可能不支持。
- **监控与互传**　右上角可管理文件夹监控规则和局域网互传。两台 Windows 电脑可直接收发，接收端先开启接收，再核对文件清单。Android 手机可选用 [Quicker Link](https://github.com/shuimowang/QuickerLink/releases)，或在「互传」中配置自定义 Quicker 收发动作。
- **可选的 Quicker 接入**　可通过 [青屿动作](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461) 启动。V2 动作首次运行时会提示文件大小，随后下载并校验程序。独立版可单独使用，电脑间互传和本机搜索均不要求安装 Quicker。
- **本机信息**　同一 Windows 用户和登录会话中的本机程序可以通过只读接口获取青屿窗口的目录、标签页及选区路径。分享日志前请检查是否包含私人路径。

### 命令行

在「设置 → 系统集成」启用用户 PATH 后重新打开终端。以下命令会定位 `notepad.exe`，不会运行它。

```powershell
fileskiff --help select
fileskiff --open "C:\Windows" --reuse
fileskiff --select "C:\Windows\notepad.exe" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog
fileskiff --query active --json
```

自动化接入请检查退出码与 `ok`。派发后超时时，若 `safeToRetry=false`，请求可能仍在执行，请勿自动重复打开窗口。参阅[完整命令、JSON 回执及 Rust、C#、PowerShell 示例](docs/cli.zh-CN.md)。

## 退出、更新与卸载

关闭主窗口后青屿仍在托盘运行，文件夹监控可以继续工作。右键托盘图标选择「退出青屿」可完全退出。独立版可在「设置 → 关于」检查更新。通过 Quicker 启动的用户可更新对应动作。设置和索引位于 `%LOCALAPPDATA%\QingyuExplorer\Rust`。需要移除应用时，请进入「设置 → 清理与卸载」核对保留项。

## 从源码构建

在 Windows x64 安装 [Rust stable MSVC](https://rustup.rs/)、Visual Studio Build Tools 的「使用 C++ 的桌面开发」工作负载及 Windows SDK，在开发者 PowerShell 中运行以下命令。

```powershell
git clone --branch v2.0.0-preview.89 https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

也可用 `cargo build --release --locked` 生成 `target\release\fileskiff.exe`。部分专项测试需要额外环境，默认跳过。修改语言包后，用 Python 3 运行 `tools/check_locales.py`。

## 许可证

[GNU GPL 第 3 版（GPL-3.0-only）](LICENSE) · [第三方组件及许可声明](THIRD-PARTY-NOTICES.txt)
