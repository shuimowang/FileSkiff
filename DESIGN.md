---
name: FileSkiff
colors:
  primary: "#74DFC8"
  light:
    surface: "#FFFFFF"
    navigation: "#F2F5F8"
    group: "#F7F9FA"
    field: "#FFFFFF"
    text: "#1F2937"
    secondary: "#516070"
    chrome: "#F8FAFB"
    titlebar: "#EAF0F3"
    tab: "#FFFFFF"
    subtle: "#606F80"
    hover: "#E8EFF4"
    border: "#D5DDE4"
    divider: "#E5EAEF"
    accent: "#006E64"
    soft: "#DAF0EB"
    selected: "#D6EEE9"
  dark:
    surface: "#1D232B"
    navigation: "#191F27"
    group: "#212831"
    field: "#1B2129"
    text: "#E6EDF3"
    secondary: "#B2BFCE"
    chrome: "#20262E"
    titlebar: "#151A20"
    tab: "#2A343E"
    subtle: "#98AABC"
    hover: "#2A343F"
    border: "#37424F"
    divider: "#303945"
    accent: "#74DFC8"
    soft: "#20433F"
    selected: "#234945"
typography:
  title:
    fontFamily: Segoe UI
    fontSize: 18px
    fontWeight: 600
    lineHeight: 26px
  body:
    fontFamily: Segoe UI
    fontSize: 13px
    fontWeight: 400
    lineHeight: 19px
  note:
    fontFamily: Segoe UI
    fontSize: 12px
    fontWeight: 400
    lineHeight: 18px
rounded:
  control: 6px
  group: 9px
  dialog: 12px
spacing:
  icon-text: 8px
  control-gap: 12px
  group-inset: 16px
  content-inset: 24px
---

# 青屿 FileSkiff 视觉规范

适用于青屿的 Windows 原生界面。参考旧版的阅读顺序与信息密度，保留 GPUI 的单行标签式标题栏、虚拟列表、预览和可调整布局。

## 代码入口

- 颜色、字体、尺寸与 GPUI Component 主题在 [appearance.rs](src/native_picker/appearance.rs) 统一。界面使用语义颜色；组件使用同一调色板覆盖主题默认值。系统外观变化、切换主题和新建独立窗口都要同步。
- 导航和预览使用不同层次。导航以 panel 为底，主区用 bg，工具区和列标题共用 chrome，相关设置用 group，输入框用 field。选中表格行用 selected，鼠标悬停用 over。普通分隔使用 divider，需要识别边界或可拖动时用 edge。
- 保留原生文件图标和 Segoe Fluent Icons。静止时命令使用次要前景，悬停或按下时增强。禁用命令不出现可点击的高亮，删除按钮在可用且悬停时显示警示色。
- 视图通过共享输入框样式统一字体与边距。聚焦控件用清晰的强调色边界，避免过厚的外圈与邻近控件重叠。深浅主题都需检查禁用、聚焦、选中和错误状态。

## 视觉目标

文件管理器要方便长时间浏览和反复选择。先看到文件名和选区，再看到当前路径、日期与大小，最后才是工具。设置页要能从左侧类别一路扫到右侧选项和开关。一个区域只保留一个最明显的视觉重点。

## 文字

在 GPUI 窗口使用灰度抗锯齿，减少分数缩放下深色背景的彩色字边。文字渲染由 GPUI 处理，保留系统显示设置。

- 保留 Segoe UI。简中优先回退 Microsoft YaHei UI，繁中 Microsoft JhengHei UI，日文 Yu Gothic UI，韩文 Malgun Gothic。检查系统实际字形，尤其是中英文、日期、路径和符号混合的文件名。
- 文件名 13/18，日期、类型、大小 12/18。设置正文 13/19，帮助说明 12/18。页面两侧标题统一 18/26。组名 12/18，颜色次要，使用中等字重。大部分字段常规字重，仅当前选中项及页面标题适度加粗。
- 以上单位为逻辑像素，斜线前为字号，后为行高。让 GPUI 处理缩放。不要为修一处输入框改变全局 rem、缩放按钮命中范围或手动乘以 DPI。

## 主窗口

