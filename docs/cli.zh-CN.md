# FileSkiff 命令行与第三方接入

本文随当前源码维护。使用[已发布版本](https://github.com/shuimowang/FileSkiff/releases)时，请以 `fileskiff --version --json` 和 `fileskiff --capabilities --json` 的实际回执为准。命令能力版本为 `apiVersion=1`。桌面程序内置这套接口，调用端不需要安装 Quicker、插件、常驻服务或 SDK。本文中的 HWND 和标签 ID 是示例值。

## 窗口与桌面操作

启用「设置 → 青屿桌面」后，常驻桌面由 Windows 原生透明图层绘制，双击桌面文件夹会打开最大化的 GPUI 窗口。桌面和映射窗口按空格会调用原生预览。完全退出托盘程序可恢复系统桌面图标。

在桌面组件中搜索时，Ctrl+A 选择所有匹配项，包括滚动区域外的结果。Shift+单击按画面中的分组和文件顺序连续选取，空格只翻看匹配的文件或已选的多项。修改或清除搜索词会清空先前的选区。Home 和 End 定位首项、末项，Tab 和 Shift+Tab 切换项目，PageUp 和 PageDown 分页浏览。

青屿使用 Rust + GPUI 绘制主窗口、选择器和预览。开启系统集成后，在受支持的文件选择框中确认一次即可提交选择，按 F12 可回到原应用的系统窗口。

### 恢复青屿桌面

切回 Windows 桌面后，可以在桌面空白处的右键菜单或青屿托盘菜单中选择「恢复青屿桌面」。也可以执行 `fileskiff --restore-desktop`。这个独立命令不接受路径、`--json` 或其他选项。它使用当前安装的后台服务，显示已有图标和映射窗口，不打开文件管理器主窗口。返回码 0 表示已接管，1 表示启动失败，2 表示参数无效。

### 普通文件夹与「在文件夹中显示」

从 2.0.0-preview.103 开始，可在「设置 → 系统集成 → 用青屿直接打开文件夹」中启用。Windows 通过当前用户的文件夹打开命令调用青屿，再把待选中的子项交给青屿登记的临时视图。选中程序或快捷方式不会执行它。无需让青屿一直在后台运行。

使用普通用户权限执行以下独立命令。只有在用户明确选择青屿作为普通文件夹的打开方式时才执行 `enable`。接入青屿的第三方软件请直接用 `--open` 和 `--select`，无需改动用户的关联。

| 命令 | 作用 |
| --- | --- |
| `fileskiff --folder-handler status` | 只读查询当前注册状态 |
| `fileskiff --folder-handler enable` | 确认 UAC 授权后，启用普通文件夹直开和管理员应用接入 |
| `fileskiff --folder-handler disable` | 移除本程序拥有的直开设置和组件。移除组件时需确认 UAC，保留其他程序后续写入的设置 |
| `fileskiff --folder-handler admin-status` | 查询直开组件的 `installed`、`enabled` 和 `conflict` 状态 |

成功时输出 JSON，例如 `{"enabled":true,"stale":false,"conflict":false}`。`stale` 表示需要重新绑定，`conflict` 表示有其他关联或无法确认归属。参数错误返回 2，操作失败返回 1，成功返回 0。无需额外传入 `--json`。

从 preview.136 起，设置里的一个开关同时处理普通应用和管理员应用的请求。开启时，Windows 会要求管理员授权。在 Program Files 安装并验证青屿自己的 COM 组件后，才会绑定当前用户的文件夹打开方式。主程序仍以普通权限运行。取消授权会保留原设置。升级不会自动请求授权。

此选项只处理 Windows Shell 发来的普通文件夹请求。青屿不再监听和替换已经打开的资源管理器窗口。明确启动 `explorer.exe` 的程序、资源管理器内部导航及虚拟位置仍可由系统处理。Win+E 单独设置。

从 2.0.0-preview.104 开始，若青屿窗口正在显示设置、执行未完成的操作或标签页已满，Shell 入口会检查窗口返回的结果。只有窗口明确拒绝且允许重试时才会另开一个窗口，两次请求共用同一超时期限。超时不会自动重试。选中请求抵达前下载记录对应的文件已被移除时，仍能打开存在的父目录。以上处理不改变普通命令行的 `--reuse`、`--window` 和 `--no-dialog` 约定。

### 原生主窗口

地址栏按 Ctrl+L、Alt+D 或 F4 编辑。输入现有目录后按回车进入，输入文件完整路径后会打开父目录并选中该文件。程序和快捷方式只会被选中。可以粘贴带双引号的单一路径，也可以使用 `..`、`~`、`%USERPROFILE%`、`%APPDATA%`、`%LOCALAPPDATA%`、`%TEMP%` 等目录开头的路径。只在目标读取成功后切换目录。错误时保留原列表、选区和历史，按 Esc 撤销地址编辑。

双击文件夹、回到上一级及在历史记录中跳转时，目标目录读取成功后再切换列表。目标暂时不可用时保留原位置和前进、后退记录。上一级或「打开所在位置」可以显示本次需要选中的隐藏项目，不改变全局隐藏文件设置。右键刷新、工具栏刷新和 F5 都保留仍然存在的选中项。

主窗口的标签栏兼作标题栏。Windows 仍可读取窗口标题，`--query` 可获取各标签页的标题和路径。文件列表中的「类型」可按扩展名排序，文件夹排在前面。

```powershell
fileskiff --gpui
fileskiff --gpui --open "C:\Windows"
fileskiff --gpui --split --open "C:\Windows" "C:\Users"
fileskiff --gpui --select "C:\Windows\notepad.exe" --maximized
```

主窗口现在默认使用 GPUI。日常启动可以直接使用 `fileskiff --open "C:\Windows"`。脚本需要定位回执或复用时，使用下文的 `--wait-ready`、`--json` 和 `--reuse`。原先独立打开的 `--gpui` 参数仍有效，紧跟 `--split` 可将前两个目录分列左右。

#### 原生映射窗口

```powershell
fileskiff --gpui --mappings
fileskiff --gpui --mappings --open "D:\项目" "D:\下载"
```

`--mappings` 须紧跟 `--gpui`。省略目录时读取已配置的桌面映射分组，有多个窗口时可从左上角切换分组。也可以从桌面映射窗口的右键菜单，或「设置 → 青屿桌面」进入。指定 `--open` 会将多个目录打开为临时标签。可配合 `--maximized` 使用。此入口独立运行，现有桌面及其映射布局保持不变。文件复制、移动等操作会实际作用于磁盘。

| 操作 | 快捷键或手势 |
| --- | --- |
| 切换标签 | Ctrl+Tab、Ctrl+Shift+Tab、Ctrl+1 至 9 |
| 切换映射窗口组 | Ctrl+PageUp / PageDown |
| 选择临时文件夹、关闭当前临时标签 | Ctrl+T、Ctrl+W |
| 筛选当前目录、清除筛选 | Ctrl+F、Esc |
| 编辑地址并全选路径 | Ctrl+L、Alt+D、F4 或点击末级路径 |
| 进入子目录、返回上一级 | 双击或 Enter、Backspace 或 Alt+↑ |
| 打开所在位置 | Ctrl+Enter |
| 预览、切换文件、关闭预览 | 空格、方向键、Esc 或空格 |
| 切换大图标、小图标、详细信息 | F7 |
| 刷新文件和图标 | F5 |
| 查看文件任务 | F12 |

拖到标签并停留约半秒可自动切页。窗口内默认复制，按住 Shift 移动。拖回原目录不会再次复制。遇到同名项目进入文件操作中心处理。切换标签保留本窗口中的筛选、滚动位置与选区。临时标签关闭后不会保存到桌面。手工改变桌面映射分组后需重新打开此窗口。

#### 原生主窗口常用操作

本地文件夹大小使用文件的逻辑长度，包含隐藏项。后台只读目录信息，跳过重解析点、需要从云端取回的项目和无法访问的内容。网络目录不自动遍历。大小列、悬停提示和右侧预览共用结果，完整结果在本机按目录修改时间校验，最多缓存 10 分钟。深层变更未必会改变外层目录的修改时间。`0 B` 表示合计为零，`…` 表示等待或正在统计，`≥` 表示下限，`—` 表示暂时没有可靠数值。多选时只要有尚未完成的目录，已知合计就用下限表示。按 F5 可跳过缓存。目录导航的 `--wait-ready` 不等待大小统计。

| 操作 | 快捷键 |
| --- | --- |
| 新建、关闭、重新打开最近关闭的标签 | Ctrl+T、Ctrl+W、Ctrl+Shift+T |
| 前后切换标签 | Ctrl+Shift+Tab、Ctrl+Tab |
| 双栏、切换活动栏 | F9、F6 |
| 切换详细信息、中图标、大图标、小图标、列表 | F7 |
| 原生设置 | F10 或 Ctrl+, |
| 打开或收起右侧暂存栏 | F3 |
| 文件操作中心 | F12 |
| 定位当前搜索结果、返回搜索 | Ctrl+Enter、Alt+← |
| 上一页、下一页搜索结果 | Alt+PageUp、Alt+PageDown |
| 切换右侧预览、打开窗口内预览 | F8 或 Alt+P、空格 |
| 上一项、下一项、首项、末项 | ←、→、Home、End |
| 放大预览区域、返回列表 | F11、Esc 或空格 |
| 图片缩放、重置、顺时针或逆时针旋转 | + 和 -、0、R、Shift+R |
| 完整预览里复制本地图片、另存 PNG 副本 | Ctrl+C、Ctrl+Shift+S |
| 本地 PDF 中查找、切换匹配页 | Ctrl+F、F3 或 Shift+F3 |
| 跳转到 PDF 页码、复制本页文字 | Ctrl+G、Ctrl+C |
| 转到幻灯片、查找当前幻灯片、复制本页文字 | Ctrl+G、Ctrl+F、Ctrl+C |
| 在文本中查找、下一处、上一处 | Ctrl+F、F3、Shift+F3 |
| 输入原始行号、跳到首行或末行 | Ctrl+G、Ctrl+Home、Ctrl+End |
| 选中整行、按行扩选、复制选区 | 单击、Shift+单击或 Shift+↑/↓、Ctrl+C |
| 编辑支持的文本、保存原文件、另存 TXT 副本 | Ctrl+E、Ctrl+S、Ctrl+Shift+S |
| 上一页、下一页或切换工作表 | PageUp、PageDown |
| 查找当前工作表、切换匹配单元格 | Ctrl+F、F3、Shift+F3 |
| 输入单元格地址、向前或向后浏览 200 行 | Ctrl+G、Alt+PageUp、Alt+PageDown |
| 选择单元格、扩展选区、复制所选内容 | 方向键、Shift+方向键、Ctrl+C |
| 播放、暂停、播完后重播 | K |
| 后退或前进 5 秒 | J、L |
| 切换静音 | M |
| 切换播放速度、循环播放 | [ 和 ]、R |
| 新建文件夹、重命名、移到回收站 | Ctrl+Shift+N、F2、Delete |
| 复制、剪切、粘贴、复制路径 | Ctrl+C、Ctrl+X、Ctrl+V、Ctrl+Shift+C |
| 编辑地址、收藏当前目录、显示隐藏文件 | Ctrl+L 或 F4、Ctrl+D、Ctrl+H |
| 全盘搜索、切换侧栏 | Ctrl+F、Ctrl+B |
| 预览批量重命名 | 多选后按 F2 |
| 新建压缩包、解压 | Ctrl+Shift+Z、Ctrl+Shift+E |
| 在文件列表中撤销或重做，包括整批重命名 | Ctrl+Z、Ctrl+Y |

从空白处拖动可以框选多个文件，拖到列表边缘会自动滚动。要移动或复制现有选区，从已选中项目开始拖动。批量重命名可以添加前后缀、查找替换、编号或单独改某一行。解散文件夹前会显示直接子项和同名提示，已有同名内容会保留。

**撤销批量重命名（从 2.0.0-preview.145 开始）**　一批实际改名的项目共用一条记录。例如，选中 500 个文件后，如果规则只改了 120 个名称，回到当前窗口的文件列表按一次 **Ctrl+Z** 就会恢复这 120 个原名。按 **Ctrl+Y** 可重做。也可以在「操作记录」中核对数量和名称示例后操作。光标在输入框中时，撤销只作用于输入内容。

- 改名成功后，留意是否出现撤销提示。青屿只为整批均可核验的本地 NTFS 或 ReFS 项目提供撤销。网络盘、硬链接、目录链接等可能无法安全核验。
- 撤销前会核对文件、所在目录和目标名称。原名已被占用、文件丢失或被替换、文件被锁定时，先处理提示中的问题，再重试。只恢复名称，保留同一文件中后来编辑的内容。
- 操作记录属于当前窗口。关闭窗口、清除历史或记录被淘汰后不能再用它还原。撤销之后执行新的文件更改会清除原先的重做机会。

全盘搜索支持组合文件类型、目录范围、日期、大小和排除词。文件类型可以多选，其他条件共同生效。自定义日期包含结束当天。操作记录中仅能撤销或重做后端可安全还原的记录。永久删除需要再次确认，清空回收站前应先解除筛选。

双栏之间拖放默认复制，按住 Shift 移动。窗口内的地址、选区、筛选、排序和滚动位置由各栏独立维护。按空格会在当前窗口打开预览。单选时按当前列表顺序浏览，退出时选中最后浏览的文件。多选时按显示顺序浏览选中项，退出后保留多选。文字查找框内按 Esc 先退出查找。本机音视频可以直接在原生窗口播放。

图片预览中按 R 或 Shift+R 旋转，按 0 重置。复制或另存会保留当前方向及透明度，缩放只影响显示。保存时选择目标文件夹，青屿会创建 PNG 副本，同名时自动编号，原文件保持不变。该操作限于可验证的本地图片，最多 1600 万像素，单边不超过 16384 像素。动图和多页图片仅导出当前帧，副本不包含照片元数据。若源文件有变化，请重新打开预览。

文本完整预览读取文件开头最多 1 MiB，超出时在工具栏提示。长行随视口宽度折行，左侧保留原始行号。Ctrl+F 在已读入文本中按字面查找，不区分大小写。同一行的多处命中分别计数，最多展示 10,000 处，超过时在总数后显示 +。点击工具栏行号或按 Ctrl+G 可跳转。按行复制时保留文件原来的换行，屏幕折行不会加入复制结果。Esc 可以退出查找、清除选区或关闭预览。以上查看操作也适用于能在压缩包中预览的文本。

预览可编辑的本机文本时，Ctrl+E 进入编辑。Ctrl+S 校验原文件后按原编码保存。如果文件已被其他程序改写、锁定或删除，保留当前窗口，按 Ctrl+Shift+S 选择目录。青屿会将当前草稿另存为 UTF-8 的 TXT 文件，重名自动编号。取消选择目录不会丢弃草稿。保存副本后仍留在原文件的编辑界面，后续修改需要再次保存。

在完整预览中查看本机 PDF 时，可点击页码或按 Ctrl+G 输入从 1 开始的页码。Ctrl+F 逐页查找，显示匹配页、该页出现次数及首个命中的文字片段。回车或 F3 切换到下一个匹配页，Shift+F3 反向切换。Esc 先退出输入，再关闭预览。Ctrl+C 复制当前页文字，输入框有焦点时仍按正常文本编辑处理。查找最多列出 500 个命中页，依赖 Windows 对 PDF 文字层的读取支持，扫描件可能需要另行识别文字。

PPTX 和 PPTM 在右侧预览和完整预览中显示当前幻灯片。PageUp / PageDown 翻页，Ctrl+G 跳转到指定页，Ctrl+F 展开当前页的文字查找，Esc 退出查找。焦点在页面时，Ctrl+C 可复制当前页文字。只绘制受支持的文本、图片、表格和基本形状，缺少字体或遇到复杂版式时可能与原稿有差异。预览不播放动画、不运行宏、不读取外部链接。修改源文稿后，需要重新打开预览。

在 XLSX 或 XLSM 完整预览中，点击左上角地址或按 Ctrl+G，输入 `AX273` 这样的地址即可跳转。Ctrl+F 搜索当前工作表的可见内容，可以找到当前行段以外的结果，最多列出 500 处。保留原始列标和行号，跳过隐藏工作表、隐藏列和隐藏行。预览最多读取前 128 列（A 到 DX），每次载入 200 行。对于可预览的压缩包内工作簿，也能直接查找和定位。

按 Enter 选中第一个可见单元格，方向键移动，Shift+点击或 Shift+方向键在当前行段内扩选，Ctrl+A 选择这一段的可见单元格。没有选区时 Ctrl+C 复制当前行段，有选区时只复制所选内容。多格之间用制表符和换行分隔。Esc 依次退出输入、清除选区、关闭预览。预览只读，公式使用文件中已有的计算结果，不执行宏，也不重新计算。

#### 右侧暂存栏

在原生主窗口中点击侧边栏「暂存」或按 F3。左侧保留当前目录，从文件列表拖入右栏只添加引用。切换标签后仍可以继续收集。向目标目录拖出默认复制，按住 Shift 移动，传输进入文件操作中心。按 F6 切换活动栏，空格预览。在暂存栏按 Delete 只移除引用。收起后恢复原视图。

#### 在压缩包中浏览

双击支持的压缩包或选中后按 Enter，打开原生浏览面板，按 Backspace 或 Alt+↑ 回到上级。Ctrl+F 可搜索当前目录及子目录。选中文件按空格预览，左右键切换。支持按项目勾选和整目录提取，提交后在任务中心查看结果。加密条目需输入正确密码。可通过面板入口使用系统关联程序打开原包。

单项预览上限为解压后的 24 MiB。包内受支持的音视频可在内存中直接播放，按 K 暂停或继续，按 J 和 L 后退或前进 5 秒。播放依赖本机 Windows 解码能力。超过上限或无法解码时，可以先提取该文件再用其他程序打开。

#### 搜索本机索引

在原生主窗口按 Ctrl+F。默认按原文搜索，点击「拼音」可加入拼音匹配。常规索引结果按名称、修改日期、类型或大小排序时，先对全部命中项排序，再按每页 500 项取回。后台文件夹大小只用于浏览本地目录，不作为全盘搜索的大小依据。点恢复顺序图标可以回到默认排列。名称按 SQLite NOCASE 排序，数字文件名的顺序可能和 Windows 自然排序不同。

连续输入会中止该栏较早的请求。原文无结果时，稍等片刻会在满足条件时尝试近似匹配并标明「模糊搜索结果」。索引更新后当前页会自动刷新。按 ↓ 进入结果，Ctrl+Enter 打开所在位置并选中，Alt+← 返回此前的搜索页。也可以用结果上方的定位图标和翻页按钮。界面显示的毫秒值是该次查询阶段耗时，不含输入防抖和后台统计总数的时间。

#### 文件操作中心

按 F12 或点顶部「任务」查看当前原生窗口的任务。复制、移动、粘贴、跨栏拖放、压缩和解压会进入同一队列。按 Esc 或点「收起」后任务继续执行。在其他标签页浏览不会改变目标位置。执行排队任务前会核对来源和目标目录，发现被替换会停止该任务。

- 普通本机 NTFS 文件复制、压缩和解压可在处理数据块时响应暂停与取消。同卷本地移动在项目之间响应。文件夹复制、跨卷移动和某些特殊存储交给 Windows，此时按系统文件操作窗口的提示操作。
- 同名冲突可保留两者、跳过或取消任务。保留两者会自动编号。多选时可将决定应用到本次其余冲突。取消不会撤销已完成的项目。
- 「本次记录」保留当前窗口最近 40 条任务，支持查看结果和打开目标目录。清除记录只会清空列表。需要撤销文件更改时，使用「操作记录」中的可撤销项。
- 查看任务面板的 F12 仅在原生主窗口生效。文件选择器中的 F12 仍用于回到系统对话框。

#### 播放音视频

打开右侧预览栏后，选中文件并点击「在此播放视频」或「在此播放音频」。按空格进入大预览时沿用当前进度和音量。也可以直接按空格打开音视频。要关闭自动播放，进入「设置 → 文件与预览 → 自动播放音视频」。右侧预览栏始终由用户点击开始播放。

在大预览中，点击画面或按 K 暂停和继续，拖动进度条定位，拖动音量条调整音量。左右方向键继续切换文件，空格和 Esc 关闭预览。切换文件后会释放旧媒体。同一轮连续浏览会保留音量和静音设置。点击速度按钮或按方括号键可在 0.5×、0.75×、1×、1.25×、1.5×、2× 之间切换。按 R 循环播放当前文件。速度和循环只作用于当前媒体，部分编码不支持变速。

使用 Windows 的媒体解码能力，无需安装 FFmpeg。只处理本机可用的普通文件，跳过网络路径、重解析点及需要从云端取回的文件。是否能播放取决于容器和编码。预览画面按比例缩放，最长边 1280 像素，最多 1280 × 720 个像素，帧率上限 24 fps。独立的「高级预览」也使用 Windows 的媒体解码能力。

点左侧栏底部的「设置」或按 F10 打开设置。显示隐藏文件和受保护的系统文件会同步到各标签页，Ctrl+H 临时切换当前栏。设置页可以搜索快捷键。使用 `--index-root` 隔离测试时，系统集成和桌面设置禁止写入。

主窗口右上角可打开文件夹监控和局域网互传。通过「互传 → 目录比较」核对两栏内容，确认预览后才能开始同步。设置中可以查看命令帮助、清理数据与卸载。

### 接管 Windows 文件选择窗口

在「设置 → 系统集成」打开「用青屿选择文件」。总开关默认关闭。启用「自动用青屿选择」后，青屿会接管可识别的 Windows 标准「打开文件」「选择文件夹」和「另存为」窗口，并在调用方窗口所属的可用区域内居中显示。原窗口仍由发起请求的应用管理，识别期间可能短暂可见。青屿接管时会临时隐藏原窗口的画面，移动青屿选择器也不会露出另一个文件框。按 F12 可以返回原窗口。如果青屿启动失败或选择器意外退出，原窗口会恢复，青屿不会自动确认文件。

| 操作 | 结果 |
|---|---|
| 在青屿中确认 | 按原窗口允许的类型和数量提交文件或文件夹。**网页可能立即收到文件并开始上传。** 请先核对接收方和所选路径。 |
| 另存为 | 保留建议文件名、原有格式和合法扩展名，原应用负责写入。重名覆盖和权限提示仍由 Windows 或原应用处理。 |
| 按 Esc、点「取消」或关闭青屿选择器 | 取消本次选择。若原应用需要短暂恢复，青屿会等原窗口能接收输入后再退出选择器。若你切换了应用，或系统弹出其他提示，青屿会停止尝试恢复焦点。 |
| 按 F12 或点「在系统窗口继续」 | 在原窗口继续操作，本次不会再次自动唤起青屿。 |
| 按 F11 或点「在系统窗口继续此目录」 | 请求原窗口切换到当前盘符目录，核对位置后才填入有效的另存名。不会自动提交。若位置无法核实，请在原窗口确认。 |
| 在系统窗口中按 Ctrl+Shift+O 或 Ctrl+G | 启用快捷键后，前者手动唤起青屿，后者跳到青屿当前目录。 |

若只想按需调用，关闭「自动用青屿选择」并保留快捷键。可按可执行文件名排除应用，例如 `chrome.exe`。自绘窗口、管理员窗口和部分自定义对话框可能无法接管。若无法确认原窗口身份，或原窗口的目录、筛选条件、输入内容发生变化，青屿会停止提交。请在原应用核对当前状态。

### 桌面组件和文件选择位置

在青屿桌面的空白处右键选择「添加组件」。新组件默认展开，背景不透明度为 40%。可从组件的「…」菜单修改名称、折叠和锁定状态。

- 「监控动态」与主窗口的「文件夹监控」共享规则、启停状态和变化记录。默认显示全部规则，点击来源栏可切换规则。点击右侧状态或在右键菜单选「文件夹监控」即可编辑。选择已有文件夹会沿用其规则。选择新目录会添加仅记录、不递归、不通知、不触发动作的规则。组件最多显示最近 64 条文件变化，不扫描旧文件。暂停后仍保留历史，清空记录同步生效。删除规则不会自动重建，关闭组件不会删除规则。
- 「暂存」与主窗口和选择器共用同一清单。将文件拖入或按 Ctrl+V 只添加引用。拖到桌面或映射文件夹时复制，按 Delete 移出暂存。移除组件不清空暂存。无法验证原文件身份时操作会停止。
- 选择「添加组件 → 倒计时」后，点卡片底部的 1、2、3、5、10、30 或 45 即可开始。计时过程中点其他时长会重新开始。点铅笔可输入自定义分钟数，如 25，或指定日期和时间，如 2027-05-01 09:00。只输入日期按当天零点计算。
- 到时后卡片保留「时间到」和对勾，按分钟设置时可点「再来一次」。在「更多」中可关闭「到时提醒」、切换秒数或清除当前计时。系统通知的显示和声音遵循 Windows 设置。青屿桌面关闭时不发送通知，重新打开后不会补发已经结束的提醒。
- 系统接管的文件选择器在调用方应用上居中，独立窗口按当前显示器的工作区居中，并避开任务栏。

Chrome 和 Edge 的「图片另存为」会使用原生窗口预填的图片名和类型。即使地址栏只显示 Downloads、桌面、文档、图片、音乐或视频，三类窗口也会向 Windows 查询对应的实际目录，支持重定向。对于没有指定任何保存类型的标准保存框，青屿保留不限制类型的设置。

如果显示的是「此电脑」、库等无法确定实际目录的虚拟位置，或原应用使用特殊确认按钮、复杂筛选表达式，青屿会保留系统窗口。网页自绘选择器、应用内部的云保存页和以更高权限运行的窗口也可能不适用。

Chrome 和 Edge 的网页有时会要求上传整个文件夹。此时青屿会显示「上传当前文件夹」或「上传所选文件夹」，并在底部标明接收方。请核对文件夹范围，浏览器可能把目录中的文件交给网页。原浏览器的后续确认仍由它自己处理。普通目录选择仍显示「选择当前文件夹」或「选择此子文件夹」。在选择器中取消不会提交文件。

### 命令行调用独立选择器

在青屿选择器内编辑地址时，Esc 先恢复原地址，焦点回到列表后再按 Esc 才会取消选择。用地址定位文件仍需亲自确认。另存为切换目录时保留原文件名。

独立调用 `--pick-file --multiple` 时，可以在文件名框用空格分隔带双引号的路径，例如 `"D:\报告 1.txt" "D:\收件\附件.txt"`。多选去重后返回，任一文件不存在或不符合筛选条件时保留输入。单选框不接受多条路径。Edge、Chrome 和使用标准 Windows「打开」框的其他应用，在原窗口确认支持多选时也可以从多个目录选取文件。未确认支持时按 F12 回到原窗口。

程序直接调用 `--pick-file`、`--pick-folder`、`--save-file` 时仍使用原有 [JSON 回执](#交互式文件选择器)，无需启用系统集成。需要多选时使用 `--pick-file --multiple`。在独立选择器中，Ctrl+L 或 F4 选中地址，Ctrl+F 进入全盘搜索，Alt+N 选中文件名，Ctrl+Shift+N 新建文件夹。按空格可调用独立预览窗口，该窗口使用 GPUI。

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

调用程序可以打开青屿的独立选择窗口。先运行 `fileskiff --capabilities --json`，确认 `commands` 包含所需命令。程序已经知道目标路径时用 `--select` 定位，需要用户决定选哪些文件时用 `--pick-file`。这组命令需要调用方主动发起，不会改变其他程序的默认对话框。

```powershell
fileskiff --pick-file --filter "*.zip;*.7z" --source downloads --json
fileskiff --pick-file --filter "*.tar.gz" --source search --json
fileskiff --pick-file --initial-dir . --name "交付清单.xlsx" --filter "*.xlsx" --json
fileskiff --pick-file --multiple --source shelf --json
fileskiff --pick-folder --initial-dir "C:\Windows" --json
fileskiff --save-file --name "项目资料" --filter "*.zip" --json
fileskiff --save-file --name "旅行资料.tar.gz" --filter "*.zip;*.gz;*.tar.gz" --json
```

| 参数 | 作用 |
| --- | --- |
| `--pick-file` | 选择已有文件。`--name` 预填可编辑的文件名。加上 `--multiple` 后可框选，在列表按 Ctrl+A 可全选当前可见的文件。文件夹用于导航。可从暂存清单选取不同目录的文件。重复路径只返回一次。 |
| `--pick-folder` | 选择一个已有文件夹，或直接确认当前目录。 |
| `--save-file` | 选择保存位置和文件名。加 `--name "项目资料.zip"` 可预填文件名，目录用 `--initial-dir` 指定。 |
| `--filter "*.png;*.jpg"` | 用于选文件和另存。按分号分隔扩展名模式，支持 `*.tar.gz`，忽略大小写。省略参数或单独用 `*.*` 可接受所有文件。请在命令行中给整个模式加引号。 |
| `--initial-dir DIR` | 设置起始目录，目录必须已存在。 |
| `--close-on-stdin-eof` | 应用可在启动选择器时重定向标准输入，并保持管道写端打开。关闭该写端会结束正在等待的选择，不会提交文件。 |
| `--source NAME` | 指定起始视图。可选 `shelf` 暂存、`search` 搜索、`recent` 最近、`favorites` 常用位置、`tabs` 已打开的目录、`downloads` 下载。 |
| `--index-root DIR` | 可重复指定，限定索引范围并使用对应的配置范围。用户仍可浏览其他目录。 |

在「最近」、全盘搜索或暂存中选中文件后编辑文件名，青屿会从该文件所在目录解析新名称。刷新或筛选掉原记录仍保留此位置。主动切换目录、另选文件或输入绝对路径可更换目标。跨目录多选时，输入框会给每个文件保留带引号的完整路径。

在选择器的全盘搜索中，原程序要求的文件类型会先参与索引查询，再统计和分页。比如 `*.tar.gz` 会匹配文件名的完整后缀，不会把普通 `.gz` 文件算入总数。每页最多显示 500 项。使用结果区的箭头或 Alt+PageUp、Alt+PageDown 切换页面。Ctrl+Enter 在选择器中打开所在目录并选中目标，便于核对同名文件。模糊结果有单独标记，仍需手动确认。

对于主动集成，先通过 `--capabilities --json` 的 `options` 检查 `close-on-stdin-eof`。它是可选的生命周期通知，只监测调用进程持有的输入管道是否关闭，不接受选中文件等指令。调用方需要持续持有管道的写端，不应使用会自动关闭标准输入的等待封装。没有重定向管道会收到退出码 2。连接中断时，独立选择器以退出码 8 返回 `{"ok":false,"cancelled":false,"error":"caller_closed","paths":[]}` 及说明信息。用户主动取消仍为退出码 1。Windows 原窗口协作模式失去原窗口后不再提交或取消原应用的选择。

**返回时机。** 三个模式互斥，每次调用独立等待用户确认或取消。请在后台任务中等待进程结束。默认输出一行 UTF-8 JSON，兼容 `--json` 和 `--no-dialog`，后者仍会显示选择器。请勿混用导航与窗口路由选项，选择器也不接受 `--wait-ready`、`--timeout-ms` 或 `--request-id`。

**确认时**退出码为 0，`paths` 包含一个或多个绝对路径。

**另存为改名**时，青屿默认选中文件名主干。按 Alt+N 可重新选择主干，按 Ctrl+A 可编辑整个文件名。切换保存目录时会保留输入。以 `--name "旅行资料.tar.gz" --filter "*.zip;*.gz;*.tar.gz"` 为例，输入 `备份` 得到 `备份.tar.gz`，输入 `备份.zip` 得到 `备份.zip`。请核对底部显示的目标路径。

用户明确输入的合法扩展名优先。若文件名没有扩展名且尚未匹配筛选条件，青屿会沿用原建议名中符合条件的最长后缀，没有匹配项时才补上筛选列表的第一项。未指定筛选条件或使用 `*.*` 时，不会强制补后缀。扩展名只影响返回的路径，实际文件格式由调用程序决定。

独立的 `--save-file` 遇到同名文件会请求确认。确认前会重新核对文件标识、大小及时间。文件系统提供独立变更时间时，即使文件大小和修改时间保持不变，也能检测到部分改写。检测到变化后会再次询问。由其他应用发起的 Windows 保存窗口保留原应用的覆盖确认。

**青屿只返回路径。** 调用程序负责创建或覆盖文件，写入前仍应检查目标并处理权限、文件变化和同名冲突。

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

从 2.0.0-preview.101 开始，可用 `fileskiff --archive "D:\下载\样本.zip" --json --no-dialog` 直接打开压缩包浏览面板。一次只接受一个已有且支持的压缩包，默认复用窗口并等待界面接收。成功回执含 `shellAction: "browse"`。列出条目、输入密码和实际解压是后续步骤。保留原有 `--open` 传文件只定位的行为。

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
| `--restore-desktop` | 单独使用，[恢复青屿桌面](#恢复青屿桌面)。 |
| `--uninstall` | 单独使用，交互式打开清理与卸载向导。 |
| `/select,PATH`、`/open,PATH`、`/e`、`/n` | 常用 Explorer 调用形式。逗号只分隔开关前缀。支持 `shell:Desktop`、`shell:Downloads`、`shell:Documents`、`shell:Pictures`、`shell:Profile` 等文件系统别名。侧栏可打开内置回收站。要从命令行直接指定回收站、此电脑等虚拟 Shell 对象，或使用 `/root`，仍需 Explorer。 |

查询类命令每次选一个，不能和导航、选区修改、等待就绪参数混用。`--query` 自带句柄或 `active`，不要再附加 `--window`。独立的 `--quicker-fm describe` 和 `--quicker-fm call --request-file FILE` 使用 [Quicker 文件管理器协议 v1](https://github.com/QuickerOrg/Quicker2-issues/blob/main/docs/integrations/file-manager-protocol-v1.md)。青屿声明 `openFolder`、`reveal` 和 `context` 三项能力。该协议有独立的请求和回复格式，不与本表的 JSON 回执参数混用。程序内部通信和维护开关不对外提供。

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
| `--maximized` | 本次调用优先最大化，不改写「设置 → 常规 → 启动时的窗口状态」选项。未指定时，新建主窗口按该设置打开，复用已有窗口保留其当前布局。Windows 决定实际焦点。 |
| `--index-root DIR` | 可重复，用于限制索引范围和分离测试会话。自动复用匹配相同索引范围的窗口。显式指定句柄并给定范围时也校验该范围。这不是文件访问沙箱。 |

三个窗口模式互斥。`--new-window` 和 `--window` 互斥。`--tab`、`--pane`、`--activate` 不能和 `--split`、`--new-tab` 组合。`--activate` 不带路径。`--background` 不和激活、最大化、预览组合。显式句柄可恢复隐藏窗口，自动复用跳过隐藏窗口。最小化窗口可以命中，前台请求会尝试恢复，后台请求不主动恢复。

批量命令只选择一个窗口，各组在这个窗口中独立处理，避免把一个请求拆散到多个窗口。同路径有多个候选时优先当前标签和活动栏。普通浏览不会关闭已有标签以腾出空间，单个窗口最多 24 个标签。如果窗口有模态操作或预览编辑，青屿可能返回 `busy`。请保留用户的草稿，等用户完成操作后再试。

```powershell
fileskiff --select "D:\下载\A.zip" --reuse --wait-ready --json
fileskiff --open "D:\图片" --new-tab --background --wait-ready --json
fileskiff --open "D:\下载" "D:\图片" --split --new-window --wait-ready --json
fileskiff --window 123456 --tab tab-2 --pane right --select "D:\图片\A.png" --wait-ready --json
fileskiff --window 123456 --activate --tab tab-1 --wait-ready --json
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
  "reused":true, "tabId":"tab-1", "createdTabs":[], "activeTab":0, "activeTabId":"tab-1",
  "activePane":"left", "view":"directory", "path":"C:\\Windows",
  "selection":["C:\\Windows\\notepad.exe"], "selectionCount":1, "truncated":false,
  "ready":true, "previewed":false, "partial":false, "skipped":[], "fallback":[],
  "results":[{"tabId":"tab-1","pane":"left","path":"C:\\Windows","selectionCount":1,"ready":true}]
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
  "activeTab":0,"activeTabId":"tab-1","activePane":"left","path":"D:\\下载",
  "selection":["D:\\下载\\A.zip"],"ready":true,"minimized":false,"foreground":true,
  "tabs":[
    {"id":"tab-1","title":"下载","path":"D:\\下载","active":true,"activePane":"left",
     "ready":true,"split":true,"selection":["D:\\下载\\A.zip"],
     "panes":{"left":{"path":"D:\\下载","selection":["D:\\下载\\A.zip"],"ready":true},
              "right":{"path":"D:\\图片","selection":["D:\\图片\\B.png"],"ready":true}}},
    {"id":"tab-2","title":"文档","path":"D:\\文档","active":false,"activePane":"left",
     "ready":true,"split":false,"selection":["D:\\文档\\C.txt"],
     "panes":{"left":{"path":"D:\\文档","selection":["D:\\文档\\C.txt"],"ready":true},"right":null}}
  ]
}
```

- `hwnd` 为十进制字符串，`pid` 为数值。`activeTab` 从 0 开始。`activeTabId` 和 `tabs[].id` 在窗口内标识标签，拖动排序时仍然有效。标签关闭或窗口重启后应重新查询。不要跨窗口单独存储标签 ID。
- `tabId` 表示首个目标标签，`createdTabs` 表示新增标签，`reused` 指是否复用窗口。`results` 按请求中的目录组给出实际标签、栏、路径、数量和就绪状态。需要核对后台请求时，用 `results[i].tabId` 找到 `tabs[].id`，再按 `results[i].pane` 取 `panes.left/right.selection`。顶层 `path/selection/ready` 代表用户当前视图，可能与后台目标不同。
- 窗口正在核实下一个目录时，相关窗格返回 `navigating=true`、`ready=false`。此时路径和选区仍对应可见的旧列表，请等待操作结束再读取。如果新目录读取失败，窗口维持原位置。
- 「最近」和「暂存」加载完成后，可用 `--selection` 读取选中的真实路径，`view` 分别为 `recent` 和 `shelf`。这两个视图及回收站没有单一的当前目录，`path` 为 `null`，`--current-dir` 返回 `not_ready`。回收站保持 `view=recycleBin`、`ready=false`，`--selection` 返回 `not_ready`。
- `tabs[].selection` 和 `ready` 是各自活动栏的状态。`left/right` 是兼容字段，保存目录路径。`panes.right=null` 表示没有右栏。`view=search` 时顶层选区来自搜索结果，实际栏的选区看 `panes`。`--query` 读取最近公布的快照，手工交互到快照发布有很短的异步间隔。
- 普通启动恢复标签时，先加载当前可见栏。其他已恢复栏保留原路径和标签标识，首次加载前返回 `ready=false` 和 `deferred=true`。切换标签，或使用 `--window`、`--tab` 指定它打开目录或定位文件，都会触发读取。需要等待结果时加 `--wait-ready`。只查询状态不会触发读盘。
- `selectionCount` 为真实数量。共享快照上限为 1 MiB，优先保留活动栏的完整选区，再放入能容纳的其他整组选区。超限的栏返回 `truncated=true` 和空数组，其他栏仍可读取。遇到截断标记请勿把空数组当作未选择。涉及超限选区的等待请求及 `--selection` 会报告 `too_large`。请求可能已执行，先回读目标窗口再决定是否缩小批次。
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

### 文件选择器的常用操作

- **青屿已选**　在活动栏选中一个符合格式的本地文件，打开选择器后单击候选行或按 F8 填入，按 Enter 确认。双击候选可直接确认。仅查看最近一个可见主窗口的活动栏，多选不截取第一项。确认时重新核对来源与文件身份，无法核实的项目请手动选择。点候选右侧的 × 可在本次隐藏，长期关闭请到设置的「文件与预览」。
- **筛选与多选**　独立多选窗口保留同一目录筛选、排序或同一搜索翻页时的选择。底部显示隐藏数量，点击「移除隐藏项」从选区剔除，不删除文件。切目录或发起新查询时重新选择。
- **同词搜索**　目录筛选无结果时，点击「在全盘搜索」或按 Ctrl+F 继续搜索，仍按调用方给出的类型筛选。Esc 先回到之前的筛选，再清空筛选，最后取消。输入法组字、地址编辑或弹层优先处理。
- **系统窗口**　F11 与 F12 只在接管系统文件框时可用。F11 带目录，F12 保留原位置。是否可多选以该次打开的系统文件框为准。上文为默认键位，快捷键设置可调整。

### 暂存、最近下载与跨目录选择

| 场景 | 方法 |
| --- | --- |
| 从已有暂存清单选取 ZIP | `fileskiff --pick-file --source shelf --filter "*.zip" --multiple --json` |
| 从最近下载选择图片 | `fileskiff --pick-file --source downloads --filter "*.jpg;*.png" --json` |
| 跨目录组装一批文件 | `fileskiff --pick-file --multiple --json`，选好第一批后按 Alt+A，切换目录继续挑选 |
| 选目录 | `fileskiff --pick-folder --json`，输入文件路径后先进入父目录，需再次确认 |

- 「暂存」读取原清单，按格式和有效性筛选。不会因取用而移出暂存。打开文件时「最近下载」仅查看 Windows 下载目录的当前层，按修改时间从新到旧排列。忽略常见未完成后缀及有 .aria2 控制文件的项目。普通「下载」仍可浏览子目录。
- 独立多选时点击「加入本次」或按 Alt+A 将一批本机 NTFS / ReFS 普通文件留下。点击「本次已选」或按 Alt+B 核对位置、逐项移除或清空。在列表中按 Ctrl+Z 撤销最近的清单操作，保留至多 12 次。当前还有文件被选中时，「加入并打开」将其和已加入的文件一起交付。按文件身份去重，保留先加入的路径。清单仅供当前窗口使用，夹带失效项目时整批停止。不会复制文件到中转目录。
- 「打开」列表可切换大图标。选中图片或视频后按空格，以左右键连续查看同页邻近媒体，最多 512 项。预览不会改变实际选区。将本机真实文件拖入列表，单选时仅填入，多选时加入本次清单。含不符合要求的项目时整批拒绝。
- 由青屿接管的另存为窗口按当前应用窗口身份和文件类型分开，显示本次后台会话内最近选过的至多三个目录。位置可清除，不记录文件名，不承诺原程序已完成写入。独立调用不推断宿主身份。
- 兼容的系统文件框经两次核实允许多选时，可以一次交付多个绝对路径。无法从原窗口确认支持多个返回值时，可按 F11 带目录回系统窗口，或按 F12 在原位置继续。不会将多选截成第一项。自定义按钮、虚拟目录或不支持的类型保留原生行为。

### Edge、Chrome 与 Windows 应用跨目录多选

在「设置 → 系统集成」开启「用青屿选择文件」。网页或应用允许多选且系统窗口的文件列表可核实时，选择器下方显示「可多选」。从暂存、最近下载或普通目录选择后按 Alt+A 加入清单，Alt+B 核对，确认后将原文件的路径一次交给发起应用。网站收到文件后是否立即上传由网站决定。

- 选择器展示与交付前各核对一次原窗口、文件列表及多选能力。无法确认时不把多项回执降为第一项。遇到不支持的窗口，请在原应用的系统文件框中继续。
- 不建立临时文件副本。快捷方式、可能被系统展开的环境变量或总长度超过 32,766 个 UTF-16 单元的选择不能直接交付。可用 F12 回到原窗口核对，或将很大的选择拆成几批。
- 用户取消时不向网页发送路径。浏览器网站本身的文件数量、格式及大小限制仍有效。
- 普通应用需要有明确所属窗口，并且由同一进程展示标准 Windows 模态「打开」框。Edge 和 Chrome 也支持由同一浏览器的另一个进程展示文件框。单选网页、另存为和选择目录不会变成多选。管理员应用、自绘窗口和无法确认来源的文件框不保证支持。
- 如青屿选择器未响应，可右键托盘中的青屿图标，点「恢复系统文件窗口」。这个入口只在接管期间出现。它会放弃本次尚未提交的清单并显示原来的系统文件框，不代按确认或取消。长时间浏览不会自动触发恢复。

### 快速访问

「设置 → 文件与预览 → 双向同步 Windows 快速访问」默认开启。青屿主窗口和文件选择器显示 Windows 已固定的本地文件夹，隐藏与青屿原有收藏重复的条目。点击地址栏星标、按 Ctrl+D 或在文件夹菜单收藏及取消收藏，会同步更改 Windows 的固定状态。当前窗口重新激活或按 F5 时刷新 Windows 的变更。只同步固定状态，不改变资源管理器的排序，不导入常用但未固定的项目。

关闭此功能后使用青屿本地收藏，不批量解除 Windows 已固定的目录。显式指定索引范围的隔离实例不访问系统固定项。
