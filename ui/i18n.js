(() => {
  "use strict";

  // Bind the application template once, before any file names or previews exist.
  // Only these original nodes are updated when the user changes language.
  const labels = {
    "青屿文件管理器": "FileSkiff",
    "全盘搜索": "Search",
    "常用位置与驱动器": "Favorites and drives",
    "设置": "Settings",
    "切换深浅外观": "Toggle light and dark mode",
    "调整侧栏宽度": "Resize sidebar",
    "收起侧栏": "Hide sidebar",
    "文件夹标签页": "Folder tabs",
    "新建标签页": "New tab",
    "文件夹导航": "Folder navigation",
    "后退": "Back",
    "前进": "Forward",
    "上一级": "Up",
    "刷新": "Refresh",
    "文件夹地址": "Folder address",
    "编辑地址": "Edit address",
    "当前路径": "Current path",
    "复制当前目录路径": "Copy folder path",
    "转到地址": "Go",
    "筛选当前目录": "Filter this folder",
    "筛选当前文件夹": "Filter this folder",
    "清除筛选": "Clear filter",
    "文件操作": "File operations",
    "新建文件夹": "New folder",
    "剪切": "Cut",
    "复制": "Copy",
    "粘贴": "Paste",
    "重命名": "Rename",
    "移到回收站": "Move to Recycle Bin",
    "压缩与解压": "Create or extract an archive",
    "压缩": "Archive",
    "局域网互传": "LAN transfer",
    "互传": "Transfer",
    "监控文件夹": "Monitor folder",
    "监控": "Monitor",
    "在当前文件夹打开终端": "Open a terminal here",
    "终端": "Terminal",
    "排序": "Sort",
    "视图": "View",
    "双栏": "Split",
    "双栏（F6 切换焦点）": "Split view (F6 to switch panes)",
    "预览": "Preview",
    "文件夹内容": "Folder contents",
    "调整预览宽度": "Resize preview",
    "文件预览": "File preview",
    "快速切换视图": "Change view",
    "搜索文件名，或直接选择筛选条件": "Search by name or choose filters",
    "全盘搜索文件名": "Search all drives by name",
    "清空搜索": "Clear search",
    "重新核对本机索引": "Refresh local index",
    "关闭搜索": "Close search",
    "搜索类型": "Search type",
    "全部": "All",
    "文件": "Files",
    "文件夹": "Folders",
    "搜索结果": "Search results",
    "上一页": "Previous page",
    "下一页": "Next page",
    "打开所在位置": "Open file location",
    "打开": "Open",
    "全盘搜索（Ctrl+F）": "Search (Ctrl+F)",
    "收起侧栏（Ctrl+B）": "Hide sidebar (Ctrl+B)",
    "新建标签页（Ctrl+T）": "New tab (Ctrl+T)",
    "后退（Alt+←）": "Back (Alt+←)",
    "前进（Alt+→）": "Forward (Alt+→)",
    "上一级（Alt+↑）": "Up (Alt+↑)",
    "刷新（F5）": "Refresh (F5)",
    "编辑地址（Ctrl+L）": "Edit address (Ctrl+L)",
    "清除筛选（Esc）": "Clear filter (Esc)",
    "新建文件夹（Ctrl+Shift+N）": "New folder (Ctrl+Shift+N)",
    "剪切（Ctrl+X）": "Cut (Ctrl+X)",
    "复制（Ctrl+C）": "Copy (Ctrl+C)",
    "粘贴（Ctrl+V）": "Paste (Ctrl+V)",
    "重命名（F2）": "Rename (F2)",
    "移到回收站（Delete）": "Move to Recycle Bin (Delete)",
    "预览（Alt+P）": "Preview (Alt+P)",
    "关闭搜索（Esc）": "Close search (Esc)",
    "打开所在位置（Ctrl+Enter）": "Open file location (Ctrl+Enter)",
    "打开（Enter）": "Open (Enter)"
  };
  const listeners = new Set();
  let language = "zh-CN";
  let catalog = Object.create(null);
  let options = [];
  let integer = new Intl.NumberFormat(language);
  let plurals = new Intl.PluralRules(language);
  const isChinese = () => language.startsWith("zh");
  const choices = () => [["system", t("跟随系统", "Follow system")], ...options];
  const locale = () => language;
  function fillLanguageMenu(menu, preference) {
    // The stored choice can be "system". HTML and Intl need the real tag.
    menu.lang = language;
    menu.replaceChildren(...choices().map(([value, name]) => {
      const option = new Option(name, value);
      option.lang = value === "system" ? language : value;
      return option;
    }));
    menu.value = preference;
  }
  // Only look up source templates. Values (including paths and braces) are
  // inserted once, after translation, and never interpreted as markup.
  function t(zh, en, values) {
    let text = zh;
    if (language !== "zh-CN") {
      text = en;
      if (language !== "en") {
        const key = en.trim();
        const translated = catalog[key];
        if (translated) {
          text = en.slice(0, en.indexOf(key)) + translated + en.slice(en.indexOf(key) + key.length);
        }
      }
    }
    if (!values) return text;
    return text.replace(/\{(\w+)\}/g, (token, name) => Object.hasOwn(values, name)
      ? (typeof values[name] === "number" ? integer.format(values[name]) : values[name]) : token);
  }
  function quantity(n, unit = "item", display = n) {
    const singular = plurals.select(n) === "one";
    const values = { n: display };
    switch (unit) {
      case "file": return t("{n} 个文件", singular ? "{n} file" : "{n} files", values);
      case "folder": return t("{n} 个文件夹", singular ? "{n} folder" : "{n} folders", values);
      case "entry": return t("{n} 个条目", singular ? "{n} entry" : "{n} entries", values);
      case "byte": return t("{n} 字节", singular ? "{n} byte" : "{n} bytes", values);
      case "match": return t("{n} 个匹配文件", singular ? "{n} match" : "{n} matches", values);
      default: return t("{n} 项", singular ? "{n} item" : "{n} items", values);
    }
  }
  const onChange = fn => {
    listeners.add(fn);
    return () => listeners.delete(fn);
  };
  for (const element of document.querySelectorAll("body *, title")) {
    for (const key of ["title", "placeholder", "aria-label"]) {
      const zh = element.getAttribute(key);
      if (Object.hasOwn(labels, zh)) onChange(() => element.setAttribute(key, t(zh, labels[zh])));
    }
    for (const node of element.childNodes) {
      if (node.nodeType !== Node.TEXT_NODE) continue;
      const zh = node.nodeValue;
      if (Object.hasOwn(labels, zh)) onChange(() => { node.nodeValue = t(zh, labels[zh]); });
    }
  }
  function setLanguage(pack) {
    options = pack.choices;
    language = pack.tag;
    catalog = Object.assign(Object.create(null), pack.strings);
    integer = new Intl.NumberFormat(language);
    plurals = new Intl.PluralRules(language);
    document.documentElement.lang = language;
    for (const update of listeners) update();
  }
  window.FileSkiffI18n = { isChinese, locale, choices, fillLanguageMenu, t, quantity, onChange, setLanguage };
})();
