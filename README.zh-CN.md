# 青屿文件管理器 · FileSkiff

[English](README.md) · [下载 Windows x64 版](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.13/FileSkiff.exe) · [版本说明与校验值](https://github.com/shuimowang/FileSkiff/releases)

青屿是一款用 Rust 开发的 Windows 文件管理器。你可以在全盘搜索里找到文件，按**空格**查看内容，再把它拖到另一栏已经打开的文件夹里。

**2.0.0-preview.13** 新增[局域网互传](#局域网互传)。两台 Windows 电脑可以直接互传文件，电脑和 Android 手机之间则沿用 [Quicker Link](https://getquicker.net/Sharedaction?code=b02b2732-f087-4e45-416d-08deee3e76ba) 的配对和发送队列。

![地址栏星标亮起，当前目录已加入左侧常用位置，右侧显示图片预览](docs/screenshots/zh-preview.png)

## 开始使用

1. 从 [Releases](https://github.com/shuimowang/FileSkiff/releases) 下载 `FileSkiff.exe`，双击运行即可。预览版 EXE 未签名，发布页提供 `SHA256SUMS.txt` 供校验。
2. 打开**设置 → 语言**，选择 **简体中文** 或 **English**。切换立即生效，下次启动会记住你的选择。[查看语言设置](docs/screenshots/zh-settings.png)
3. 按 **Ctrl+F** 搜索文件名。首次运行时，青屿会在后台建立本机索引，结果会逐步出现。下次启动直接使用已保存的索引。可以试试 `报告 ext:pdf` 或 `folder: 设计`。[查看全盘搜索](docs/screenshots/zh-search.png)

应用面向 64 位 Windows，使用 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 和 [Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。界面已打包进 EXE。日常使用和电脑间互传都可直接运行。手机互传和文件夹监控中的动作联动需要安装并启动 Quicker。

## 检查更新

打开「设置 → 关于」，可以查看当前版本、打开或复制 GitHub 开源地址。点击「检查更新」后，预览版会同时检查正式版和预发布版。[查看关于页面](docs/screenshots/zh-about.png)

- **直接下载 EXE**　发现新版后点击「下载并更新」。青屿会按 GitHub 发布记录校验文件大小和 SHA-256，再替换原位置的程序。关闭并重新打开即可生效。使用 preview.11 或更早版本的用户，需要先从 Releases 手动升级一次。
- **通过 Quicker 启动**　发现新版后按提示打开[青屿动作页](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461)更新。首次下载完成或再次从缓存启动时，青屿都会直接最大化打开。

双击 EXE 仍按普通窗口打开。想让快捷方式也默认最大化，可以在程序路径后添加 `--maximized`。也可以同时指定目录，例如 `FileSkiff.exe --maximized "D:\工作资料"`。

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

也可以直接运行 `cargo build --release --locked`，默认输出为 `target\release\fileskiff.exe`。构建时会将 `ui/` 目录下的 HTML、CSS 和 JavaScript 嵌入 Rust 程序。可选的压缩包集成测试需要外部样本，默认跳过。

## 许可证

青屿按 [GNU GPL 第 3 版（GPL-3.0-only）](LICENSE) 发布。Windows 构建所用依赖的许可见[第三方组件声明](THIRD-PARTY-NOTICES.txt)。