- 保留自绘标题栏与标签、返回组合、面包屑路径、双栏和预览。常用位置和下方固定的设置入口继续可见。以文件名为最高优先级，在窄窗口隐藏低频文字之前检查图标提示、键盘入口和焦点环。
- 地址栏显示、地址栏编辑、当前文件夹筛选采用同高 32、同字号 13、相同的输入框底色和边框。编辑使用 20 行高，光标和选区要清楚。检查进入编辑时基线是否跳动，Ctrl+L 后可直接 Ctrl+C。
- 标题栏、路径和工具命令保持紧凑。路径与工具栏共享背景，只在进入文件表头处显示明确分界。图标在静止时降低对比度，悬停和键盘焦点才增强。保留 32 像素文件行作为起点，表头与预览标题均为 30。
- 搜索面板和右侧预览共用正文、字段名、次要信息三层，避免重复显示大标题、粗体字段或大面积亮色。选中与键盘焦点须可独立辨认。
- 调色板、输入控件和字体回退见 [appearance.rs](src/native_picker/appearance.rs)，文件行见 [view.rs](src/native_picker/view.rs)，面包屑见 [address.rs](src/native_picker/address.rs)。组件自己的字号与背景能覆盖父级样式，须检查控件本身及焦点状态。

## 批量操作的名称对照

- 批量重命名以原名和新名的对照为主，顶部显示规则，底部固定检查结果、取消和提交。窗口随可用空间调整，少量项目按初始文件名估算高度，输入时保持位置稳定。规则可折叠，F11 在可用工作区内展开或还原。
- 序号、原名、箭头、新名与编辑入口共用列宽。默认按实际文本换行，用变高虚拟列表避免一次布局整批文件。单行模式从中间省略并保留后缀。冲突原因另起一行，保留拟用名称和原序号。跨目录时在原名下显示所在文件夹。
- 逐项修改留在对照区内，保留扩展名时默认只选中文件名主体。Enter 更新预览，Esc 先放弃这一项。规则仍在检查或结果过期时禁止整批提交。应用前再次核对文件身份与冲突。

## 常规设置

- 常规弹窗 850 × 620，侧栏默认 186，日语 218，右区边距 24，卡片内边距 16。小窗口优先保留可访问的关闭按钮和导航，正文滚动，说明文字按可用宽度换行。所有输入控件右缘对齐，下拉框参考宽度 204，最长语言需单独测试。
- 深色按导航、内容、分组逐层提亮。输入控件略深，保持明确可交互性。组内分隔线缩进到文字起点，颜色比卡片外框更淡。静止状态避免每行都独立包框。
- 当前分类用短竖线、浅色选区和文字共同表示。主题预览采用相同微缩窗口结构。新手向导保留为低强调的可点击操作。关闭状态的开关也应与背景分明，禁用时另给解释。
- 快捷键保留行内加号、按键录制、单独移除和冲突提示。令命令名称先于删除符号吸引注意，键盘焦点或鼠标悬停时增强操作按钮。
- 源码从 src/native_picker/settings.rs、settings/choice.rs、settings/shortcuts.rs 和 system_settings 统一视觉规则。旧版参考 ui/style.css 和 ui/settings.css。保留原生窗口功能，避免将测试模式的只读提示当作正式界面的布局要求。

## 一次修改的验收方法

1. 用同一个测试目录、相同窗口尺寸、缩放和选区，记录修改前后截图。一次只改变一组因素。分别观察字体层次、明暗和分隔线、布局和留白。查看原始像素后再判断抗锯齿或文字发虚。
2. 深浅两套主题各试 100%、125%、150% 缩放，以及窄窗口、最大化、双栏和预览。检查长路径、中文夹英文、空目录、五种语言、文件选中、未聚焦、加载及失败状态。
3. 验证鼠标、键盘和触控板。焦点清晰、地址栏全选、标签切换、Esc 逐层退出和快捷键录制不能退化。试用仅靠键盘完成筛选、修改设置、返回文件列表。
4. 记录实测与仍未证实的差异。示意图只用于选方向，不能代替 GPUI 渲染、命中测试和缩放验证。

## 可交给 AI 的评审要求

请先阅读这份视觉规范和本项目的实际 GPUI 依赖。用同一目录、同一主题和缩放对照两张实机图。列出最先吸引目光的三个元素，并说明这是否符合当前操作。每个问题给出证据、影响、对应 Rust 控件与最小修改。优先处理文字层次、对齐、分隔和状态，保留原有功能与键盘可达性。分开记录审美偏好、可以测量的差异和需要实际运行验证的推断。

## 参考

[GPUI Kit 桌面设计指南](https://github.com/longbridge/gpui-kit/blob/main/skills/gpui-kit-design-guides/references/design-guides.md) · [Impeccable](https://github.com/pbakaus/impeccable) · [Google Labs DESIGN.md 格式](https://github.com/google-labs-code/design.md)
