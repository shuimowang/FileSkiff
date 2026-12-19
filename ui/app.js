(() => {
  "use strict";

  const { t, quantity, choices, locale, onChange, setLanguage } = window.FileSkiffI18n;
  const desktopWarm = document.documentElement.hasAttribute("data-desktop-warm");
  const byId = id => document.getElementById(id);
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const button = (label, cls) => {
    const node = el("button", cls, label);
    node.type = "button";
    return node;
  };
  const glyph = name => {
    const span = el("span", "icon icon-" + name);
    span.setAttribute("aria-hidden", "true");
    return span;
  };
  const ROW = 30, PAGE = 128, PAGES = 32, OVERSCAN = 7, LIMIT = 20000;
  const MAX_TABS = 24;
  const viewLabels = {
    get details() { return t("详细信息", "Details"); },
    get list() { return t("列表", "List"); },
    get small() { return t("小图标", "Small icons"); },
    get medium() { return t("中图标", "Medium icons"); },
    get large() { return t("大图标", "Large icons"); },
  };
  const tileLayouts = {
    small: { width: 168, rowHeight: 30, compact: true },
    medium: { width: 112, rowHeight: 106, thumbnail: 96 },
    large: { width: 162, rowHeight: 150, thumbnail: 192 },
  };
  const mediaThumbnail = /\.(?:avif|bmp|dib|gif|heic|heif|ico|jfif|jpe?g|jxr|png|tiff?|webp|wdp|svg|dng|arw|cr[23]|nef|orf|raf|rw2|3g[2p]|asf|avi|flv|m2ts|m4v|mkv|mov|mp4|mpe?g|mpe|mts|ogv|vob|webm|wmv)$/iu;
  const searchLimit = 120;
  const dom = Object.fromEntries(["tabs", "sidebar", "workspace", "preview", "status", "statusDetail",
    "addressForm", "address", "crumbs", "filter", "searchPanel", "searchInput", "searchResults",
    "searchStatus", "toast", "menu", "dialog"].map(id => [id, byId(id)]));
  const state = { tabs: [], activeTab: "", favorites: [], locations: [], defaultPath: "",
    prefs: { language: "system", matchMode: "literal", setupPending: false, showHidden: false, showProtected: false, showExtensions: true, showTips: true, autoPlay: true, preview: false, restoreTabs: true, reduceMotion: false, sidebarHidden: false, theme: "system", viewMode: "details" } };
  const search = { kind: "search", scope: null, fixedScope: false, hasCriteria: false, covered: true, items: [], selected: new Map(), total: 0, more: false, offset: 0,
    text: "", anchor: -1, cursor: -1, selectionSerial: 0, epoch: 0, status: "", version: null, building: true };
  const iconCache = new Map(), iconMisses = new Map(), tabNodes = new Map(), waiters = new Map();
  const thumbnailCache = new Map(), thumbnailMisses = new Map();
  let thumbnailFrame = 0, thumbnailBusy = false, thumbnailBytes = 0;
  let iconFrame = 0, iconRequest = false, iconRetryTimer;
  let nextRequest = 0, nextTab = 0, saveQueued = false, previewTimer, previewEpoch = 0, toastTimer, filterTimer;
  let searchTimer, indexTimer, changeTimer, searchPending = null, watched = "", lastCaption = "";
  let gesture = null, gestureFrame = 0, suppressClick = false, driveTipTimer, driveTipTarget;

  function rpc(command, args = {}) {
    const task = new Promise((resolve, reject) => {
      const id = ++nextRequest;
      const waitsForUserOrDisk = (command === "bin" && args.action !== "list") || (command === "compare" && ["scan","sync"].includes(args.action)) ||
        command === "packages_list" || command === "packages_remove" || command === "shelf" || command === "shelf_drag" || ["update_install", "update_check", "transfer", "copy_retry", "paste", "recycle", "pick_folder", "picture_export", "archive_create", "archive_extract", "archive_list", "archive_unlock", "batch_rename_apply", "dissolve"].includes(command)
        || (command === "monitor" && args.action === "choose");
      const timer = waitsForUserOrDisk ? undefined : setTimeout(() => {
        clearTimeout(waiters.get(id)?.progressTimer);
        waiters.delete(id);
        reject(new Error(t("等待操作超时，请重试。", "The operation timed out. Please try again.")));
      }, 45000);
      // Cancelled archive listings may still have chunks in transit.
      if (command === "archive_cancel" && args.job) {
        for (const pending of waiters.values()) {
          if (pending.job === args.job) {
            pending.cancelled = true;
            pending.parts = null;
          }
        }
      }
      waiters.set(id, { resolve, reject, timer, job: args.job });
      try {
        if (!window.ipc) throw new Error(t("此窗口无法连接文件管理器。", "This window could not connect to FileSkiff."));
        window.ipc.postMessage(JSON.stringify({ id, command, args }));
      } catch (error) {
        clearTimeout(timer);
        waiters.delete(id);
        reject(error);
      }
    });
    if (command === "shelf" && ["copy", "move"].includes(args.action))
      window.FileSkiffOperations?.track("transfer", { paths: window.FileSkiffShelf?.pathNames(args.ids) || [], path: args.path, move: args.action === "move" }, task);
    if (["transfer", "paste", "recycle", "rename"].includes(command))
      window.FileSkiffOperations?.track(command, args, task);
    if ((command === "transfer" && !args.move) || command === "copy_retry" || command === "paste" ||
        (command === "shelf" && args.action === "copy")) window.FileSkiffCopy?.track(task);
    return task;
  }
  window.qingyuAppend = (id, field, chunk, asset) => {
    const request = waiters.get(id);
    if (!request || request.cancelled) return false;
    // Bound stalled transfers even for archive operations that normally
    // wait for user input. Only start this timer after the first chunk.
    clearTimeout(request.progressTimer);
    request.progressTimer = setTimeout(() => {
      if (!waiters.delete(id)) return;
      request.reject(new Error(t("等待操作超时，请重试。", "The operation timed out. Please try again.")));
    }, 15000);
    const parts = asset === undefined
      ? (request.parts ??= Object.create(null))
      : ((request.assets ??= Object.create(null))[asset] ??= Object.create(null));
    const items = parts[field] ??= [];
    if (Array.isArray(chunk)) items.push(...chunk);
    else items.push(chunk);
    return true;
  };
  window.qingyuReceive = reply => {
    const request = waiters.get(reply?.id);
    if (!request) {
      if (reply?.data?.uri) window.QingyuPreview?.release(reply.data);
      if (reply?.data?.preview?.uri) window.QingyuPreview?.release(reply.data.preview);
      return;
    }
    waiters.delete(reply.id);
    clearTimeout(request.timer);
    clearTimeout(request.progressTimer);
    if (request.assets && reply.data && !reply.error) {
      for (const [name, parts] of Object.entries(request.assets)) {
        if (!Object.hasOwn(reply.data, name)) continue;
        for (const [field, items] of Object.entries(parts)) reply.data[name][field] = items.join("");
      }
    }
    if (request.parts && reply.data && !reply.error) {
      const payload = reply.data.preview ?? reply.data;
      for (const [field, items] of Object.entries(request.parts))
        payload[field] = Array.isArray(payload[field]) ? items : items.join("");
    }
    if (reply.error) request.reject(Object.assign(new Error(reply.error), {code:reply.code}));
    else request.resolve(reply.data);
  };

  const canonical = value => String(value ?? "").replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();
  const same = (a, b) => canonical(a) === canonical(b);
  const basename = path => String(path ?? "").replace(/\\+$/, "").split(/[/\\]/).pop() || path || t("文件夹", "Folder");
  const parentOf = path => {
    const value = path.replaceAll("/", "\\").replace(/\\+$/, "");
    if (/^[a-z]:$/i.test(value) || /^\\\\[^\\]+\\[^\\]+$/.test(value)) return null;
    const index = value.lastIndexOf("\\");
    return index < 0 ? null : value.slice(0, index + (index === 2 ? 1 : 0));
  };
  let fmtInt, fmtDate, fmtSize;
  function refreshFormats() {
    fmtInt = new Intl.NumberFormat(locale());
    fmtSize = new Intl.NumberFormat(locale(), {maximumFractionDigits:1});
    fmtDate = new Intl.DateTimeFormat(locale(), { year: "numeric", month: "2-digit",
      day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  }
  refreshFormats();
  onChange(refreshFormats);
  const itemCount = count => quantity(count);
  function selectedCount(count) {
    return t("已选 {n} 项", "{n} selected", { n:count });
  }
  function formatSize(value) {
    if (value === null || value === undefined || !Number.isFinite(Number(value))) return "—";
    const units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let number = Number(value);
    let unit = 0;
    while (number >= 1024 && unit + 1 < units.length) { number /= 1024; ++unit; }
    return (unit ? fmtSize.format(number >= 100 ? Math.round(number) : number) : fmtInt.format(number)) + " " + units[unit];
  }
  function date(item) {
    const stamp = item?.modified ?? item?.modifiedUnixMs;
    return typeof stamp === "number" && stamp && Number.isFinite(stamp)
      ? fmtDate.format(new Date(stamp)) : "—";
  }
  function nameOf(item) {
    if (state.prefs.showExtensions || item.isDir || !item.name.includes(".") || item.name.lastIndexOf(".") === 0) return item.name;
    return item.name.slice(0, item.name.lastIndexOf("."));
  }
  const typeOf = item => item.isDir ? t("文件夹", "Folder") : item.extension ? t("{ext} 文件", "{ext} file", {ext: item.extension.toUpperCase()}) : t("文件", "File");
  const currentTab = () => state.tabs.find(tab => tab.id === state.activeTab);
  // Virtual views are attached to a real tab without touching its directory
  // history, selection or preview. Each tool has one instance per window.
  const pages = new Map();
  const pageFor = (tab = currentTab()) => pages.get(tab);
  const pageOfKind = kind => [...pages.values()].find(page => page.kind === kind);
  const app = document.querySelector(".app");
  let visiblePage = null;
  function syncPage() {
    for (const [tab, page] of pages) {
      if (!state.tabs.includes(tab)) {
        pages.delete(tab);
        page.dispose();
      }
    }
    const page = pageFor() || null;
    if (page === visiblePage) return;
    if (visiblePage?.panel.isConnected) {
      visiblePage.dismiss();
      visiblePage.panel.hidden = true;
    }
    visiblePage = page;
    app.classList.toggle("page-active", !!page);
    app.classList.toggle("bin-active", page?.kind === "recycleBin");
    app.classList.toggle("recent-active", page?.kind === "recent");
    app.querySelector(".body").inert = app.querySelector(".status-bar").inert = !!page;
    if (!page) return;
    window.QingyuPreview.pausePlayback();
    page.panel.hidden = false;
    if (page.started) page.resume?.();
    if (!document.querySelector("dialog:modal")) page.focus();
  }
  function showPage(kind, build) {
    const existing = pageOfKind(kind);
    if (existing) {
      if (existing.tab !== currentTab()) switchTab(existing.tab.id);
      existing.focus();
      return;
    }
    const tab = currentTab();
    if (!tab || pageFor(tab)?.mutating()) return;
    mountPage(tab, kind, build);
    api.renderLocation();
  }
  function mountPage(tab, kind, build) {
    const prior = pageFor(tab);
    const scroll = prior?.scroll || [tab.left, tab.right].filter(p => p.viewport?.isConnected)
      .map(pane => ({pane, path:pane.path, top:pane.viewport.scrollTop, left:pane.viewport.scrollLeft}));
    prior?.dispose();
    const page = {tab, kind, build, scroll, ...build(prior?.kind === kind ? prior : null)};
    pages.set(tab, page);
    page.panel.hidden = true;
    app.append(page.panel);
    syncPage();
    page.start();
    page.started = true;
  }
  function leavePage(focus = true) {
    const page = pageFor();
    if (!page) return true;
    if (page.mutating()) return false;
    pages.delete(page.tab);
    delete page.tab.binOrigin;
    page.dispose();
    syncPage();
    api.renderLocation();
    for (const saved of page.scroll) {
      const viewport = saved.pane.viewport;
      if (viewport?.isConnected && same(saved.pane.path, saved.path)) {
        viewport.scrollTop = saved.top;
        viewport.scrollLeft = saved.left;
      }
    }
    if (focus) activePane()?.viewport?.focus({preventScroll:true});
    return true;
  }
  // The shelf temporarily occupies the right slot across tabs. Keep the
  // original tab's split, active side and right pane intact for restoration.
  const shelfOpen = () => !byId("shelfDialog").hidden;
  const visibleSide = tab => shelfOpen() ? "left" : tab?.active;
  const splitVisible = tab => !!tab?.split && !shelfOpen();
  const activePane = () => currentTab()?.[visibleSide(currentTab())];
  const viewMode = () => activePane()?.viewMode ?? state.prefs.viewMode;
  const validViewMode = mode => typeof mode === "string" && Object.hasOwn(viewLabels, mode);
  const otherPane = () => splitVisible(currentTab()) ? currentTab()[currentTab().active === "left" ? "right" : "left"] : null;
  const searchOpen = () => !dom.searchPanel.hidden;
  const selection = (pane = searchOpen() ? search : activePane()) => [...(pane?.selected?.values() ?? [])];
  const editTarget = node => !!node?.closest("input, textarea, select, [contenteditable=true]");
  const floating = () => !dom.menu.hidden || !!document.querySelector("dialog:modal");
  const report = error => toast(error?.message || String(error), true);

  const systemDark = matchMedia("(prefers-color-scheme: dark)");
  function applyAppearance() {
    const dark = state.prefs.theme === "dark" || (state.prefs.theme === "system" && systemDark.matches);
    document.documentElement.classList.toggle("dark", dark);
    document.querySelector('meta[name="color-scheme"]').content = dark ? "dark" : "light";
    rpc("appearance", { dark }).catch(report);
    const theme = document.querySelector(".theme-button");
    theme.title = dark ? t("切换为浅色", "Use light theme") : t("切换为深色", "Use dark theme");
    theme.setAttribute("aria-label", theme.title);
    const hidden = state.prefs.sidebarHidden;
    byId("rail").hidden = hidden;
    const toggle = document.querySelector('[data-action="sidebar"]');
    toggle.setAttribute("aria-expanded", String(!hidden));
    toggle.title = window.FileSkiffShortcuts.title("sidebar", hidden ? t("展开侧栏", "Show sidebar") : t("收起侧栏", "Hide sidebar"));
    toggle.setAttribute("aria-label", toggle.title);
    if (!hidden) scheduleIcons();
  }
  systemDark.addEventListener("change", applyAppearance);

  function setTheme(theme) {
    state.prefs.theme = theme;
    applyAppearance();
    save();
  }
  function toggleSidebar() {
    state.prefs.sidebarHidden = !state.prefs.sidebarHidden;
    applyAppearance();
    save();
  }

  function toast(message, error = false) {
    if (!message) return;
    clearTimeout(toastTimer);
    dom.toast.hidden = false;
    dom.toast.classList.toggle("error", error);
    dom.toast.textContent = message;
    toastTimer = setTimeout(() => { dom.toast.hidden = true; }, error ? 5400 : 2600);
  }

  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
  function transition(node, transform) {
    if (state.prefs.reduceMotion || reducedMotion.matches || !node?.isConnected) return;
    node.appearance?.cancel();
    node.appearance = node.animate([{ opacity: .68, transform }, { opacity: 1, transform: "none" }],
      { duration: 145, easing: "cubic-bezier(.2,.75,.25,1)" });
  }

  function installResizeHandles(prefs) {
    for (const [key, target, min, max, direction] of [
      ["railWidth", byId("rail"), 158, 340, 1],
      ["previewWidth", dom.preview, 216, 620, -1],
      ["shelfWidth", byId("shelfDialog"), 290, 900, -1],
    ]) {
      const grip = byId(key);
      const cssKey = "--" + key;
      const resize = width => {
        const limit = key === "shelfWidth" ? (start ? Math.max(min, target.parentElement.clientWidth * .55) : max)
          : innerWidth * (direction === 1 ? .29 : .45);
        const value = Math.round(Math.min(max, limit, Math.max(min, width)));
        state.prefs[key] = value;
        grip.setAttribute("aria-valuenow", String(value));
        document.documentElement.style.setProperty(cssKey, value + "px");
      };
      grip.setAttribute("aria-valuemin", String(min));
      grip.setAttribute("aria-valuemax", String(max));
      grip.title = t("拖动调整宽度，双击恢复默认", "Drag to resize. Double-click to reset.");
      let start;
      if (Number.isFinite(prefs?.[key])) resize(prefs[key]);
      grip.addEventListener("pointerdown", event => {
        if (event.button !== 0 || !event.isPrimary) return;
        start = { x: event.clientX, width: target.getBoundingClientRect().width };
        grip.setPointerCapture(event.pointerId);
        document.body.classList.add("resizing");
      });
      grip.addEventListener("pointermove", event => {
        if (start && grip.hasPointerCapture(event.pointerId))
          resize(start.width + (event.clientX - start.x) * direction);
      });
      grip.addEventListener("lostpointercapture", () => {
        start = null;
        document.body.classList.remove("resizing");
        save();
      });
      grip.addEventListener("dblclick", () => {
        delete state.prefs[key];
        document.documentElement.style.removeProperty(cssKey);
        grip.setAttribute("aria-valuenow", String(target.offsetWidth));
        save();
      });
      grip.addEventListener("keydown", event => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        resize(target.offsetWidth + direction * (event.key === "ArrowLeft" ? -12 : 12));
        save();
      });
    }
  }

  function setupViewShortcuts() {
    byId("viewShortcuts").replaceChildren();
    const icons = { details: "details", list: "list", small: "small-icons", medium: "view", large: "large-icons" };
    for (const [mode, label] of Object.entries(viewLabels)) {
      const control = button("", "icon-button");
      control.dataset.mode = mode;
      control.title = label + t("（Ctrl+滚轮切换视图）", " (Ctrl+wheel to change view)");
      control.setAttribute("aria-label", label);
      control.append(glyph(icons[mode]));
      control.addEventListener("click", () => setViewMode(mode));
      byId("viewShortcuts").append(control);
    }
  }

  function makePane(id, value) {
    const path = typeof value === "string" ? value : value?.path;
    const sort = ["name", "modified", "type", "size"].includes(value?.sort) ? value.sort : "name";
    const viewMode = validViewMode(value?.viewMode) ? value.viewMode : state.prefs.viewMode;
    return { id, kind: "directory", path: path || state.defaultPath, parent: null, sort, viewMode,
      descending: !!value?.descending, filter: "", selected: new Map(),
      key: null, total: 0, omitted: 0, pages: new Map(), loadingPages: new Map(),
      history: [path || state.defaultPath], historyAt: 0, visits: new Map(), cursor: -1, anchor: -1,
      epoch: 0, revision: 0, selectionSerial: 0, io: null, error: "", loading: false, milliseconds: 0,
      frame: 0, signature: "", layout: null, viewport: null };
  }
  function tabObject(path, saved) {
    const id = "tab" + ++nextTab;
    const left = makePane(id + "l", saved?.left || path);
    const right = makePane(id + "r", saved?.right || path);
    const split = !!saved?.split;
    return { id, left, right, path: left.path, split, active: split && saved.active === "right" ? "right" : "left" };
  }
  function addTab(path = activePane()?.path || state.defaultPath, revealed) {
    if (!path) return;
    if (state.tabs.length >= MAX_TABS) {
      toast(t("已达到 {n} 个标签页。", "Limit of {n} tabs reached.", {n: MAX_TABS}), true);
      return;
    }
    const tab = tabObject(path);
    if (revealed) tab.left.revealed = [revealed];
    state.tabs.push(tab);
    switchTab(tab.id);
    tab.left.loadTask?.then(ok => {
      if (ok) window.FileSkiffRecent.record(tab.left.path, true);
    });
    return tab;
  }
  const recentlyClosed = [];
  function tabSnapshot(tab) {
    const side = pane => ({ path: pane.path, sort: pane.sort, descending: pane.descending, viewMode: pane.viewMode });
    return { left: side(tab.left), right: side(tab.right), active: tab.active, split: tab.split };
  }
  // Closed tabs keep only bounded navigation data for the current window.
  // Never retain a detached DOM tree, page cache or a reference to its pane.
  function closedPane(pane) {
    rememberVisit(pane);
    const start = Math.max(0, Math.min(pane.historyAt - 64, pane.history.length - 128));
    const history = pane.history.slice(start, start + 128);
    const visits = new Map();
    for (const [index, value] of pane.visits) {
      if (index >= start && index < start + history.length) visits.set(index - start, value);
    }
    return { history, historyAt: pane.historyAt - start, visits };
  }
  function reopenTab() {
    if (!recentlyClosed.length) return toast(t("当前没有可恢复的标签页", "No recently closed tabs"));
    if (state.tabs.length >= MAX_TABS) return toast(t("已达到标签页上限", "Tab limit reached"));
    const { tab, index, left, right } = recentlyClosed.pop();
    const restored = tabObject(tab.left.path, tab);
    Object.assign(restored.left, left);
    Object.assign(restored.right, right);
    state.tabs.splice(index, 0, restored);
    switchTab(restored.id);
  }
  function cycleTab(delta) {
    const i = state.tabs.indexOf(currentTab());
    switchTab(state.tabs[(i + delta + state.tabs.length) % state.tabs.length].id);
  }
  function closeTab(id = state.activeTab) {
    if (state.tabs.length === 1 && pageFor()) return pageFor().goBack();
    const index = state.tabs.findIndex(tab => tab.id === id);
    if (index < 0) return;
    if (state.tabs.length === 1) { toast(t("请保留至少一个标签页。", "Keep at least one tab open.")); return; }
    const [gone] = state.tabs.splice(index, 1);
    recentlyClosed.push({ tab: tabSnapshot(gone), index, left: closedPane(gone.left), right: closedPane(gone.right) });
    if (recentlyClosed.length > MAX_TABS) recentlyClosed.shift();
    for (const pane of [gone.left, gone.right]) {
      ++pane.epoch;
      cancelAnimationFrame(pane.frame);
      if (pane.viewport) resizeObserver.unobserve(pane.viewport);
    }
    if (state.activeTab === id) switchTab(state.tabs[Math.min(index, state.tabs.length - 1)].id);
    else { renderTabs(); save(); }
  }
  function switchTab(id) {
    const tab = state.tabs.find(item => item.id === id);
    if (!tab) return;
    const changed = state.activeTab && state.activeTab !== id;
    state.activeTab = id;
    syncPage();
    renderPanes();
    // The initial directory reply builds the tabs and sidebar. Do not
    // lay out the empty variants first while this HWND is still hidden.
    if (desktopWarm && !sessionReady && !changed && activePane()?.loading) return;
    if (changed) {
      focusDirectory(activePane());
      transition(dom.workspace, "translateY(3px)");
    }
    renderTabs();
    renderSidebar();
    renderChrome();
    paintPreview();
    syncWatch();
    save();
  }
  dom.tabs.addEventListener("wheel", event => {
    if (!event.deltaY || event.ctrlKey || dom.tabs.scrollWidth <= dom.tabs.clientWidth) return;
    dom.tabs.scrollLeft += event.deltaY;
    event.preventDefault();
  }, { passive: false });

  function allowReorder(node, tab) {
    let startX = null;
    node.addEventListener("pointerdown", event => {
      if (event.button !== 0 || !event.isPrimary || event.target.closest("button")) return;
      startX = event.clientX;
      node.setPointerCapture(event.pointerId);
    });
    node.addEventListener("pointermove", event => {
      if (startX === null || !node.hasPointerCapture(event.pointerId)) return;
      if (!node.classList.contains("reordering") && Math.abs(event.clientX - startX) < 6) return;
      node.classList.add("reordering");
      const bounds = dom.tabs.getBoundingClientRect();
      if (event.clientX < bounds.left + 14) dom.tabs.scrollLeft -= 16;
      if (event.clientX > bounds.right - 14) dom.tabs.scrollLeft += 16;
      const nodes = [...dom.tabs.children];
      const current = nodes.indexOf(node);
      const next = nodes.findIndex((other, i) => {
        if (other === node) return false;
        const r = other.getBoundingClientRect();
        return i < current ? event.clientX < r.left + r.width / 2 :
          i === current + 1 && event.clientX > r.left + r.width / 2;
      });
      if (next < 0) return;
      // Move the neighbouring nodes to keep pointer capture on the dragged tab.
      if (next > current) dom.tabs.insertBefore(nodes[next], node);
      else for (const sibling of nodes.slice(next, current).reverse()) dom.tabs.insertBefore(sibling, node.nextSibling);
      state.tabs.splice(current, 1);
      state.tabs.splice(next, 0, tab);
    });
    node.addEventListener("lostpointercapture", () => {
      startX = null;
      if (!node.classList.contains("reordering")) return;
      node.classList.remove("reordering");
      queueContext();
      save();
    });
  }

  function renderTabs() {
    syncPage();
    queueContext();
    for (const [id, node] of tabNodes)
      if (!state.tabs.some(tab => tab.id === id)) { node.remove(); tabNodes.delete(id); }
    for (const tab of state.tabs) {
      let node = tabNodes.get(tab.id);
      if (!node) {
        node = el("div", "tab");
        node.setAttribute("role", "tab");
        const text = el("span", "tab-name");
        const close = button("", "tab-close");
        close.title = t("关闭标签页", "Close tab");
        close.setAttribute("aria-label", t("关闭标签页", "Close tab"));
        close.append(glyph("close"));
        close.addEventListener("click", event => { event.stopPropagation(); closeTab(tab.id); });
        node.append(glyph("folder"), text, close);
        allowReorder(node, tab);
        node.addEventListener("contextmenu", event => api.tabContext(event, tab));
        node.addEventListener("click", () => {
          if (tab.id !== state.activeTab) switchTab(tab.id);
          if (pageFor(tab)) pageFor(tab).focus();
          else activePane().viewport.focus({ preventScroll: true });
        });
        node.addEventListener("auxclick", event => { if (event.button === 1) closeTab(tab.id); });
        node.addEventListener("keydown", event => {
          if ((event.key === "Enter" || event.key === " ") && event.target === node) { event.preventDefault(); switchTab(tab.id); }
        });
        dom.tabs.insertBefore(node, dom.tabs.children[state.tabs.indexOf(tab)] || null);
        tabNodes.set(tab.id, node);
      }
      tab.path = tab[visibleSide(tab)].path;
      const page = pageFor(tab), title = page?.title || tab.path;
      if (node.title !== title) {
        node.firstElementChild.replaceWith(page ? glyph(page.glyph) : fileIcon({ path: tab.path, isDir: true }, "tab-icon", true));
        node.title = title;
        node.querySelector(".tab-name").textContent = page ? title : basename(tab.path);
        scheduleIcons();
      }
      node.querySelector(".tab-close").hidden = state.tabs.length === 1;
      node.setAttribute("aria-selected", String(tab.id === state.activeTab));
      node.tabIndex = tab.id === state.activeTab ? 0 : -1;
    }
    tabNodes.get(state.activeTab)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }
  function activate(pane) {
    const tab = currentTab();
    if (!pane || !tab || pane.kind !== "directory") return;
    if (shelfOpen()) return;
    const side = pane === tab.right && tab.split ? "right" : "left";
    if (tab.active === side) return;
    tab.active = side;
    for (const item of [tab.left, tab.right]) item.layout?.classList.toggle("active", item === pane);
    renderTabs();
    renderSidebar();
    renderChrome();
    paintPreview();
    save();
  }
  function toggleSplit() {
    const tab = currentTab();
    if (!tab) return;
    if (shelfOpen()) {
      window.FileSkiffShelf.close();
      if (tab.split) return;
    }
    const old = activePane();
    tab.split = !tab.split;
    if (!tab.split) {
      if (old === tab.right) [tab.left, tab.right] = [tab.right, tab.left];
      tab.active = "left";
    } else if (tab.right.key === null && !tab.right.io) {
      tab.right.path = old.path;
      tab.right.history = [old.path];
      tab.right.historyAt = 0;
      tab.right.visits.clear();
      tab.right.viewMode = old.viewMode;
    }
    switchTab(tab.id);
    if (tab.split) transition(tab.right.layout, "translateX(6px)");
  }

  function pathParts(path) {
    const groups = [];
    const normal = String(path ?? "").replaceAll("/", "\\");
    const drive = normal.match(/^[a-z]:\\/i), share = normal.match(/^\\\\[^\\]+\\[^\\]+\\?/);
    const prefix = share?.[0] || drive?.[0] || "";
    let root = prefix;
    if (prefix) groups.push({ name: prefix.replace(/\\$/, ""), path: prefix });
    for (const name of normal.slice(prefix.length).split("\\").filter(Boolean)) {
      root += (root && !root.endsWith("\\") ? "\\" : "") + name;
      groups.push({ name, path: root });
    }
    return groups;
  }
  let breadcrumb;
  function fitBreadcrumb() {
    const bar = dom.crumbs;
    const width = Math.floor(bar.getBoundingClientRect().width);
    // The address editor temporarily hides the trail. Measure once it is visible.
    if (!width || !breadcrumb || breadcrumb.width === width) return;
    const { entries, more, parents } = breadcrumb;
    breadcrumb.width = width;
    if (!breadcrumb.sizes) {
      const measure = node => node.getBoundingClientRect().width;
      const arrow = measure(entries[0].menu);
      breadcrumb.sizes = {
        arrow, overflow: measure(more) + arrow,
        segments: entries.map(entry => measure(entry.crumb) + arrow)
      };
    }
    const { arrow, overflow, segments } = breadcrumb.sizes;
    // Keep the current folder and an editable gap. Collapse only whole ancestors,
    // retaining the arrow before the first visible folder for sibling navigation.
    const available = Math.max(0, width - 20);
    const last = entries.length - 1;
    let first = segments.reduce((sum, n) => sum + n, 0) <= available ? 0 : last;
    let used = segments[last];
    while (first && used + segments[first - 1] + (first > 1 ? overflow : 0) <= available)
      used += segments[--first];
    const keepRoot = first > 1 && used + overflow + segments[0] <= available;
    const start = keepRoot ? 1 : 0;
    const leaf = entries[last].crumb;
    leaf.style.maxWidth = Math.max(0, Math.min(240, available - arrow - (first ? overflow : 0))) + "px";
    if (first === breadcrumb.first && start === breadcrumb.start) return;
    breadcrumb.first = first;
    breadcrumb.start = start;
    more.hidden = !first;
    entries.forEach(({ crumb, menu }, index) => {
      crumb.hidden = index >= start && index < first;
      menu.hidden = index >= start && index < first - 1;
    });
    if (first) {
      if (keepRoot) entries[0].menu.after(more);
      else bar.prepend(more);
      const placeholder = new Option("…", "");
      placeholder.disabled = true;
      parents.replaceChildren(placeholder, ...entries.slice(start, first).map(({ part }) =>
        new Option(part.path, part.path)));
      parents.selectedIndex = 0;
      more.title = entries[first - 1].part.path;
    }
  }
  new ResizeObserver(fitBreadcrumb).observe(dom.crumbs);
  let chromePane;
  function renderChrome() {
    const pane = activePane();
    if (!pane) return;
    // The shared inputs belong to a single pane, including during Ctrl+Tab.
    const changed = chromePane !== pane.id;
    if (changed) clearTimeout(filterTimer);
    chromePane = pane.id;
    if (changed || document.activeElement !== dom.address) dom.address.value = pane.path;
    if (changed || document.activeElement !== dom.filter) dom.filter.value = pane.filter;
    const copy = dom.addressForm.querySelector(".copy-address");
    copy.disabled = !pane.key;
    const fragments = document.createDocumentFragment();
    const parts = pathParts(pane.path);
    const more = el("label", "crumb-overflow");
    const parents = el("select");
    parents.setAttribute("aria-label", t("当前路径", "Current path") + " · " + pane.path);
    parents.addEventListener("change", () => {
      const path = parents.value;
      parents.selectedIndex = 0;
      if (path) navigate(path, pane);
    });
    more.append(parents);
    if (parts.length) fragments.append(more);
    const entries = parts.map((part, index) => {
      const crumb = button(part.name, index + 1 === parts.length ? "last-crumb" : "");
      crumb.title = part.path;
      crumb.addEventListener("click", () => navigate(part.path, pane));
      const menu = button("", "crumb-divider");
      menu.title = t("切换子文件夹", "Choose a subfolder") + " · " + part.name;
      menu.setAttribute("aria-label", menu.title);
      menu.setAttribute("aria-haspopup", "menu");
      menu.setAttribute("aria-expanded", "false");
      menu.addEventListener("click", event => {
        event.stopPropagation();
        api.openCrumbMenu(menu, part.path, parts[index + 1]?.path);
      });
      fragments.append(crumb, menu);
      return { part, crumb, menu };
    });
    breadcrumb = entries.length ? { entries, parents, more } : null;
    dom.crumbs.replaceChildren(fragments);
    fitBreadcrumb();
    for (const name of ["back", "forward", "up"]) {
      const control = document.querySelector('[data-action="' + name + '"]');
      if (control) control.disabled = name === "back" ? pane.historyAt <= 0
        : name === "forward" ? pane.historyAt >= pane.history.length - 1 : !(pane.parent || parentOf(pane.path));
    }
    window.FileSkiffCompare?.update();
    window.FileSkiffShelf?.syncFolder();
    for (const [name, checked] of [["split", splitVisible(currentTab())], ["preview", !shelfOpen() && state.prefs.preview]]) {
      document.querySelector('[data-action="' + name + '"]')?.setAttribute("aria-pressed", String(!!checked));
    }
    for (const control of byId("viewShortcuts").children)
      control.setAttribute("aria-pressed", String(pane.viewMode === control.dataset.mode));
    const currentSort = headerColumns().find(([key]) => key === pane.sort);
    byId("sortButton").title = t("排序 · ", "Sort · ") + currentSort[1] + (pane.descending ? t("降序", " descending") : t("升序", " ascending"));
    const viewButton = document.querySelector('[data-action="view"]');
    if (viewButton) viewButton.title = t("视图 · ", "View · ") + viewLabels[pane.viewMode];
    const caption = api.picker?.title || pageFor()?.title || basename(pane.path);
    if (caption !== lastCaption) { lastCaption = caption; rpc("caption", { text: caption }).catch(() => {}); }
    updateStatus();
  }

  function placeName(place) {
    switch (place.kind) {
      case "desktop": return t("桌面", "Desktop");
      case "downloads": return t("下载", "Downloads");
      case "documents": return t("文档", "Documents");
      case "pictures": return t("图片", "Pictures");
      case "home": return t("用户目录", "Home");
      case "drive":
      case "systemDrive": return t("磁盘", "Disk") + " (" + place.path.slice(0, 2) + ")";
      default: return place.name;
    }
  }
  function placeIcon(place) {
    return fileIcon({ path: place.path, isDir: true }, "place-icon", true);
  }
  function isPinned(path) {
    return state.favorites.some(place => same(place.path, path));
  }
  // These are Windows known folders, independent of the user's ordered pins.
  const quickPlaces = [
    ["desktop", "M4 3h16a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z", "M12 18v3.5M8 21.5h8"],
    ["downloads", "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0Z", "M12 6.5V17m-4.5-4.5L12 17l4.5-4.5"],
    ["documents", "M5 2h9l5 5v15H5Z", "M14 2v5h5M8 12h8M8 16h8"]
  ];
  const quickTools = [
    ["recent", "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0Z", "M12 6.5V12l4 2.5"],
    ["shelf", "M2 14l3.5-9h13l3.5 9v5a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1Z", "M2 14h6l1.5 3h5l1.5-3h6M9 9h6"],
    ["recycle", "M5 6h14l-1 14a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 20Z", "M3 6h18M9 6V2.5h6V6M10 10v7m4-7v7"]
  ];
  function locationButton(place, pane, cls) {
    const row = button("", cls);
    row.dataset.path = place.path;
    row.title = place.path;
    row.setAttribute("aria-current", String(!pageFor() && same(place.path, pane?.path)));
    row.addEventListener("click", () => navigate(place.path));
    row.addEventListener("auxclick", e => { if (e.button === 1) addTab(place.path); });
    row.addEventListener("contextmenu", e => {
      e.preventDefault();
      api.placeContext?.(e, place);
    });
    return row;
  }
  function renderQuickPlaces(content, pane) {
    const group = el("div", "quick-places");
    const ns = "http://www.w3.org/2000/svg";
    function append(item, [kind, outline, detail], label, hint) {
      item.dataset.kind = kind;
      item.title = hint;
      item.setAttribute("aria-label", label);
      const svg = document.createElementNS(ns, "svg");
      svg.setAttribute("viewBox", "0 0 24 24");
      svg.setAttribute("aria-hidden", "true");
      for (const d of [outline, detail]) {
        const shape = document.createElementNS(ns, "path");
        shape.setAttribute("d", d);
        svg.append(shape);
      }
      item.append(svg, el("span", "quick-place-label", label));
      group.append(item);
    }
    for (const spec of quickPlaces) {
      const place = state.locations.find(p => p.kind === spec[0] && p.path);
      if (!place) continue;
      const label = placeName(place);
      append(locationButton(place, pane, "quick-place"), spec, label, label + "\n" + place.path);
    }
    const commands = {
      recent: [t("最近", "Recent"), t("最近访问", "Recent items"), () => window.FileSkiffRecent.show()],
      shelf: [t("暂存", "Shelf"), t("暂存清单", "File shelf"), () => window.FileSkiffShelf.show()],
      recycle: [t("回收站", "Bin"), t("打开回收站", "Open Recycle Bin"), () => window.FileSkiffBin.show()]
    };
    for (const spec of quickTools) {
      const kind = spec[0], [label, hint, run] = commands[kind];
      const item = button("", "quick-place");
      append(item, spec, label, hint);
      if (kind !== "shelf") item.setAttribute("aria-current", String(pageFor()?.kind === (kind === "recent" ? "recent" : "recycleBin")));
      if (kind === "shelf") window.FileSkiffShelf?.updateQuickButton(item);
      item.addEventListener("click", () => run());
    }
    content.append(group);
  }

  function renderSidebar() {
    const content = document.createDocumentFragment(), pane = activePane();
    const drives = state.locations.filter(place => ["drive", "systemDrive"].includes(place.kind));
    const previousScroll = dom.sidebar.scrollTop;
    const pinned = isPinned(pane?.path);
    const label = pinned ? t("从常用位置移除当前文件夹", "Remove this folder from favorites") : t("将当前文件夹添加到常用位置", "Add this folder to favorites");
    const star = dom.addressForm.querySelector(".favorite-address");
    star.disabled = !pane?.key;
    star.setAttribute("aria-pressed", String(pinned));
    star.setAttribute("aria-label", label);
    star.title = window.FileSkiffShortcuts.title("pin", label);
    for (const [title, places, isFavorites] of [[t("常用位置", "Favorites"), state.favorites, true], [t("驱动器", "Drives"), drives, false]]) {
      const heading = el("h2", "sidebar-heading", title);
      if (!isFavorites && places.some(place => place.fixed)) {
        const free = el("span", "drive-label", t("可用空间", "Free space"));
        heading.append(free);
      }
      content.append(heading);
      if (isFavorites) renderQuickPlaces(content, pane);
      for (const place of places) {
        const row = locationButton(place, pane, "place-row");
        const name = el("span", "place-name", placeName(place));
        if (!isFavorites) {
          // The letter, unlike the generic drive label, must always stay visible.
          name.classList.add("drive-name");
          name.replaceChildren(el("span", "drive-kind", t("磁盘", "Disk")),
            el("span", "drive-letter", place.path.slice(0, 2)));
        }
        row.append(placeIcon(place));
        if (isFavorites) {
          row.dataset.favorite = "true";
          row.append(name);
        } else {
          const info = el("span", "drive-info");
          info.append(name, el("span", "place-space"));
          row.append(info);
          // Don't wake removable or network drives on startup. A successful
          // hover measurement can be reused until its cached value expires.
          if (place.fixed || spaceCache.get(place.path)?.until > Date.now())
            readDriveSpace(place).then(space => paintDriveSpace(row, space));
          row.addEventListener("mouseenter", () => scheduleSpace(row, place));
          row.addEventListener("focus", () => scheduleSpace(row, place));
          row.addEventListener("mouseleave", () => closeSpace(row));
          row.addEventListener("blur", () => closeSpace(row));
        }
        content.append(row);
      }
    }
    closeSpace();
    dom.sidebar.replaceChildren(content);
    dom.sidebar.scrollTop = previousScroll;
    scheduleIcons();
  }
  const spaceCache = new Map();
  const pendingSpace = new Map();
  function paintDriveSpace(row, space) {
    if (!row.isConnected) return;
    const label = row.querySelector(".place-space");
    if (!(space?.total > 0)) {
      label.textContent = "";
      label.removeAttribute("aria-label");
      row.style.removeProperty("--drive-used");
      row.classList.remove("low-space");
      return;
    }
    const free = space.available / space.total;
    const used = Math.max(0, Math.min(100, Math.round((1 - free) * 100)));
    label.textContent = formatSize(space.available);
    label.setAttribute("aria-label", t("可用 ", "Free: ") + label.textContent + " · " + t("已用空间", "Used space") + " " + used + "%");
    row.classList.toggle("low-space", free < .1);
    row.style.setProperty("--drive-used", used + "%");
    return used;
  }
  async function readDriveSpace(place) {
    const cached = spaceCache.get(place.path);
    if (cached && cached.until > Date.now()) return cached.data;
    if (pendingSpace.has(place.path)) return pendingSpace.get(place.path);
    const request = rpc("drive_space", { path: place.path }).catch(() => null).then(data => {
      spaceCache.set(place.path, { data, until: Date.now() + (data ? 15000 : 4000) });
      pendingSpace.delete(place.path);
      return data;
    });
    pendingSpace.set(place.path, request);
    return request;
  }
  const driveTip = el("div", "qingyu-drive-tip");
  driveTip.setAttribute("role", "tooltip");
  driveTip.id = "driveCapacity";
  driveTip.hidden = true;
  document.body.append(driveTip);
  function closeSpace(row) {
    if (row && driveTipTarget !== row) return;
    clearTimeout(driveTipTimer);
    driveTipTarget?.removeAttribute("aria-describedby");
    driveTipTarget = null;
    driveTip.hidden = true;
  }
  function scheduleSpace(row, place) {
    closeSpace();
    driveTipTarget = row;
    driveTipTimer = setTimeout(() => showSpace(row, place), 390);
  }
  async function showSpace(row, place) {
    if (driveTipTarget !== row || !row.isConnected || gesture?.started || floating()) return;
    const value = await readDriveSpace(place);
    if (driveTipTarget !== row || !row.isConnected || gesture?.started || floating()) return;
    driveTip.replaceChildren(el("strong", "", placeName(place)));
    const percent = paintDriveSpace(row, value);
    if (percent !== undefined) {
      const meter = el("div", "qingyu-drive-track");
      const fill = el("div");
      fill.style.width = percent + "%";
      if (row.classList.contains("low-space")) fill.style.background = "var(--danger)";
      meter.setAttribute("role", "meter");
      meter.setAttribute("aria-label", t("已用空间", "Used space"));
      meter.setAttribute("aria-valuenow", String(percent));
      meter.append(fill);
      driveTip.append(meter, el("span", "", formatSize(value.available) + t(" 可用，共 ", " free of ") + formatSize(value.total)));
    } else driveTip.append(el("span", "", t("容量暂不可用", "Space information unavailable")));
    const location = row.getBoundingClientRect();
    driveTip.hidden = false;
    Object.assign(driveTip.style, {
      left: Math.max(8, Math.min(location.right + 7, innerWidth - driveTip.offsetWidth - 8)) + "px",
      top: Math.max(8, Math.min(location.top, innerHeight - driveTip.offsetHeight - 8)) + "px",
    });
    row.setAttribute("aria-describedby", driveTip.id);
  }
  dom.sidebar.addEventListener("scroll", () => closeSpace(), { passive: true });

  function shellImage(uri, className) {
    const img = el("img", className);
    img.src = uri;
    img.alt = "";
    img.draggable = false;
    img.width = img.height = 17;
    return img;
  }

  function fileIcon(item, className = "file-icon", exact = false, tile = false) {
    let key = item.path;
    if (tile) {
      const extension = (item.extension || "").toLowerCase();
      const specific = exact || item.isDir || ["exe", "lnk", "ico", "url"].includes(extension);
      key = specific ? "tile:" + item.path : "tile-ext:" + extension;
    }
    const uri = iconCache.get(key);
    if (uri) return shellImage(uri, className);
    const icon = glyph(item.isDir ? "folder" : "preview");
    icon.classList.add(className);
    if (item.isDir && !exact) icon.style.color = "#bd8619";
    if (item.path) {
      icon.dataset.shellIcon = item.path;
      if (tile) icon.dataset.tileKey = key;
      icon.dataset.iconClass = className;
      icon.dataset.iconFolder = String(!!item.isDir);
      icon.dataset.iconExact = String(exact);
    }
    return icon;
  }

  const thumbnailTargets = new WeakMap();
  function tileVisual(item, size) {
    const visual = el("span", "file-tile-visual");
    if (!item.isDir && mediaThumbnail.test(item.name)) {
      const modified = item.modified ?? item.modifiedUnixMs ?? null;
      const key = JSON.stringify([item.path, size, modified, item.size]);
      const uri = thumbnailCache.get(key);
      if (uri) {
        showThumbnail(visual, uri);
        return visual;
      }
      thumbnailTargets.set(visual, { key, path: item.path, size, modified });
      visual.dataset.thumbnail = "";
    }
    visual.append(fileIcon(item, "file-icon", false, !thumbnailTargets.has(visual)));
    return visual;
  }

  function showThumbnail(visual, uri) {
    const thumbnail = el("img", "file-thumbnail");
    thumbnail.src = uri;
    thumbnail.alt = "";
    thumbnail.draggable = false;
    visual.replaceChildren(thumbnail);
    thumbnailTargets.delete(visual);
    delete visual.dataset.thumbnail;
  }

  function scheduleThumbnails() {
    if (thumbnailBusy || thumbnailFrame || searchOpen()) return;
    thumbnailFrame = requestAnimationFrame(loadThumbnails);
  }

  async function loadThumbnails() {
    thumbnailFrame = 0;
    if (searchOpen()) return;
    const waiting = new Map();
    const now = Date.now();
    let size;
    for (const visual of dom.workspace.querySelectorAll("[data-thumbnail]")) {
      const target = thumbnailTargets.get(visual);
      if (!target) continue;
      const uri = thumbnailCache.get(target.key);
      if (uri) {
        showThumbnail(visual, uri);
        continue;
      }
      if (waiting.size >= 6 || (size && target.size !== size) || thumbnailMisses.get(target.key) > now) continue;
      size = target.size;
      waiting.set(target.path, target);
    }
    if (!waiting.size) return;
    thumbnailBusy = true;
    try {
      const entries = [...waiting.values()].map(({path, modified}) => ({path, modified}));
      const result = await rpc("thumbnails", { entries, size }).catch(() => null);
      for (const [path, target] of waiting) {
        const uri = result?.[path];
        if (typeof uri === "string" && uri.startsWith("data:image/")) {
          thumbnailCache.set(target.key, uri);
          thumbnailBytes += uri.length;
          thumbnailMisses.delete(target.key);
        } else {
          thumbnailMisses.set(target.key, Date.now() + 12000);
        }
      }
      while (thumbnailBytes > 12 * 1024 * 1024 || thumbnailCache.size > 256) {
        const [key, uri] = thumbnailCache.entries().next().value;
        thumbnailBytes -= uri.length;
        thumbnailCache.delete(key);
      }
      while (thumbnailMisses.size > 512) thumbnailMisses.delete(thumbnailMisses.keys().next().value);
    } finally {
      thumbnailBusy = false;
      scheduleThumbnails();
    }
  }

  function scheduleIcons() {
    if (iconRequest || iconFrame) return;
    clearTimeout(iconRetryTimer);
    iconFrame = requestAnimationFrame(loadVisibleIcons);
  }

  async function loadVisibleIcons() {
    iconFrame = 0;
    const waiting = new Map();
    const mounted = new Set();
    const now = Date.now();
    let nextRetry = Infinity, tile;
    // Resolve the mounted placeholders, so a reply reaches whichever pane now
    // shows the file and cannot be lost when a virtual row is replaced.
    for (const node of document.querySelectorAll("[data-shell-icon]")) {
      if (node.closest("[hidden]")) continue;
      const path = node.dataset.shellIcon;
      const key = node.dataset.tileKey || path;
      mounted.add(key);
      const uri = iconCache.get(key);
      if (uri) {
        node.replaceWith(shellImage(uri, node.dataset.iconClass));
        continue;
      }
      const miss = iconMisses.get(key);
      if (miss && miss.until > now) {
        if (miss.retry) nextRetry = Math.min(nextRetry, miss.until);
        continue;
      }
      const wantsTile = !!node.dataset.tileKey;
      tile ??= wantsTile;
      if (tile !== wantsTile || waiting.size >= (tile ? 12 : 40)) continue;
      const exact = node.dataset.iconExact === "true";
      if (exact || !waiting.has(key)) waiting.set(key, { path, isDir: node.dataset.iconFolder === "true", exact });
    }
    for (const path of iconMisses.keys()) {
      if (!mounted.has(path)) iconMisses.delete(path);
    }
    if (!waiting.size) {
      if (Number.isFinite(nextRetry)) iconRetryTimer = setTimeout(scheduleIcons, Math.max(0, nextRetry - Date.now()));
      return;
    }
    iconRequest = true;
    try {
      const result = await rpc("icons", { entries: [...waiting.values()], tile }).catch(() => null);
      for (const [key, { path }] of waiting) {
        const uri = result?.[path];
        if (typeof uri === "string" && uri.startsWith("data:image/")) {
          iconCache.set(key, uri);
          iconMisses.delete(key);
        } else {
          const retry = !iconMisses.has(key);
          iconMisses.set(key, { until: Date.now() + (retry ? 280 : 12000), retry });
        }
      }
      while (iconCache.size > 1600) iconCache.delete(iconCache.keys().next().value);
    } finally {
      iconRequest = false;
      scheduleIcons();
    }
  }
  function headerColumns() {
    return [["name", t("名称", "Name")], ["modified", t("修改时间", "Modified")],
      ["type", t("类型", "Type")], ["size", t("大小", "Size")]];
  }
  const resizeObserver = new ResizeObserver(entries => {
    for (const { target } of entries) {
      const pane = currentTab()?.left?.viewport === target ? currentTab().left
        : currentTab()?.right?.viewport === target ? currentTab().right : null;
      if (pane) queueRows(pane);
    }
  });

  function paneGeometry(pane) {
    if (pane.viewMode === "list") {
      const rowHeight = 26, width = Math.min(224, pane.viewport?.clientWidth || 224);
      const perLine = Math.max(1, Math.floor((pane.viewport?.clientHeight || rowHeight) / rowHeight));
      return { width, rowHeight, perLine, lineSize: width, horizontal: true, compact: true, overscan: 1 };
    }
    const tiles = tileLayouts[pane.viewMode];
    if (!tiles) return { perLine: 1, lineSize: ROW, rowHeight: ROW, width: 0, overscan: OVERSCAN };
    const viewportWidth = pane.viewport?.clientWidth || tiles.width;
    return { ...tiles, width: Math.min(tiles.width, viewportWidth),
      perLine: Math.max(1, Math.floor(viewportWidth / tiles.width)), lineSize: tiles.rowHeight, overscan: 1 };
  }

  function setExtent(pane, geometry) {
    const lines = Math.ceil(pane.total / geometry.perLine);
    const length = lines * geometry.lineSize;
    const { floor } = pane.ui;
    if (geometry.horizontal) {
      floor.style.width = length + "px";
      floor.style.height = Math.min(pane.total, geometry.perLine) * geometry.rowHeight + "px";
    } else {
      floor.style.width = "";
      floor.style.height = length + "px";
    }
    return length;
  }

  function setViewMode(mode) {
    const pane = activePane();
    if (!pane || !validViewMode(mode)) return;
    if (pane.viewMode === mode) {
      pane.viewport.focus({ preventScroll: true });
      return;
    }
    const old = pane.renderedGeometry || paneGeometry(pane);
    const offset = old.horizontal ? pane.viewport.scrollLeft : pane.viewport.scrollTop;
    const first = Math.floor(offset / old.lineSize) * old.perLine;
    pane.viewMode = state.prefs.viewMode = mode;
    pane.layout.dataset.viewMode = mode;
    const hasCursor = pane.cursor >= first && pane.cursor < first + old.perLine *
      Math.ceil((old.horizontal ? pane.viewport.clientWidth : pane.viewport.clientHeight) / old.lineSize);
    // Keep the leading visible line whenever it still contains the selection.
    // If a larger layout would push a single selection offscreen, reveal it.
    const next = paneGeometry(pane);
    const span = next.horizontal ? pane.viewport.clientWidth : pane.viewport.clientHeight;
    const lines = Math.max(1, Math.floor(span / next.lineSize));
    const start = Math.floor(first / next.perLine) * next.perLine;
    const beyond = pane.cursor >= start + lines * next.perLine;
    const anchor = hasCursor && pane.selected.size === 1 && beyond
      ? Math.max(0, pane.cursor - (lines - 1) * next.perLine) : first;
    renderRows(pane, anchor);
    transition(pane.viewport, "translateY(2px)");
    renderChrome();
    pane.viewport.focus({ preventScroll: true });
    save();
  }

  function sortBy(pane, key) {
    if (pane.loading || !headerColumns().some(([name]) => name === key)) return;
    activate(pane);
    pane.descending = pane.sort === key ? !pane.descending : false;
    pane.sort = key;
    browse(pane, pane.path, { retain: true, reset: true });
    save();
  }

  function paneView(pane) {
    if (pane.layout) return pane.layout;
    const frame = el("section", "pane");
    frame.dataset.pane = pane.id;
    frame.dataset.viewMode = pane.viewMode;
    const title = button("", "pane-heading");
    title.addEventListener("click", () => {
      activate(pane);
      pane.viewport.focus({ preventScroll: true });
    });
    const head = el("div", "head-row");
    head.setAttribute("role", "row");
    for (const [key, label] of headerColumns()) {
      const column = button(label);
      column.dataset.column = key;
      column.setAttribute("role", "columnheader");
      column.addEventListener("click", () => sortBy(pane, key));
      head.append(column);
    }
    const viewport = el("div", "viewport");
    viewport.tabIndex = 0;
    viewport.setAttribute("role", "grid");
    viewport.setAttribute("aria-label", t("文件列表", "File list"));
    viewport.setAttribute("aria-multiselectable", "true");
    const floor = el("div", "row-spacer");
    floor.setAttribute("aria-hidden", "true");
    const rows = el("div", "rows");
    const empty = el("div", "pane-message");
    viewport.append(floor, rows, empty);
    frame.append(title, head, viewport);
    viewport.addEventListener("scroll", () => queueRows(pane), { passive: true });
    viewport.addEventListener("wheel", event => {
      if (event.ctrlKey && event.deltaY) {
        event.preventDefault();
        activate(pane);
        const modes = Object.keys(viewLabels);
        const index = modes.indexOf(pane.viewMode) - Math.sign(event.deltaY);
        if (modes[index]) setViewMode(modes[index]);
        return;
      }
      if (pane.viewMode !== "list" || event.shiftKey || event.deltaX || !event.deltaY
        || viewport.scrollWidth <= viewport.clientWidth) return;
      const unit = event.deltaMode === 1 ? paneGeometry(pane).rowHeight : event.deltaMode === 2 ? viewport.clientWidth : 1;
      viewport.scrollLeft += event.deltaY * unit;
      event.preventDefault();
    }, { passive: false });
    viewport.addEventListener("focus", () => activate(pane));
    viewport.addEventListener("pointerdown", () => activate(pane));
    viewport.addEventListener("click", e => {
      const row = e.target.closest(".file-row[data-position]");
      if (!row) {
        if (!e.ctrlKey && !e.shiftKey) clearSelection(pane);
        return;
      }
      const item = at(pane, +row.dataset.position);
      if (item) select(pane, item, e, +row.dataset.position);
    });
    viewport.addEventListener("dblclick", e => {
      const row = e.target.closest(".file-row[data-position]");
      const item = row ? at(pane, +row.dataset.position) : null;
      if (item?.isDir && e.ctrlKey) addTab(item.path);
      else if (item) open(item, pane);
    });
    viewport.addEventListener("auxclick", event => {
      const item = event.target.closest(".file-row")?.entry;
      if (event.button === 1 && item?.isDir) addTab(item.path);
    });
    viewport.addEventListener("contextmenu", e => {
      e.preventDefault();
      const row = e.target.closest(".file-row[data-position]");
      const item = row ? at(pane, +row.dataset.position) : null;
      if (item && !pane.selected.has(item.path)) select(pane, item, {}, +row.dataset.position);
      if (!item) clearSelection(pane);
      api.context?.(e, pane, item);
    });
    pane.viewport = viewport;
    pane.layout = frame;
    pane.ui = { title, head, floor, rows, empty };
    resizeObserver.observe(viewport);
    return frame;
  }
  function paneTitle(pane) {
    const title = pane.ui.title;
    title.hidden = !splitVisible(currentTab());
    if (title.hidden) return;
    title.title = pane.path;
    title.replaceChildren(glyph("folder"), el("strong", "", basename(pane.path)));
    if (pane.parent) title.append(el("span", "", pane.parent));
  }
  function renderPanes() {
    const tab = currentTab();
    if (!tab) return;
    const panes = splitVisible(tab) ? [tab.left, tab.right] : [tab.left];
    const nodes = panes.map(paneView);
    // Keep live panes attached when splitting. WebView2 can discard the scroll
    // offsets of a viewport when its tab is detached.
    for (const node of [...dom.workspace.children]) {
      if (nodes.includes(node)) continue;
      const view = node.querySelector(".viewport");
      node.savedOffset = { top: view.scrollTop, left: view.scrollLeft };
      node.remove();
    }
    for (const node of nodes) if (!node.isConnected) dom.workspace.append(node);
    for (const pane of panes) {
      pane.layout.classList.toggle("active", pane === activePane());
      paneTitle(pane);
      if (pane.layout.savedOffset) {
        const { top, left } = pane.layout.savedOffset;
        pane.viewport.scrollTop = top;
        pane.viewport.scrollLeft = left;
        delete pane.layout.savedOffset;
      }
      updatePaneHeaders(pane);
      if (pane.key === null && !pane.io && !pane.error) pane.loadTask = browse(pane, pane.path);
      queueRows(pane);
    }
  }
  function updatePaneHeaders(pane) {
    for (const col of pane.ui?.head.children ?? []) {
      if (col.dataset.column === pane.sort) col.setAttribute("aria-sort", pane.descending ? "descending" : "ascending");
      else col.removeAttribute("aria-sort");
    }
  }
  function queueRows(pane) {
    if (!pane.viewport?.isConnected || pane.frame) return;
    pane.frame = requestAnimationFrame(() => {
      pane.frame = 0;
      renderRows(pane);
      if (pane.enterDirection) {
        transition(pane.viewport, "translateX(" + pane.enterDirection * 6 + "px)");
        pane.enterDirection = 0;
      }
    });
  }
  function at(pane, index) { return pane.pages.get(Math.floor(index / PAGE))?.[index % PAGE]; }
  function remember(pane, offset, items) {
    const id = Math.floor(offset / PAGE);
    pane.pages.delete(id);
    pane.pages.set(id, items);
    while (pane.pages.size > PAGES) pane.pages.delete(pane.pages.keys().next().value);
    ++pane.revision;
  }
  function loadPage(pane, index) {
    const page = Math.floor(index / PAGE);
    if (pane.pages.has(page)) return Promise.resolve(pane.pages.get(page));
    if (pane.loadingPages.has(page)) return pane.loadingPages.get(page);
    if (pane.key === null || pane.loading || page * PAGE >= pane.total) return Promise.resolve([]);
    const key = pane.key, epoch = pane.epoch, offset = page * PAGE;
    const work = rpc("page", { key, offset, limit: PAGE })
      .then(items => {
        if (pane.epoch === epoch && pane.key === key) {
          // The bounded host cache may have evicted a background tab.
          if (items?.stale) {
            browse(pane, pane.path, { retain: true });
            return [];
          }
          remember(pane, offset, Array.isArray(items) ? items : []);
          queueRows(pane);
        }
        return items;
      })
      .catch(error => {
        if (pane.epoch === epoch && pane.key === key && pane.viewport?.isConnected) {
          if (!pane.error) { pane.error = error.message; updateStatus(); }
        }
        return [];
      })
      .finally(() => { if (pane.loadingPages.get(page) === work) pane.loadingPages.delete(page); });
    pane.loadingPages.set(page, work);
    return work;
  }
  function renderRows(pane, anchor) {
    const { viewport, ui } = pane;
    if (!viewport.isConnected) return;
    pane.layout.dataset.viewMode = pane.viewMode;
    let geometry = paneGeometry(pane);
    const previous = pane.renderedGeometry;
    const scrolling = geometry.horizontal ? "scrollLeft" : "scrollTop";
    let scroll = viewport[scrolling];
    let length = setExtent(pane, geometry);
    if (geometry.horizontal) {
      // Showing the horizontal scrollbar can reduce the rows that fit.
      const measured = paneGeometry(pane);
      if (geometry.perLine !== measured.perLine) {
        geometry = measured;
        length = setExtent(pane, geometry);
      }
      viewport.scrollTop = 0;
    } else if (previous?.horizontal) {
      viewport.scrollLeft = 0;
    }
    const { perLine, lineSize, rowHeight, width, thumbnail, overscan, compact, horizontal } = geometry;
    const available = horizontal ? viewport.clientWidth : viewport.clientHeight;
    // Apply the saved position after measuring the new extent, even if this
    // navigation completed while its tab was detached.
    if (pane.resume) {
      const { first, fraction, reveal } = pane.resume;
      pane.resume = null;
      scroll = (Math.floor(first / perLine) + fraction) * lineSize;
      if (reveal && pane.cursor >= 0) {
        const target = Math.floor(pane.cursor / perLine) * lineSize;
        if (target + lineSize <= scroll || target >= scroll + available)
          scroll = Math.max(0, target - Math.floor(available / (3 * lineSize)) * lineSize);
      }
    } else if (anchor === undefined && previous?.mode === pane.viewMode &&
      (previous.perLine !== perLine || previous.lineSize !== lineSize)) {
      anchor = Math.floor(scroll / previous.lineSize) * previous.perLine;
    }
    if (anchor !== undefined) scroll = Math.floor(anchor / perLine) * lineSize;
    pane.renderedGeometry = { ...geometry, mode: pane.viewMode };
    const offset = Math.min(scroll, Math.max(0, length - available));
    if (viewport[scrolling] !== offset) viewport[scrolling] = offset;
    viewport.setAttribute("aria-rowcount", String(pane.total));
    const firstLine = Math.max(0, Math.floor(viewport[scrolling] / lineSize) - overscan);
    const first = firstLine * perLine;
    const end = Math.min(pane.total, (Math.ceil((viewport[scrolling] + available) / lineSize) + overscan) * perLine);
    const signature = [pane.key, pane.viewMode, perLine, width, first, end, pane.revision, state.prefs.showExtensions, locale()].join("/");
    const gutter = viewport.offsetWidth - viewport.clientWidth;
    if (pane.gutter !== gutter) {
      pane.gutter = gutter;
      pane.layout.style.setProperty("--scrollbar", gutter + "px");
    }
    ui.empty.hidden = pane.total > 0;
    ui.empty.classList.toggle("loading", pane.loading);
    ui.empty.textContent = pane.error || (pane.loading ? t("正在读取文件夹…", "Loading folder…") : pane.filter ? t("没有匹配的项目。", "No items match the filter.") : t("这个文件夹是空的。", "This folder is empty."));
    if (signature === pane.signature) return;
    pane.signature = signature;
    ui.rows.style.transform = (horizontal ? "translateX(" : "translateY(") + firstLine * lineSize + "px)";
    if (width) {
      ui.rows.style.setProperty(horizontal ? "--list-rows" : "--tile-columns", perLine);
      ui.rows.style.setProperty("--tile-width", width + "px");
      if (horizontal) ui.rows.style.setProperty("--list-row-height", rowHeight + "px");
    }
    // Retain overlapping rows (including decoded images) while the viewport scrolls.
    const mounted = new Map();
    for (const node of ui.rows.children) {
      if (node.dataset.position !== undefined) mounted.set(+node.dataset.position, node);
    }
    const visible = [];
    for (let index = first; index < end; ++index) {
      const item = at(pane, index);
      const existing = mounted.get(index);
      if (item && existing?.entry === item && previous?.mode === pane.viewMode &&
          existing.showExtensions === state.prefs.showExtensions && existing.language === locale()) {
        visible.push(existing);
        continue;
      }
      const row = el("div", compact ? "file-row file-compact" : thumbnail ? "file-row file-tile" : "file-row");
      row.setAttribute("role", "row");
      row.style.setProperty("--row-height", rowHeight + "px");
      if (item) {
        row.dataset.position = index;
        row.setAttribute("aria-rowindex", String(index + 1));
        row.setAttribute("aria-selected", String(pane.selected.has(item.path)));
        row.entry = item;
        row.showExtensions = state.prefs.showExtensions;
        row.language = locale();
        const details = [item.name, typeOf(item)];
        if (!item.isDir) details.push(formatSize(item.size));
        if (item.modified) details.push(t("修改时间  ", "Modified: ") + date(item));
        if (item.attributes & 2) details.push(t("隐藏", "Hidden"));
        row.setAttribute("aria-label", details.join(t("，", ", ")));
        row.id = pane.id + "-" + index;
        if (thumbnail) {
          const tile = el("span", "file-tile-content");
          tile.append(tileVisual(item, thumbnail), el("span", "file-tile-caption", nameOf(item)));
          row.append(tile);
        } else {
          const name = el("span", "file-name");
          name.append(fileIcon(item), el("span", "", nameOf(item)));
          row.append(name);
          if (!compact) {
            row.append(el("span", "file-date", date(item)), el("span", "file-type", typeOf(item)),
              el("span", "file-size", item.isDir ? "—" : formatSize(item.size)));
          }
        }
        for (const cell of row.children) cell.setAttribute("role", "gridcell");
      } else if (!pane.loadingPages.has(Math.floor(index / PAGE)) && !pane.error) {
        loadPage(pane, index);
      }
      visible.push(row);
    }
    const keep = new Set(visible);
    for (const old of [...ui.rows.children]) if (!keep.has(old)) old.remove();
    let cursor = ui.rows.firstElementChild;
    for (const row of visible) {
      if (row === cursor) cursor = cursor.nextElementSibling;
      else ui.rows.insertBefore(row, cursor);
    }
    paintSelection(pane);
    scheduleIcons();
    if (thumbnail) scheduleThumbnails();
  }

  // Each history entry can revisit the same path with a different filter and
  // scroll position. Keep a small set of recent snapshots in memory only.
  function rememberVisit(pane) {
    const detached = pane.layout?.savedOffset;
    if (pane.key === null || (!pane.viewport?.isConnected && !detached)) return;
    const layout = pane.renderedGeometry || paneGeometry(pane);
    const offset = layout.horizontal ? detached?.left ?? pane.viewport.scrollLeft : detached?.top ?? pane.viewport.scrollTop;
    const pos = offset / layout.lineSize;
    const first = Math.floor(pos) * layout.perLine;
    // Never restore just part of a large selection.
    const selected = pane.selected.size <= 64 ? [...pane.selected.keys()] : [];
    if (selected.reduce((n, path) => n + path.length, 0) > 16_384) selected.length = 0;
    const visits = pane.visits;
    visits.delete(pane.historyAt);
    visits.set(pane.historyAt, {
      first, fraction: pos - Math.floor(pos), top: at(pane, first)?.path, filter: pane.filter,
      selected, cursor: at(pane, pane.cursor)?.path, cursorIndex: pane.cursor, anchor: at(pane, pane.anchor)?.path,
    });
    if (visits.size > 32) visits.delete(visits.keys().next().value);
  }

  function focusDirectory(pane) {
    if (!pageFor() && pane === activePane() && pane.viewport?.isConnected && !searchOpen() && !document.querySelector("dialog:modal"))
      pane.viewport.focus({ preventScroll: true });
  }

  function initialFrame(pane, visit, selected) {
    const path = visit?.top || selected;
    if (!path || !pane.viewport?.isConnected) return;
    const { horizontal, lineSize, perLine, overscan } = pane.renderedGeometry || paneGeometry(pane);
    const span = horizontal ? pane.viewport.clientWidth : pane.viewport.clientHeight;
    const lines = Math.ceil(span / lineSize);
    return {
      path, indices: visit ? [visit.first, visit.cursorIndex] : [],
      before: (overscan + (visit?.top ? 0 : Math.ceil(lines / 3))) * perLine,
      after: (lines + overscan + 1) * perLine,
    };
  }

  async function browse(pane, path, options = {}) {
    if (!pane || typeof path !== "string" || !path.trim()) return false;
    const target = path.trim();
    const ticket = ++pane.epoch;
    pane.loading = true;
    pane.error = "";
    const startup = options.command || (pane.startup && same(pane.startup.folder, target) ? pane.startup : null);
    const scrollTop = pane.viewport?.scrollTop || 0;
    const scrollLeft = pane.viewport?.scrollLeft || 0;
    const originalMode = pane.viewMode;
    const reopening = pane.key === null && pane.visits.has(pane.historyAt) && same(target, pane.path);
    const replacing = reopening || !same(target, pane.path) || (options.historyAt !== undefined && options.historyAt !== pane.historyAt);
    const previousPath = pane.path, previousHistoryAt = pane.historyAt;
    const returning = replacing && !options.skipReveal && same(parentOf(previousPath), target);
    let visit = pane.visits.get(reopening ? pane.historyAt : options.historyAt);
    if (returning && options.historyAt === undefined) {
      for (const [index, saved] of pane.visits) {
        if (same(pane.history[index], target)) visit = saved;
      }
      // An address-bar jump can bypass a parent's filter.
      if (visit?.filter && !basename(previousPath).toLowerCase().includes(visit.filter.trim().toLowerCase())) visit = null;
    }
    const searchFilter = options.command ? "" : replacing ? visit?.filter ?? "" : pane.filter;
    const source = returning ? previousPath.replaceAll("/", "\\").replace(/\\+$/, "") : null;
    const restore = source ? [source] : visit?.selected;
    const wanted = startup?.selection ?? (options.retain ? [...pane.selected.keys()] : restore ? [...restore] : []);
    const cursorPath = options.command ? startup.selection[0] : visit?.cursor ?? at(pane, pane.cursor)?.path;
    const topOnly = visit?.top && !wanted.includes(visit.top) ? visit.top : null;
    if (topOnly) wanted.push(topOnly);
    if (replacing) rememberVisit(pane);
    const frame = initialFrame(pane, visit, source || startup?.selection[0])
      || (startup?.selection[0] ? {path:startup.selection[0]} : undefined);
    const pending = rpc("browse", { path: target, reveal: options.command ? startup.hidden : replacing ? [] : pane.revealed, showHidden: !!state.prefs.showHidden,
      showProtected: !!state.prefs.showProtected, sort: pane.sort,
      descending: pane.descending, filter: searchFilter, retain: wanted, frame, refresh: reopening || !!options.refresh, slot: "browse/" + pane.id });
    pane.io = pending;
    queueRows(pane);
    updateStatus();
    try {
      const page = await pending;
      if (pane.epoch !== ticket || !page) return false;
      pane.startup = null;
      if (options.command) pane.revealed = startup.hidden;
      else if (replacing) pane.revealed = null;
      pane.path = page.path;
      if (options.recordVisit) window.FileSkiffRecent.record(page.path, true);
      pane.parent = page.parent;
      pane.total = page.total;
      pane.omitted = page.omitted || 0;
      pane.milliseconds = page.milliseconds || 0;
      pane.key = page.key;
      pane.filter = searchFilter;
      pane.selected.clear();

      pane.pages.clear();
      pane.loadingPages.clear();
      ++pane.selectionSerial;
      pane.anchor = pane.cursor = -1;
      let first = visit?.first ?? 0;
      for (const [position, item] of page.retained) {
        if (item.path === visit?.top) first = position;
        if (item.path === topOnly || (returning && !item.isDir)) continue;
        pane.selected.set(item.path, item);
        if (pane.cursor === -1 || item.path === cursorPath) pane.cursor = position;
        if (item.path === visit?.anchor) pane.anchor = position;
      }
      if (pane.anchor < 0) pane.anchor = pane.cursor;
      const rows = page.first || [], offset = page.offset || 0;
      if (rows.length <= PAGE) remember(pane, offset, rows);
      else {
        remember(pane, offset, rows.slice(0, PAGE));
        remember(pane, offset + PAGE, rows.slice(PAGE));
      }
      // The snapshot is ready. Rendering a target beyond the first page must
      // be allowed to request its rows before the first frame is committed.
      pane.loading = false;
      if (options.historyAt !== undefined) pane.historyAt = options.historyAt;
      else if (!same(pane.history[pane.historyAt], page.path)) {
        pane.history.splice(pane.historyAt + 1);
        for (const index of pane.visits.keys()) if (index > pane.historyAt) pane.visits.delete(index);
        pane.history.push(page.path);
        pane.historyAt = pane.history.length - 1;
      }
      if (replacing) {
        if (pane.layout) delete pane.layout.savedOffset;
        pane.resume = { first, fraction: visit?.fraction || 0, reveal: returning };
      }
      if (pane.viewport) {
        if (replacing || options.reset) {
          pane.viewport.scrollTop = 0;
          pane.viewport.scrollLeft = 0;
        } else if (pane.viewMode === originalMode) {
          pane.viewport.scrollTop = scrollTop;
          pane.viewport.scrollLeft = scrollLeft;
        }
      }
      if (pane.ui) paneTitle(pane);
      if (pane === activePane()) {
        renderTabs(); renderSidebar(); renderChrome(); paintPreview(false, options.fromWatch);
      }
      syncWatch();
      if (replacing || options.historyAt !== undefined) save();
      if (startup && pane === activePane() && pane.viewport?.isConnected) {
        if (pane.cursor >= 0) {
          const { perLine, lineSize, horizontal } = paneGeometry(pane);
          const span = horizontal ? pane.viewport.clientWidth : pane.viewport.clientHeight;
          renderRows(pane, Math.max(0, pane.cursor - Math.floor(span / (3 * lineSize)) * perLine));
        }
        pane.viewport.focus({ preventScroll: true });
        if (!options.command && pane.selected.size < wanted.length) {
          toast(t("部分目标已移动或无法读取。", "Some items moved or could not be read."), true);
        } else if (!options.command && startup.preview && pane.selected.size === 1) {
          const item = pane.selected.values().next().value;
          requestAnimationFrame(() => {
            if (pane.epoch === ticket && pane === activePane() && pane.selected.has(item.path))
              window.QingyuPreview.show(item).catch(report);
          });
        }
      }
      if (options.reset && options.retain && pane.cursor >= 0 && pane === activePane()) {
        renderRows(pane, pane.cursor);
      }
      if (replacing && pane === activePane()) {
        const goingBack = options.historyAt !== undefined && options.historyAt < previousHistoryAt;
        pane.enterDirection = goingBack || same(parentOf(previousPath), pane.path) ? -1 : 1;
        // Retention is exact. A manually entered path can have different casing.
        if (source && !pane.selected.size)
          revealPath(pane, source, { sourceFolder: true }).catch(report);
      }
      return true;
    } catch (error) {
      if (pane.epoch === ticket && error.code !== "superseded") {
        if (pane.key === null) pane.error = error.message;
        else { if (pane === activePane()) dom.address.value = pane.path; }
        if (!options.command) report(error);
      }
      return false;
    } finally {
      if (pane.epoch === ticket) {
        pane.io = null;
        pane.loading = false;
        updatePaneHeaders(pane);
        queueRows(pane);
        updateStatus();
      }
    }
  }

  function navigate(path, pane = activePane()) {
    if (!pane || pane.kind !== "directory") return Promise.resolve(false);
    if (!leavePage(false)) return Promise.resolve(false);
    focusDirectory(pane);
    return browse(pane, path, { reset: !same(path, pane.path), recordVisit: true });
  }
  async function revealPath(pane, path, { sourceFolder = false } = {}) {
    if (!pane?.key || !path || !pane.viewport?.isConnected || pane !== activePane() || searchOpen()) return false;
    const { key, epoch, selectionSerial } = pane;
    const current = () => pane.epoch === epoch && pane.key === key &&
      pane.selectionSerial === selectionSerial && pane.viewport.isConnected && pane === activePane() && !searchOpen();
    const position = await rpc("locate_item", { key, path });
    if (!Number.isInteger(position) || position < 0 || !current()) return false;
    const page = await loadPage(pane, position);
    const item = page[position % PAGE];
    if (!current() || !item || !same(item.path, path) || (sourceFolder && !item.isDir)) return false;
    const { perLine, lineSize, horizontal } = paneGeometry(pane);
    const span = horizontal ? pane.viewport.clientWidth : pane.viewport.clientHeight;
    const linesBefore = Math.max(0, Math.floor(span / lineSize / 3));
    renderRows(pane, Math.max(0, position - linesBefore * perLine));
    select(pane, item, {}, position);
    if (!sourceFolder) pane.viewport.focus({ preventScroll: true });
    return true;
  }
  function history(delta) {
    if (pageFor()) {
      if (delta < 0) pageFor().goBack();
      return;
    }
    const pane = activePane();
    if (!pane || searchOpen() || !Number.isInteger(delta) || !delta) return;
    const index = pane.historyAt + delta;
    if (index < 0 || index >= pane.history.length) return;
    focusDirectory(pane);
    return browse(pane, pane.history[index], { historyAt: index, reset: true, recordVisit: true });
  }
  function up() {
    if (searchOpen()) return;
    const pane = activePane();
    const path = pane && (pane.parent || parentOf(pane.path));
    if (path) return navigate(path, pane);
  }
  async function refresh(pane = activePane(), fromWatch = false) {
    if (typeof pane === "boolean") {
      if (searchOpen()) return requestSearch({ preserve: true });
      thumbnailMisses.clear();
      const tab = currentTab();
      if (!tab) return;
      return Promise.all((tab.split ? [tab.left, tab.right] : [tab.left]).map(item => refresh(item)));
    }
    if (pane?.kind === "search") return requestSearch({ preserve: true });
    if (!pane) return;
    const ongoing = pane.io;
    if (ongoing) {
      try { await ongoing; } catch (_) { /* A background refresh can still retry the open directory. */ }
      if (pane.io && pane.io !== ongoing) return;
    }
    return browse(pane, pane.path, { retain: true, refresh: true, fromWatch });
  }
  function syncWatch() {
    const tab = currentTab();
    if (!tab) return;
    const paths = (tab.split ? [tab.left.path, tab.right.path] : [tab.left.path]).filter(Boolean);
    const key = paths.join("\0");
    if (key === watched) return;
    watched = key;
    rpc("watch", { paths }).catch(() => { if (watched === key) watched = ""; });
  }
  window.qingyuChanged = () => {
    clearTimeout(changeTimer);
    const change = () => {
      const tab = currentTab();
      if (!tab) return;
      if (floating() || tab.left.loading || (tab.split && tab.right.loading) || gesture?.started) {
        changeTimer = setTimeout(change, 200);
        return;
      }
      refresh(tab.left, true);
      if (tab.split) refresh(tab.right, true);
    };
    changeTimer = setTimeout(change, 150);
  };

  function paintSelection(pane) {
    const root = pane.kind === "search" ? dom.searchResults : pane.ui?.rows;
    if (!root) return;
    for (const row of root.querySelectorAll("[data-position]")) {
      const item = pane === search ? search.items[+row.dataset.position] : at(pane, +row.dataset.position);
      row.setAttribute("aria-selected", String(!!item && pane.selected.has(item.path)));
      row.classList.toggle("cursor", pane.cursor === +row.dataset.position);
    }
    if (pane === search) syncSearchSelection();
    if (pane.kind === "directory") {
      if (pane.cursor >= 0 && pane.ui.rows.querySelector('[id="' + pane.id + "-" + pane.cursor + '"]'))
        pane.viewport.setAttribute("aria-activedescendant", pane.id + "-" + pane.cursor);
      else pane.viewport.removeAttribute("aria-activedescendant");
    }
  }
  function updateSelection(pane) {
    paintSelection(pane);
    updateStatus();
    if (pane === activePane()) paintPreview();
  }
  function clearSelection(pane) {
    ++pane.selectionSerial;
    pane.selected.clear();
    pane.anchor = pane.cursor = -1;
    updateSelection(pane);
  }
  function select(pane, item, mods = {}, position = -1) {
    if (!pane || !item) return;
    if (pane !== search) activate(pane);
    if (api.picker && !api.picker.multiple) mods = {};
    const serial = ++pane.selectionSerial;
    const additive = !!(mods.ctrlKey || mods.metaKey);
    if (position < 0 && pane === search) position = search.items.indexOf(item);
    pane.cursor = position;
    if (mods.shiftKey && pane.anchor >= 0 && position >= 0) {
      const begin = Math.min(pane.anchor, position), end = Math.max(pane.anchor, position);
      if (!additive) pane.selected.clear();
      if (pane === search) {
        for (const found of pane.items.slice(begin, end + 1)) pane.selected.set(found.path, found);
      } else {
        addRange(pane, begin, end, serial).catch(report);
      }
    } else {
      if (!additive) pane.selected.clear();
      if (additive && pane.selected.has(item.path)) pane.selected.delete(item.path);
      else pane.selected.set(item.path, item);
      pane.anchor = position;
    }
    updateSelection(pane);
  }
  async function addRange(pane, begin, end, serial, includesIndex) {
    if (end - begin + 1 > LIMIT) {
      toast(t("一次操作最多选择 20,000 个项目。", "Select up to 20,000 items at a time."), true); return;
    }
    const epoch = pane.epoch;
    for (let offset = Math.floor(begin / PAGE) * PAGE; offset <= end; offset += PAGE * 6) {
      if (pane.epoch !== epoch || pane.selectionSerial !== serial) return;
      const tasks = [];
      for (let i = 0; i < 6 && offset + i * PAGE <= end; ++i) {
        const atIndex = offset + i * PAGE;
        tasks.push(loadPage(pane, atIndex).then(rows => {
          if (pane.epoch !== epoch || pane.selectionSerial !== serial) return;
          for (let j = Math.max(0, begin - atIndex); atIndex + j <= end && j < rows.length; ++j) {
            if (!includesIndex || includesIndex(atIndex + j)) pane.selected.set(rows[j].path, rows[j]);
          }
        }));
      }
      await Promise.all(tasks);
      updateSelection(pane);
    }
  }
  function selectAll() {
    if (api.picker && !api.picker.multiple) return;
    const pane = searchOpen() ? search : activePane();
    if (!pane) return;
    if (pane === search) {
      pane.selected = new Map(pane.items.map(item => [item.path, item]));
      updateSelection(pane);
    } else if (pane.total > LIMIT) toast(t("一次操作最多选择 20,000 个项目，请先缩小范围。", "Select up to 20,000 items. Narrow your filter first."), true);
    else if (pane.total) {
      pane.selected.clear();
      addRange(pane, 0, pane.total - 1, ++pane.selectionSerial).catch(report);
    }
  }
  async function moveSelection(direction, extend = false) {
    const pane = searchOpen() ? search : activePane();
    if (!pane) return;
    const length = pane === search ? search.items.length : pane.total;
    if (!length) return;
    const geometry = pane === search ? { perLine: 1, lineSize: ROW } : paneGeometry(pane);
    const { horizontal, perLine, lineSize } = geometry;
    const across = horizontal ? perLine : 1;
    const down = horizontal ? 1 : perLine;
    const span = horizontal ? pane.viewport.clientWidth : pane.viewport?.clientHeight || dom.searchResults.clientHeight;
    const pageStep = Math.max(1, Math.floor(span / lineSize)) * perLine;
    const delta = typeof direction === "number" ? direction :
      ({ ArrowDown: down, ArrowUp: -down, ArrowLeft: -across, ArrowRight: across,
        Home: -length, End: length, PageDown: pageStep, PageUp: -pageStep })[direction];
    if (delta === undefined) return;
    const next = pane.cursor < 0 && direction !== "End" ? 0 : pane.cursor + delta;
    const index = Math.min(length - 1, Math.max(0, next));
    let item = pane === search ? search.items[index] : at(pane, index);
    if (!item && pane !== search) {
      const epoch = pane.epoch;
      const serial = pane.selectionSerial;
      const rows = await loadPage(pane, index);
      if (epoch !== pane.epoch || pane !== activePane() || searchOpen() || pane.selectionSerial !== serial) return;
      item = rows[index % PAGE];
    }
    if (!item) return;
    select(pane, item, { shiftKey: extend }, index);
    if (pane === search) dom.searchResults.querySelector('[data-position="' + index + '"]')?.scrollIntoView({ block: "nearest" });
    else {
      const view = pane.viewport;
      const offset = Math.floor(index / perLine) * lineSize;
      const scrolling = horizontal ? "scrollLeft" : "scrollTop";
      const available = horizontal ? view.clientWidth : view.clientHeight;
      if (offset < view[scrolling]) view[scrolling] = offset;
      if (offset + lineSize > view[scrolling] + available) view[scrolling] = offset + lineSize - available;
      queueRows(pane);
    }
  }
  function updateStatus() {
    queueContext();
    const pane = activePane();
    if (!pane) return;
    const picked = pane.selected.size;
    dom.status.textContent = pane.loading ? t("正在读取文件夹…", "Loading folder…") : itemCount(pane.total);
    if (picked && !pane.loading) {
      let bytes = 0, files = 0;
      for (const item of pane.selected.values()) {
        if (!item.isDir && Number.isFinite(item.size)) { bytes += item.size; ++files; }
      }
      const total = files ? "  ·  " + (files < picked ? t("文件合计 ", "Files: ") : "") + formatSize(bytes) : "";
      dom.status.textContent += "　" + selectedCount(picked) + total;
    }
    dom.statusDetail.textContent = pane.error || (pane.omitted ? fmtInt.format(pane.omitted) + t(" 项无法读取", " could not be read") : "");
    for (const name of ["cut", "copy", "rename", "recycle", "archive"]) {
      const tool = document.querySelector('[data-action="' + name + '"]');
      if (!tool) continue;
      tool.disabled = pane.loading || !picked;
      if (name === "rename") {
        tool.title = window.FileSkiffShortcuts.title("rename", picked > 1 ? t("批量重命名", "Batch rename") : t("重命名", "Rename"));
        tool.setAttribute("aria-label", picked > 1 ? t("批量重命名", "Batch rename") : t("重命名", "Rename"));
      }
    }
    api.onSelection?.(selection());
    window.FileSkiffShelf?.syncSelection();
    api.picker?.sync();
  }
  function open(item, pane = activePane()) {
    if (!item?.path) return;
    if (item.isDir) {
      if (searchOpen()) closeSearch();
      return navigate(item.path, pane?.kind === "directory" ? pane : activePane());
    }
    if (api.picker) return api.picker.open(item);
    if (window.QingyuArchive.isArchive(item.path)) return window.QingyuArchive.show(item.path, otherPane()?.path);
    return rpc("open", { path: item.path }).then(() => window.FileSkiffRecent.record(item.path, false)).catch(report);
  }
  function dropTarget(hit) {
    const tab = currentTab(), host = hit?.closest(".pane"), sidebar = hit?.closest(".place-row, .quick-place[data-path]");
    const shelf = hit?.closest("#shelfButton, #shelfSearchButton, #shelfDialog, .quick-place[data-kind=shelf]");
    if (shelf) return { shelf: true, node: shelf };
    if (!tab || (!host && !sidebar)) return null;
    const pane = host?.dataset.pane === tab.right.id ? tab.right : tab.left;
    const row = host ? hit.closest(".file-row[data-position]") : null;
    const item = sidebar ? { path: sidebar.dataset.path, isDir: true } : row ? at(pane, +row.dataset.position) : null;
    return { pane, item, node: sidebar || (item?.isDir ? row : host) };
  }
  window.qingyuDrop = data => {
    if (!Array.isArray(data?.paths) || !data.paths.length) return;
    const scale = devicePixelRatio || 1;
    const target = dropTarget(document.elementFromPoint(Number(data.x) / scale, Number(data.y) / scale));
    if (api.picker) return;
    if (target?.shelf) {
      if (!data.shelfSource) window.FileSkiffShelf.add(data.paths);
    }
    else if (target) api.drop?.(data.paths, data, target.pane, target.item);
  };

  document.addEventListener("mouseup", event => {
    if ((event.button === 3 || event.button === 4) && !floating() && !searchOpen()) {
      event.preventDefault();
      history(event.button === 3 ? -1 : 1);
    }
  });

  const gestureStyles = el("style");
  gestureStyles.textContent = [
    ".qingyu-drop-target{outline:2px solid var(--accent-focus);outline-offset:-2px}",
    ".qingyu-drag-label{position:fixed;z-index:13;pointer-events:none;padding:5px 10px;border:1px solid var(--border);border-radius:5px;box-shadow:var(--shadow);background:var(--white);color:var(--accent);white-space:nowrap}",
    ".qingyu-selection-band{position:fixed;z-index:4;pointer-events:none;border:1px solid var(--accent-focus);background:#20857622}",
    ".qingyu-drive-tip{position:fixed;z-index:12;pointer-events:none;display:grid;gap:7px;min-width:178px;padding:9px 11px;border:1px solid var(--border);border-radius:7px;background:var(--white);box-shadow:var(--shadow);animation:fade-in var(--quick) both}",
    ".qingyu-drive-tip span{color:var(--muted);white-space:nowrap}.qingyu-drive-track{height:4px;border-radius:4px;background:var(--accent-soft);overflow:hidden}.qingyu-drive-track>div{height:100%;border-radius:4px;background:var(--accent)}",
  ].join("\n");
  document.head.append(gestureStyles);

  function positionGesture(event) {
    const g = gesture;
    if (!g || event.pointerId !== g.id) return;
    g.x = event.clientX; g.y = event.clientY;
    g.move = event.shiftKey && !event.ctrlKey;
    g.copyHere = event.ctrlKey;
    if (!g.started && Math.hypot(g.x - g.startX, g.y - g.startY) < 6) return;
    if (!g.started) {
      g.started = true;
      document.body.setPointerCapture?.(g.id);
      if (g.kind === "files") {
        activate(g.pane);
        if (!g.pane.selected.has(g.item.path)) select(g.pane, g.item, {}, g.itemIndex);
        g.paths = selection(g.pane).map(item => item.path);
        g.overlay = el("div", "qingyu-drag-label", g.paths.length === 1 ? g.item.name : itemCount(g.paths.length));
      } else if (g.kind === "favorite") {
        g.overlay = el("div", "qingyu-drag-label", basename(g.path));
      } else {
        ++g.pane.selectionSerial;
        g.original = g.additive ? new Map(g.pane.selected) : new Map();
        g.overlay = el("div", "qingyu-selection-band");
      }
      document.body.append(g.overlay);
    }
    event.preventDefault();
    if (!gestureFrame) gestureFrame = requestAnimationFrame(paintGesture);
  }
  function paintGesture() {
    gestureFrame = 0;
    const g = gesture;
    if (!g?.started) return;
    if (g.kind === "marquee") {
      const view = g.pane.viewport, rect = view.getBoundingClientRect();
      if (!view.isConnected || rect.height === 0) return;
      const { perLine, lineSize, rowHeight, width, horizontal, overscan } = paneGeometry(g.pane);
      const right = rect.left + view.clientWidth, bottom = rect.top + view.clientHeight;
      const scrolling = horizontal ? "scrollLeft" : "scrollTop";
      const near = Math.max(20, Math.min(32, (horizontal ? view.clientWidth : view.clientHeight) / 6));
      const pointer = horizontal ? g.x : g.y;
      const edgeStart = horizontal ? rect.left : rect.top;
      const edgeEnd = horizontal ? right : bottom;
      const delta = pointer <= edgeStart + near ? -Math.min(30, Math.ceil((edgeStart + near - pointer) / 2))
        : pointer >= edgeEnd - near ? Math.min(30, Math.ceil((pointer - edgeEnd + near) / 2)) : 0;
      if (delta) {
        const before = view[scrolling];
        view[scrolling] += delta;
        if (before !== view[scrolling]) gestureFrame = requestAnimationFrame(paintGesture);
      }
      const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
      const currentX = clamp(g.x, rect.left, right) - rect.left + view.scrollLeft;
      const currentY = clamp(g.y, rect.top, bottom) - rect.top + view.scrollTop;
      const minX = Math.min(g.originX, currentX), maxX = Math.max(g.originX, currentX);
      const minY = Math.min(g.originY, currentY), maxY = Math.max(g.originY, currentY);
      const x1 = clamp(rect.left + minX - view.scrollLeft, rect.left, right);
      const x2 = clamp(rect.left + maxX - view.scrollLeft, rect.left, right);
      const y1 = clamp(rect.top + minY - view.scrollTop, rect.top, bottom);
      const y2 = clamp(rect.top + maxY - view.scrollTop, rect.top, bottom);
      Object.assign(g.overlay.style, {left: x1 + "px", top: y1 + "px", width: x2 - x1 + "px", height: y2 - y1 + "px"});
      const begin = Math.max(0, Math.floor((horizontal ? minX : minY) / lineSize)) * perLine;
      const end = Math.min(g.pane.total, Math.ceil((horizontal ? maxX : maxY) / lineSize) * perLine) - 1;
      const acrossSize = horizontal ? rowHeight : width;
      const firstAcross = acrossSize ? Math.floor((horizontal ? minY : minX) / acrossSize) : 0;
      const lastAcross = acrossSize ? Math.min(perLine - 1, Math.ceil((horizontal ? maxY : maxX) / acrossSize) - 1) : 0;
      const includesIndex = index => index % perLine >= firstAcross && index % perLine <= lastAcross;
      g.range = { begin, end, includesIndex };
      const span = horizontal ? view.clientWidth : view.clientHeight;
      const visibleFirst = Math.max(begin, (Math.floor(view[scrolling] / lineSize) - overscan) * perLine);
      const visibleLast = Math.min(end, (Math.ceil((view[scrolling] + span) / lineSize) + overscan) * perLine - 1);
      const picked = new Map(g.original);
      for (let i = visibleFirst; i <= visibleLast; ++i) {
        const item = at(g.pane, i);
        if (item && includesIndex(i)) picked.set(item.path, item);
      }
      g.pane.selected = picked;
      paintSelection(g.pane);
      updateStatus();
      return;
    }

    const node = document.elementFromPoint(g.x, g.y);
    const drop = g.kind === "files" ? dropTarget(node) : null;
    let target = g.kind === "files" ? drop?.node : node?.closest(".place-row[data-favorite]");
    if (g.kind === "files") {
      let destination = drop?.item?.isDir ? drop.item.path : drop?.pane?.path;
      if (drop?.item?.isDir && g.pane.selected.has(destination)) destination=null;
      const stay=destination && !g.copyHere && same(g.pane.path,destination);
      if(!drop?.shelf && (!destination || stay)) target=null;
      const action = g.move ? t("移动到 ", "Move to ") : t("复制到 ", "Copy to ");
      g.overlay.textContent = drop?.shelf ? t("加入暂存清单", "Add to file shelf") + " · " + itemCount(g.paths.length)
        : stay ? t("同一文件夹，按住 Ctrl 创建副本","Same folder. Hold Ctrl to make a copy.")
        : destination ? action + basename(destination) + " · " + itemCount(g.paths.length) : t("请选择目标文件夹", "Choose a destination folder");
    }
    if (g.hint !== target) {
      g.hint?.classList.remove("qingyu-drop-target");
      g.hint = target;
      g.hint?.classList.add("qingyu-drop-target");
    }
    g.overlay.style.left = Math.max(6, Math.min(g.x + 13, innerWidth - g.overlay.offsetWidth - 8)) + "px";
    g.overlay.style.top = Math.max(6, Math.min(g.y + 15, innerHeight - 32)) + "px";
  }
  function finishGesture(event, completed) {
    const g = gesture;
    if (!g || event && event.pointerId !== g.id) return;
    // A fast release can arrive before the last scheduled paint.
    if (completed && g.started && g.kind === "marquee" && event) {
      cancelAnimationFrame(gestureFrame);
      g.x = event.clientX;
      g.y = event.clientY;
      paintGesture();
    }
    gesture = null;
    cancelAnimationFrame(gestureFrame);
    gestureFrame = 0;
    g.hint?.classList.remove("qingyu-drop-target");
    g.overlay?.remove();
    if (!g.started) return;
    if (document.body.hasPointerCapture?.(g.id)) document.body.releasePointerCapture(g.id);
    suppressClick = true;
    setTimeout(() => { suppressClick = false; }, 0);
    event?.preventDefault();
    if (g.kind === "marquee") {
      const { begin, end, includesIndex } = g.range ?? { begin: 1, end: 0 };
      g.pane.selected = g.original;
      const serial = ++g.pane.selectionSerial;
      if (completed && begin <= end) {
        g.pane.cursor = g.pane.anchor = -1;
        for (let i = begin; i <= Math.min(end, begin + PAGE); ++i) {
          const item = at(g.pane, i);
          if (item && includesIndex(i)) {
            if (g.pane.cursor < 0) g.pane.anchor = g.pane.cursor = i;
            g.pane.selected.set(item.path, item);
          }
        }
        updateSelection(g.pane);
        addRange(g.pane, begin, end, serial, includesIndex).catch(report);
      } else updateSelection(g.pane);
      return;
    }
    if (!completed) return;
    const hit = document.elementFromPoint(event.clientX, event.clientY);
    if (g.kind === "files") {
      const picked = dropTarget(hit);
      if (picked?.shelf) window.FileSkiffShelf.add(g.paths);
      else if (picked && g.paths.length) api.drop?.(g.paths, event, picked.pane, picked.item);
    } else {
      const row = hit?.closest(".place-row[data-favorite]");
      if (!row) return;
      const from = state.favorites.findIndex(value => same(value.path, g.path));
      const target = state.favorites.findIndex(value => same(value.path, row.dataset.path));
      if (from < 0 || target < 0) return;
      const rect = row.getBoundingClientRect();
      const offset = target + (event.clientY > rect.top + rect.height / 2 ? 1 : 0);
      const position = offset > from ? offset - 1 : offset;
      if (from === position) return;
      const [favorite] = state.favorites.splice(from, 1);
      state.favorites.splice(position, 0, favorite);
      renderSidebar(); save();
    }
  }
  document.addEventListener("pointerdown", event => {
    if (event.button !== 0 || !event.isPrimary || searchOpen() || floating() || gesture ||
        event.pointerType === "touch" || editTarget(event.target) || event.target.closest(".resize-handle")) return;
    const from = event.target.closest(".place-row[data-favorite]");
    const seed = { id: event.pointerId, startX: event.clientX, startY: event.clientY, started: false };
    if (from) { gesture = { ...seed, kind: "favorite", path: from.dataset.path }; return; }
    const viewport = event.target.closest(".viewport");
    const tab = currentTab();
    if (!viewport || !tab) return;
    const pane = tab.left.viewport === viewport ? tab.left : tab.right;
    if (pane.loading) return;
    const row = event.target.closest(".file-row[data-position]");
    const item = row && at(pane, +row.dataset.position);
    // The left gutter remains available for a marquee even in a full directory.
    const gutter = pane.viewMode === "details" && event.clientX < viewport.getBoundingClientRect().left + 9;
    if (api.picker && (!api.picker.multiple || item)) return;
    if (item && !gutter) gesture = { ...seed, kind: "files", pane, item, itemIndex: +row.dataset.position };
    else {
      const rect = viewport.getBoundingClientRect();
      if (event.clientX > rect.left + viewport.clientWidth || event.clientY > rect.top + viewport.clientHeight) return;
      gesture = { ...seed, kind: "marquee", pane, additive: event.ctrlKey || event.metaKey,
        originX: viewport.scrollLeft + event.clientX - rect.left,
        originY: viewport.scrollTop + event.clientY - rect.top };
    }
  }, true);
  document.addEventListener("pointermove", positionGesture, true);
  document.addEventListener("pointerup", event => finishGesture(event, true), true);
  document.addEventListener("pointercancel", event => finishGesture(event, false), true);
  window.addEventListener("blur", () => finishGesture(null, false));
  document.addEventListener("click", event => {
    if (suppressClick && event.detail) { event.preventDefault(); event.stopImmediatePropagation(); }
  }, true);

  function togglePreview() {
    if (shelfOpen()) {
      window.FileSkiffShelf.close();
      if (state.prefs.preview) return;
    }
    state.prefs.preview = !state.prefs.preview;
    paintPreview(); renderChrome(); save();
  }
  function paintPreview(force = false, fromWatch = false) {
    if (pageFor()) return;
    const items = selection(activePane());
    const item = items.length === 1 ? items[0] : null;
    const key = item ? JSON.stringify([item.path, item.size, item.modified, state.prefs.autoPlay]) : "";
    const previous = dom.preview.querySelector(".preview-content");
    dom.preview.hidden = shelfOpen() || !state.prefs.preview;
    byId("previewWidth").hidden = dom.preview.hidden;
    // Repeated directory notifications should not restart the debounce for
    // the same selected file. A new key, a failed load or a forced repaint can retry.
    // Keep the reader's page, scroll and focus during unrelated folder changes.
    // Manual refresh still reads text again, even when its metadata matches.
    if (!force && !dom.preview.hidden && item && !item.isDir && previous?.dataset.entry === key &&
        (previous.dataset.pending || previous.querySelector(".preview-player, .picture-viewer.ready") ||
         (fromWatch && previous.querySelector(".preview-source, .pdf-reader, .office-reader")))) return;
    clearTimeout(previewTimer);
    const epoch = ++previewEpoch;
    const preview = window.QingyuPreview;
    if (previous) preview.clear(previous);
    if (dom.preview.hidden) return;
    const heading = el("div", "preview-header", t("文件预览", "Preview"));
    const copy = button(t("复制路径", "Copy path"), "tool-button");
    copy.dataset.action = "copyPath";
    copy.disabled = !items.length;
    const close = button("", "icon-button close-inline");
    close.append(glyph("close"));
    close.title = window.FileSkiffShortcuts.title("preview", t("关闭预览", "Close preview"));
    close.setAttribute("aria-label", t("关闭预览", "Close preview"));
    close.addEventListener("click", togglePreview);
    heading.append(copy, close);
    dom.preview.replaceChildren(heading);
    if (items.length !== 1) {
      dom.preview.append(el("p", "empty", items.length ? selectedCount(items.length) : t("选择一个项目以预览。", "Select an item to preview.")));
      return;
    }
    dom.preview.append(el("h2", "", item.name), el("p", "preview-meta", typeOf(item) + "　" + (item.isDir ? "" : formatSize(item.size))));
    const body = el("div", "preview-content");
    body.dataset.entry = key;
    dom.preview.append(body);
    if (!preview.supports(item)) {
      preview.info(body, item);
      return;
    }
    body.textContent = t("正在预览…", "Loading preview…");
    body.dataset.pending = "true";
    const playbackEpoch = preview.playbackEpoch();
    const playMedia = !searchOpen() && !document.querySelector("dialog:modal");
    function load(page = 0) {
      body.dataset.pending = "true";
      preview.request(item, page, false, "inline-preview", body).then(data => {
        if (epoch !== previewEpoch) {
          preview.release(data);
          return;
        }
        if (!data) { preview.info(body, item); return; }
        preview.render(body, data, item, {page, onPage:load, playMedia:playMedia && playbackEpoch === preview.playbackEpoch(),
          onArchive:() => window.QingyuArchive.show(item.path, otherPane()?.path),
          onItem:entry => preview.show(entry, {nested:true})});
      }).catch(error => {
        if (epoch === previewEpoch) preview.failure(body, error, () => load(page));
      }).finally(() => {
        if (epoch === previewEpoch) delete body.dataset.pending;
      });
    }
    const full = button(t("完整预览", "Quick Look"), "tool-button");
    full.addEventListener("click", () => window.QingyuPreview.show(item));
    dom.preview.append(full);
    // Delay work while the selection is moving quickly. After stepping
    // in Quick Look, the visible viewer owns the decoder until it closes.
    function whenVisible() {
      if (epoch !== previewEpoch) return;
      if (!preview.isOpen()) return load();
      preview.afterLook(() => {
        if (epoch === previewEpoch) previewTimer = setTimeout(whenVisible, 0);
      });
    }
    // Space can open Quick Look during the debounce itself.
    previewTimer = setTimeout(whenVisible, preview.isOpen() ? 0 : 70);
  }

  let searchComposing = false, lastSearchEdit = -Infinity, searchRead = null;
  async function pollSearchIndex() {
    if (!searchOpen() || searchPending || floating() || document.hidden) return;
    const epoch = search.epoch;
    try {
      const data = await rpc("search", { action: "status", slot: "index-status" });
      if (!data || epoch !== search.epoch || !searchOpen() || searchPending || floating()) return;
      if (search.hasCriteria && (data.version !== search.version || data.building !== search.building)) requestSearch({ preserve: true });
      else if (search.status !== data.status) { search.status = data.status; search.building = data.building; syncSearchTools(); }
    } catch (_) { /* An explicit search surfaces any connection error. */ }
  }
  function showSearch() {
    if (!leavePage(false)) return;
    if (!searchOpen()) {
      window.QingyuPreview.pausePlayback();
      dom.searchPanel.hidden = false;
      indexTimer = setInterval(pollSearchIndex, 400);
      document.querySelector(".app").inert = true;
      dom.searchInput.value = search.text;
      rebuildLocations();
      const scope = search.fixedScope ? search.scope : search.scope === null ? null : activePane()?.path ?? "";
      if (scope !== search.scope) switchSearchScope(scope);
      else {
        renderSearch();
        requestSearch({ preserve: true });
      }
    }
    dom.searchInput.focus();
    dom.searchInput.select();
  }
  function closeSearch() {
    if (!searchOpen()) return;
    clearInterval(indexTimer);
    cancelFuzzyWait?.();
    searchComposing = false;
    lastSearchEdit = -Infinity;
    searchFilters.dismiss();
    search.text = dom.searchInput.value.trim();
    ++search.epoch;
    searchPending = null;
    clearTimeout(searchTimer);
    dom.searchResults.inert = dom.searchStatus.inert = false;
    dom.searchResults.setAttribute("aria-busy", "false");
    dom.searchPanel.hidden = true;
    document.querySelector(".app").inert = false;
    scheduleThumbnails();
    activePane()?.viewport?.focus({ preventScroll: true });
    updateStatus();
  }
  async function locateSearchItem(item, newTab = false) {
    const folder = item && parentOf(item.path);
    if (!folder) return;
    const pane = newTab ? addTab(folder, (item.reveal || (item.attributes & 2)) ? item.path : null)?.left : activePane();
    if (!pane) return;
    closeSearch();
    if (newTab) {
      // addTab starts browsing as soon as its pane is mounted.
      try { await pane.io; } catch { return; }
    } else {
      clearTimeout(filterTimer);
      if (same(folder, pane.path)) pane.filter = dom.filter.value = "";
      if (!await browse(pane, folder, { reset: true, skipReveal: true, refresh: true, recordVisit: true })) return;
    }
    if (pane !== activePane() || !same(folder, pane.path) || pane.key === null) return;
    if (!await revealPath(pane, item.path) && pane === activePane() && same(folder, pane.path))
      toast(t("未在该目录中找到目标，文件可能已移动。", "The item was not found in this folder. It may have moved."));
  }

  // Mirror SearchTerms::parse: quotes group whitespace, and each word
  // can start with a type filter, even after another search term.
  function searchParts(text) {
    const words = [];
    let kind = "", highlight = "";
    for (const [raw] of text.matchAll(/(?:[^\s"]|"[^"]*"?)+/gu)) {
      const word = raw.replaceAll('"', "");
      const prefix = word.match(/^(file:|folder:)/i)?.[0].toLowerCase() || "";
      if (prefix) kind = kind === "" || kind === prefix ? prefix : null;
      const value = word.slice(prefix.length);
      if (!value) continue;
      if (!highlight && !/^(ext:|size:|\*\.)/i.test(value)) highlight = value;
      // Strip only the type prefix. Keep quotes around phrases and all
      // other operators when replacing the current type with a button.
      words.push(!prefix ? raw : raw.includes('"') ? '"' + value + '"' : value);
    }
    return { kind, highlight, withoutKind: words.join(" ") };
  }
  const searchFilters = window.createSearchFilters({
    byId, el, button, glyph, input:dom.searchInput,
    getKind: text => searchParts(text).kind,
    // Coalesce rapid multi-select clicks just like typing a name.
    change: searchNow
  });

  function rebuildLocations() {
    const control = byId("searchRoot");
    const title = t("选择驱动器或目录", "Choose a drive or folder");
    control.title = control.parentNode.title = title;
    control.setAttribute("aria-label", title);
    control.replaceChildren(new Option(title, ""));
    control.firstChild.disabled = true;
    const locations = state.locations.filter(p => ["systemDrive","drive"].includes(p.kind));
    for (const [heading, entries] of [[t("驱动器", "Drives"), locations],[t("常用位置", "Favorites"), state.favorites]]) {
      if (!entries.length) continue;
      const group = document.createElement("optgroup");
      group.label = heading;
      for (const entry of entries) {
        const opt = new Option(placeName(entry), entry.path);
        opt.title = entry.path;
        group.append(opt);
      }
      control.append(group);
    }
    control.append(new Option(t("选择其他目录…","Browse for a folder…"), "pick"));
    control.selectedIndex = 0;
  }

  byId("searchRoot").addEventListener("change",async event => {
    const control = event.target;
    let path = control.value;
    control.selectedIndex = 0;
    if (path === "pick") {
      try { path = await rpc("pick_folder",{path:search.scope || activePane()?.path || ""}); }
      catch(error){report(error);return;}
    }
    if (path && searchOpen()) switchSearchScope(path,true);
  });

  function switchSearchScope(scope, fixed = false) {
    if (search.scope === scope && search.fixedScope === fixed) return;
    search.fixedScope = fixed;
    // A narrower query must not leave a stale row available to Enter, drag
    // or preview while the replacement query is in flight.
    search.scope = scope;
    search.covered = true;
    search.offset = search.total = 0;
    search.more = false;
    search.items = [];
    search.selected.clear();
    search.cursor = search.anchor = -1;
    dom.searchResults.replaceChildren();
    syncSearchSelection();
    requestSearch();
    dom.searchInput.focus();
  }
  // The cheap literal query is never delayed by the fallback. A new search
  // resolves the old wait immediately, including any Enter key awaiting it.
  const fuzzyDelay = 200;
  let cancelFuzzyWait;
  function waitForFuzzy() {
    return new Promise(resolve => {
      const finish = run => {
        clearTimeout(timer);
        cancelFuzzyWait = null;
        resolve(run);
      };
      const timer = setTimeout(() => finish(true), fuzzyDelay);
      cancelFuzzyWait = () => finish(false);
    });
  }
  const matchMode = byId("searchMatchMode");
  const matchHint = byId("matchHint");
  function matchOptions() {
    const modes = [
      ["literal", t("文件名", "Filename")],
      ["pinyin", t("拼音", "Pinyin")]
    ];
    matchMode.replaceChildren(...modes.map(([id,name]) => new Option(name,id)));
    matchMode.setAttribute("aria-label", t("文件名匹配方式", "Filename matching"));
    matchMode.value = state.prefs.matchMode;
  }
  onChange(matchOptions);
  function matchDescription() {
    return state.prefs.matchMode === "pinyin"
      ? t("输入全拼或首字母，例如 qingyu、qy", "Type pinyin or initials, e.g. qingyu or qy")
      : t("先查文件名，找不到时自动显示模糊搜索结果", "Search filenames first. Show fuzzy results if nothing matches.");
  }
  matchMode.addEventListener("change", () => {
    state.prefs.matchMode = matchMode.value;
    save();
    search.offset = 0;
    dom.searchInput.focus();
    requestSearch();
  });
  function showMatchHint(result) {
    const word = result.suggestion;
    const near = result.matchKinds?.some(k=>k==="subsequence" || k==="similar");
    matchHint.replaceChildren();
    matchHint.hidden = !near;
    if (!near) return;
    matchHint.append(glyph("search"), el("strong", "match-title", t("模糊搜索结果", "Fuzzy search results")));
    if (word) {
      matchHint.append(el("span", "", t("你要找的是", "Did you mean")));
      const suggestion = button(word, "match-correction");
      suggestion.title = t("用此名称重新搜索，保留其他筛选", "Search this name and keep other filters");
      suggestion.addEventListener("click", () => {
        const term = searchParts(search.text).highlight;
        const corrected = search.text.split(/(\s+)/u).map(part => {
          const prefix = part.match(/^(file:|folder:)/i)?.[0] || "";
          return part.slice(prefix.length) === term ? prefix + word : part;
        }).join("");
        setSearchQuery(corrected);
      });
      matchHint.append(suggestion);
    }
    matchHint.append(el("span", "match-explainer", result.limited
      ? t("仅显示部分近似结果", "Showing a subset of close matches")
      : t("请核对文件名", "Check filenames before opening")));
  }

  function syncSearchTools() {
    byId("clearSearch").hidden = !dom.searchInput.value;
    matchMode.title = matchDescription();
    dom.searchInput.placeholder = state.prefs.matchMode === "literal"
      ? t("搜索文件名，或直接选择筛选条件", "Search filenames or pick filters") : matchMode.title;
    const local = search.scope !== null;
    byId("searchRoot").parentElement.classList.toggle("sf-active",search.fixedScope);
    const all = byId("searchScopes").querySelector('[data-scope="all"]');
    const folder = byId("searchScopes").querySelector('[data-scope="folder"]');
    byId("searchScopes").setAttribute("aria-label", t("搜索范围", "Search scope"));
    all.lastElementChild.textContent = t("全盘", "All drives");
    folder.lastElementChild.textContent = t("当前目录及子目录", "Folder + subfolders");
    all.setAttribute("aria-pressed", String(!local));
    folder.setAttribute("aria-pressed", String(local && !search.fixedScope));
    folder.title = activePane()?.path ?? "";
    folder.disabled = !folder.title;
    byId("searchLocation").hidden = !local;
    byId("searchScopePath").textContent = byId("searchLocation").title = search.scope ?? "";
    dom.searchPanel.setAttribute("aria-label", t("文件搜索", "File search"));
    dom.searchInput.setAttribute("aria-label", local
      ? t("搜索当前目录及子目录", "Search this folder and its subfolders")
      : t("全盘搜索文件名", "Search all drives by name"));
    searchFilters.sync();
    const status = byId("indexStatus");
    const preparing = search.preparingMatch && state.prefs.matchMode === "pinyin";
    status.textContent = status.title = preparing ? t("正在补充拼音索引…", "Preparing the pinyin index…") : search.status;
    status.dataset.building = search.building;
  }
  function syncSearchSelection() {
    queueContext();
    const count = search.selected.size;
    const total = search.items.length;
    const row = dom.searchResults.children[search.cursor];
    dom.searchResults.querySelector(".current")?.classList.remove("current");
    if (row?.id) {
      row.classList.add("current");
      dom.searchResults.setAttribute("aria-activedescendant", row.id);
    } else dom.searchResults.removeAttribute("aria-activedescendant");
    dom.searchStatus.hidden = !total && !search.offset;
    const start = fmtInt.format(search.offset + 1), end = fmtInt.format(search.offset + total);
    const range = search.offset || search.more ? start + "–" + end : end;
    byId("searchCount").textContent = (total ? quantity(total + search.offset, "item", range) : t("本页无结果", "No results on this page")) +
      (count > 1 ? "　" + selectedCount(count) : "");
    byId("searchPrev").disabled = !search.offset;
    byId("searchNext").disabled = !search.more;
    byId("searchPrev").parentElement.style.visibility = search.offset || search.more ? "" : "hidden";
    byId("searchLocate").disabled = byId("searchOpen").disabled = count !== 1;
    api.picker?.searchUpdated();
  }
  function requestSearch(options) {
    if (!searchOpen() || searchComposing) return;
    cancelFuzzyWait?.();
    clearTimeout(searchTimer);
    const job = searchPending = { epoch: ++search.epoch };
    job.done = runSearch(job.epoch, options);
    return job.done;
  }
  async function runSearch(epoch, { preserve = false } = {}) {
    const query = dom.searchInput.value.trim();
    if (!preserve) matchHint.hidden = true;
    const filters = searchFilters.payload();
    api.picker?.constrain(filters);
    const hasCriteria = !!query || Object.keys(filters).length > 0;
    search.hasCriteria = hasCriteria;
    search.showModified = filters.modifiedFrom != null || filters.modifiedBefore != null;
    preserve = preserve && query === search.text && search.items.length > 0;
    search.text = query;
    dom.searchResults.setAttribute("aria-busy", "true");
    syncSearchTools();
    if (!preserve || !hasCriteria) {
      search.selected.clear();
      search.anchor = search.cursor = -1;
      search.items = [];
      search.more = false;
      dom.searchResults.scrollTop = 0;
      if (!hasCriteria) {
        search.offset = 0;
        renderSearch();
      } else {
        dom.searchResults.inert = true;
        dom.searchStatus.inert = true;
        searchTimer = setTimeout(() => renderSearch(t("正在搜索…", "Searching…")), 140);
      }
    }
    let read;
    try {
      // The native index has one reader. Leave intermediate edits here instead
      // of letting stale searches queue behind a slow query on worker threads.
      if (hasCriteria && searchRead) {
        await searchRead.catch(() => {});
        if (epoch !== search.epoch) return;
      }
      const args = {
        action: hasCriteria ? "search" : "status", query, filters, matchMode: state.prefs.matchMode,
        scope: search.scope, offset: search.offset, limit: searchLimit, showHidden: state.prefs.showHidden,
        showProtected: state.prefs.showProtected, includeCount: false, slot: "search"
      };
      read = rpc("search", args);
      if (hasCriteria) searchRead = read;
      let result = await read;
      if (epoch !== search.epoch || !result) return;
      if (args.matchMode === "literal" && args.offset === 0 && result.scopeCovered !== false &&
          result.canSuggest && !result.items?.length && !result.hasMore) {
        // Reuse the exact same scope, flags and filters. Keep the UI pending
        // until the second pass completes instead of flashing "no results".
        searchRead = null;
        if (!await waitForFuzzy() || epoch !== search.epoch || !searchOpen() || searchComposing) return;
        read = searchRead = rpc("search", { ...args, fuzzyFallback: true });
        result = await read;
        if (epoch !== search.epoch || !result) return;
      }
      search.status = result.status || "";
      search.covered = result.scopeCovered !== false;
      search.version = result.version;
      search.building = result.building;
      search.more = !!result.hasMore;
      search.limited = result.limited;
      search.preparingMatch = result.preparingMatch;
      showMatchHint(result);
      const items = Array.isArray(result.items) ? result.items.map((item,index) => ({ ...item,
        matchKind: result.matchKinds?.[index] || "name",
        extension: item.isDir || !item.name.includes(".") ? "" : item.name.split(".").pop(), modified: item.modifiedUnixMs })).filter(item=>!api.picker||api.picker.matches(item)) : [];
      const cursor = search.items[search.cursor]?.path, anchor = search.items[search.anchor]?.path;
      const unchanged = preserve && items.length && items.length === search.items.length &&
        items.every((item, index) => item.matchKind === search.items[index].matchKind && item.path === search.items[index].path && item.isDir === search.items[index].isDir
          && item.size === search.items[index].size && item.modified === search.items[index].modified);
      search.items = items;
      search.total = search.offset + items.length;
      if (preserve) {
        search.selected = new Map(items.filter(item => search.selected.has(item.path)).map(item => [item.path, item]));
        search.cursor = items.findIndex(item => item.path === cursor);
        search.anchor = items.findIndex(item => item.path === anchor);
      } else if (items.length && !["similar","subsequence"].includes(items[0].matchKind)) {
        search.cursor = search.anchor = 0;
        search.selected.set(items[0].path, items[0]);
      }
      if (unchanged) { syncSearchTools(); syncSearchSelection(); }
      else renderSearch();
      return true;
    } catch (error) {
      if (epoch !== search.epoch) return;
      search.selected.clear();
      search.items = [];
      search.more = false;
      search.anchor = search.cursor = -1;
      renderSearch(error.message);
    } finally {
      if (searchRead === read) searchRead = null;
      if (epoch === search.epoch) {
        clearTimeout(searchTimer);
        searchPending = null;
        dom.searchResults.inert = dom.searchStatus.inert = false;
        dom.searchResults.setAttribute("aria-busy", "false");
      }
    }
  }
  function renderSearch(message) {
    const fragment = document.createDocumentFragment();
    if (message || !search.items.length) {
      matchHint.hidden = true;
      const empty = el("div", "search-empty");
      if (!message && search.hasCriteria && !search.covered) {
        empty.textContent = search.building
          ? t("正在建立索引，暂时还未收录此目录。", "The index is updating. This folder is not indexed yet.")
          : t("此目录未被本机索引收录。可切换到全盘，搜索已收录的位置。", "This folder is not indexed. Switch to All drives to search indexed locations.");
      } else if (message || search.hasCriteria) {
        empty.textContent = message || (search.building ? t("索引正在更新，暂时没有匹配项。", "The index is updating. No matches yet.") : t("没有匹配的文件或文件夹。", "No matching files or folders."));
      }
      if (!message && search.hasCriteria && search.covered && search.limited) {
        empty.append(el("span","match-explainer",t("近似查找范围有限，试试更长的关键词。","Fuzzy search is bounded. Try a longer term.")));
      }
      if (!message && search.hasCriteria && search.covered && searchFilters.canReset()) {
        const reset = button(search.text
          ? t("清空筛选，保留搜索词", "Reset filters and keep search text")
          : t("清空筛选", "Reset filters"), "tool-button sf-reset-empty");
        reset.addEventListener("click", searchFilters.resetAll);
        empty.append(reset);
      }
      fragment.append(empty);
    } else {
      const term = searchParts(search.text).highlight;
      const match = term && new RegExp(term.replace(/[.*+?^$(){}|[\]\\]/g, "\\$&"), "iu");
      search.items.forEach((item, index) => {
        const row = el("div", "search-row");
        row.dataset.position = index;
        row.id = "search-result-" + index;
        row.title = item.path;
        row.setAttribute("role", "option");
        row.setAttribute("aria-selected", String(search.selected.has(item.path)));
        const name = nameOf(item);
        const label = el("span", "search-name", name);
        const hit = match && match.exec(name);
        if (hit) label.replaceChildren(name.slice(0, hit.index), el("mark", "", hit[0]), name.slice(hit.index + hit[0].length));
        if (item.matchKind !== "name") {
          const reason = item.matchKind === "pinyin" ? t("拼音", "Pinyin") :
            item.matchKind === "subsequence" ? t("间隔", "Gaps") : t("近似", "Similar");
          label.prepend(el("span", "match-tag", reason));
          row.title = reason + " · " + item.path;
        }
        const size = el("span", "search-size", item.isDir ? "—" : formatSize(item.size));
        if (!item.isDir) size.title = quantity(item.size, "byte");
        row.append(fileIcon(item), label, el("span", "search-path", parentOf(item.path) || item.path));
        if (search.showModified) {
          const modified = el("span", "search-modified", date(item));
          modified.title = t("修改时间", "Modified") + " · " + modified.textContent;
          row.append(modified);
        }
        row.append(size);
        fragment.append(row);
      });
    }
    dom.searchResults.classList.toggle("with-date",!!search.showModified);
    dom.searchResults.hidden = !message && !search.hasCriteria && !search.items.length;
    dom.searchResults.replaceChildren(fragment);
    syncSearchTools();
    syncSearchSelection();
    scheduleIcons();
  }

  async function changeLanguage(language) {
    if (!choices().some(([code]) => code === language) || language === state.prefs.language) return;
    const pack = await rpc("language", { language });
    state.prefs.language = language;
    setLanguage(pack);
    for (const page of [...pages.values()]) {
      if (!page.mutating()) mountPage(page.tab, page.kind, page.build);
    }
    renderTabs();
    applyAppearance();
    setupViewShortcuts();
    for (const tab of state.tabs) {
      const close = tabNodes.get(tab.id)?.querySelector(".tab-close");
      if (close) {
        close.title = t("关闭标签页", "Close tab");
        close.setAttribute("aria-label", close.title);
      }
      for (const pane of [tab.left, tab.right]) {
        if (!pane.ui) continue;
        const columns = new Map(headerColumns());
        for (const col of pane.ui.head.children) col.textContent = columns.get(col.dataset.column);
        pane.viewport.setAttribute("aria-label", t("文件列表", "File list"));
        if (pane.error) {
          pane.error = "";
          if (pane.viewport.isConnected) browse(pane, pane.path);
        }
        queueRows(pane);
      }
    }
    for (const grip of document.querySelectorAll(".resize-handle"))
      grip.title = t("拖动调整宽度，双击恢复默认", "Drag to resize. Double-click to reset.");
    dom.toast.hidden = true;
    renderChrome();
    renderSidebar();
    paintPreview(true);
    search.status = "";
    if (searchOpen()) { rebuildLocations(); requestSearch({ preserve: true }); }
    await saveNow();
  }

  let sessionReady = false, settingsError = "";
  function sessionSnapshot() {
    // A desktop Bin tab has a backing folder for Back. Do not save an
    // extra Desktop directory into an existing window's startup session.
    const current = currentTab();
    const transient = tab => tab?.binOrigin && pageFor(tab)?.kind === 'recycleBin';
    const tabs = state.tabs.filter(tab => !transient(tab));
    const active = transient(current) ? current.binOrigin : state.activeTab;
    return { prefs: state.prefs, favorites: state.favorites,
      tabs: tabs.map(tabSnapshot), active: Math.max(0, tabs.findIndex(tab => tab.id === active)) };
  }
  function save() {
    if (!sessionReady || settingsError || !state.tabs.length) return;
    // Coalesce synchronous updates, then submit before the next task. Do
    // not leave the last tab/appearance change behind a debounce timer.
    if (saveQueued) return;
    saveQueued = true;
    queueMicrotask(() => { if (saveQueued) void saveNow(); });
  }
  function saveNow({ propagateError = false } = {}) {
    saveQueued = false;
    if (!sessionReady || !state.tabs.length) return Promise.resolve();
    const saved = settingsError ? Promise.reject(new Error(settingsError)) : rpc("save_state", sessionSnapshot());
    return propagateError ? saved : saved.catch(report);
  }
  // A Windows close request can arrive while an edit is still being saved.
  // Return the current state synchronously, while the WebView is still alive.
  window.qingyuBeforeClose = () => {
    saveQueued = false;
    return sessionReady && !settingsError && state.tabs.length ? sessionSnapshot() : null;
  };
  function protectSettings(message) {
    settingsError = message;
    const alert = button("", "settings-readonly");
    alert.title = message;
    alert.addEventListener("click", () => toast(message, true));
    const label = () => { alert.textContent = t("设置只读", "Read-only settings"); };
    onChange(label);
    label();
    byId("status").after(alert);
    toast(message, true);
  }
  function focusAddress() { dom.address.focus(); dom.address.select(); }
  // Each window owns its snapshot. Publish once at startup and coalesce
  // bursts of list or selection updates without polling idle windows.
  let contextTimer = 0, contextDirty = false, contextPending = false, contextRetries = 0;
  function windowSnapshot() {
    const active = activePane(), current = currentTab();
    const describe = pane => ({
      path:pane.path,ready:pane.key!==null && !pane.loading && !pane.error,
      selection:[...pane.selected.keys()],selectionCount:pane.selected.size,truncated:false
    });
    const tabs=state.tabs.map(tab=>{
      const pane=tab[visibleSide(tab)];
      const page = pageFor(tab);
      if (page) return {id:tab.id, title:page.title, path:null, active:tab===current,
        activePane:"left", left:null, right:null, split:false, view:page.kind,
        panes:{left:{path:null,ready:false,selection:[],selectionCount:0,truncated:false},right:null}};
      return {id:tab.id,title:basename(pane.path),path:pane.path,active:tab===current,activePane:visibleSide(tab),
        left:tab.left.path,right:tab.split?tab.right.path:null,split:tab.split,
        panes:{left:describe(tab.left),right:tab.split?describe(tab.right):null}};
    });
    const page = !searchOpen() && pageFor();
    const picked=page?[]:selection().map(item=>item.path);
    const snapshot={schema:2,path:page?null:(active?.path??null),view:page?page.kind:searchOpen()?"search":"directory",
      activeTab:state.tabs.indexOf(current),activeTabId:current?.id??null,activePane:page?"left":visibleSide(current)??null,
      ready:!page && !!active && active.key!==null && !active.loading && !active.error,
      tabs,selection:picked,selectionCount:picked.length,truncated:false};
    // The active pane's selection is already stored at the top level.
    if(current && !page && !searchOpen()) delete tabs[snapshot.activeTab].panes[visibleSide(current)].selection;
    if(new TextEncoder().encode(JSON.stringify(snapshot)).length>1000000) {
      const groups=[snapshot,...tabs.flatMap(t=>[t.panes.left,t.panes.right])].filter(p=>p?.selection?.length)
        .map(p=>({p,n:new TextEncoder().encode(JSON.stringify(p.selection)).length})).sort((a,b)=>b.n-a.n);
      let excess=new TextEncoder().encode(JSON.stringify(snapshot)).length-990000;
      for(const {p,n} of groups){
        if(excess<=0) break;
        p.selection=[];p.truncated=true;excess-=n-2;
      }
      if(current && !page && !searchOpen()) tabs[snapshot.activeTab].panes[visibleSide(current)].truncated=snapshot.truncated;
    }
    return snapshot;
  }
  function queueContext() {
    if (!sessionReady) return;
    contextDirty = true;
    if (!contextPending && !contextTimer) contextTimer = setTimeout(publishContext, 16);
  }
  async function publishContext() {
    clearTimeout(contextTimer);
    contextTimer = 0;
    if (!sessionReady || !contextDirty || contextPending) return;
    contextPending = true;
    contextDirty = false;
    try {
      await rpc("window_context", { snapshot: windowSnapshot() });
      contextRetries = 0;
    } catch (error) {
      // Native failures invalidate the old view. Retry with the latest data,
      // and remain available for subsequent events even after a busy startup.
      if (contextRetries < 3) {
        contextDirty = true;
        contextTimer = setTimeout(publishContext, 100 * (4 ** contextRetries++));
      } else if (contextRetries === 3) {
        ++contextRetries;
        report(error);
      }
    } finally {
      contextPending = false;
      if (contextDirty && !contextTimer) queueContext();
    }
  }
  window.addEventListener("blur", publishContext);
  const api = window.Qingyu = { rpc, toast, state, fileIcon, scheduleIcons, searchPane: search, locateSearchItem, setTheme, toggleSidebar, activePane, otherPane, selection, navigate, refresh, open, addTab, closeTab,
    currentTab, switchTab, cycleTab, reopenTab, sortBy, get headerColumns() { return headerColumns(); }, changeLanguage, revealPath, isPinned, same, toggleSplit, togglePreview, viewMode, setViewMode, showSearch, closeSearch, searchOpen, save, saveNow, renderSidebar, select, selectAll,
    pageFor, pageOfKind, showPage, leavePage, dropTarget,
    layoutShelf(visible) {
      const panel = byId("shelfDialog");
      panel.hidden = byId("shelfWidth").hidden = !visible;
      if (visible) dom.preview.hidden = byId("previewWidth").hidden = true;
      renderPanes();
      api.renderLocation();
      if (visible) transition(panel, "translateX(6px)");
      else focusDirectory(activePane());
      queueContext();
    },
    renderLocation() {
      renderTabs(); renderSidebar(); renderChrome();
      if (!pageFor()) paintPreview();
    },
    moveSelection, history, up, focusAddress, formatSize, typeOf, parentOf, basename, repaint: () => {
      for (const pane of [currentTab()?.left, currentTab()?.right].filter(Boolean)) queueRows(pane);
      renderChrome(); paintPreview(); renderSidebar();
    } };
  document.addEventListener("click", e => {
    const control = e.target.closest("[data-action]");
    if (!control || control.disabled) return;
    const name = control.dataset.action;
    const native = { newTab: () => addTab(), back: () => history(-1), forward: () => history(1), up,
      refresh: () => refresh(), split: toggleSplit, preview: togglePreview, search: showSearch, closeSearch,
      clearFilter, sidebar: toggleSidebar,
      theme: () => setTheme(document.documentElement.classList.contains("dark") ? "light" : "dark"),
      copyAddress: () => rpc("copy_text", { text: activePane().path }).then(() => toast(t("已复制当前目录路径", "Folder path copied"))).catch(report) };
    if (native[name]) native[name]();
    else api.action?.(name, control, e);
  });
  dom.address.addEventListener("focus", () => dom.address.select());
  dom.addressForm.addEventListener("mousedown", event => {
    if (event.button !== 0 || document.activeElement === dom.address) return;
    if (event.target !== dom.address && event.target !== dom.addressForm && !event.target.closest(".address-icon")) return;
    // Prevent the first mouse press from collapsing the focus selection.
    // Subsequent clicks and drags keep the input's native editing behavior.
    event.preventDefault();
    dom.address.focus();
  });
  dom.addressForm.querySelector(".address-go").addEventListener("mousedown", event => event.preventDefault());
  dom.addressForm.addEventListener("submit", e => { e.preventDefault(); navigate(dom.address.value); dom.address.blur(); });
  dom.address.addEventListener("keydown", e => {
    if (!e.isComposing && e.key === "Escape") {
      dom.address.value = activePane()?.path || "";
      activePane()?.viewport.focus({ preventScroll: true });
    }
  });
  function clearFilter() {
    clearTimeout(filterTimer);
    const pane = activePane();
    dom.filter.value = "";
    if (!pane) return;
    if (pane.filter) {
      pane.filter = "";
      browse(pane, pane.path, { reset: true });
    }
    pane.viewport.focus({ preventScroll: true });
  }
  dom.filter.addEventListener("keydown", event => {
    if (event.isComposing) return;
    if (event.key === "Escape") { event.preventDefault(); clearFilter(); }
    if (event.key === "Enter") { event.preventDefault(); activePane()?.viewport.focus({ preventScroll: true }); }
  });
  dom.filter.addEventListener("input", e => {
    if (e.isComposing) return;
    filterNow();
  });
  dom.filter.addEventListener("compositionend", filterNow);
  function filterNow() {
    const pane = activePane();
    if (!pane) return;
    clearTimeout(filterTimer);
    const filter = dom.filter.value, epoch = pane.epoch;
    filterTimer = setTimeout(() => {
      if (pane.epoch !== epoch || pane !== activePane()) return;
      pane.filter = filter;
      browse(pane, pane.path, { reset: true });
    }, 70);
  }
  dom.searchInput.addEventListener("compositionstart", () => {
    if (!searchOpen()) return;
    // A timer from the preceding keystroke would read the uncommitted IME text.
    searchComposing = true;
    invalidateSearch();
  });
  dom.searchInput.addEventListener("input", event => {
    if (!event.isComposing && searchPending?.committed !== dom.searchInput.value) searchNow();
  });
  dom.searchInput.addEventListener("compositionend", () => {
    searchComposing = false;
    searchNow(true);
  });
  document.addEventListener("keydown", event => {
    if (!searchOpen() || event.isComposing || event.defaultPrevented || event.key !== "Escape" ||
        document.querySelector("dialog:modal")) return;
    if (searchFilters.escape()) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  },true);
  function invalidateSearch() {
    cancelFuzzyWait?.();
    matchHint.hidden = true;
    clearTimeout(searchTimer);
    ++search.epoch;
    search.offset = 0;
    searchPending = { epoch: search.epoch };
    dom.searchResults.setAttribute("aria-busy", "true");
    search.selected.clear();
    search.items = [];
    search.anchor = search.cursor = -1;
    dom.searchResults.inert = dom.searchStatus.inert = true;
  }
  function searchNow(committed = false) {
    if (!searchOpen() || searchComposing) return;
    const now = performance.now();
    const delay = committed ? 0 : searchRead || now - lastSearchEdit < 90 ? 70 : 24;
    lastSearchEdit = now;
    invalidateSearch();
    // Some IMEs emit a final input with the same value after compositionend.
    if (committed) searchPending.committed = dom.searchInput.value;
    syncSearchTools();
    searchTimer = setTimeout(() => requestSearch(), delay);
  }
  function setSearchQuery(query) {
    dom.searchInput.value = query;
    dom.searchInput.focus();
    dom.searchInput.setSelectionRange(query.length, query.length);
    search.offset = 0;
    requestSearch();
  }
  byId("clearSearch").addEventListener("click", () => setSearchQuery(""));
  for (const button of byId("searchScopes").querySelectorAll("[data-scope]")) {
    button.addEventListener("click", () => {
      switchSearchScope(button.dataset.scope === "all" ? null : activePane()?.path ?? "");
      dom.searchInput.focus();
    });
  }
  for (const button of dom.searchPanel.querySelectorAll("[data-kind]")) {
    button.addEventListener("click", () => {
      const parsed = searchParts(dom.searchInput.value);
      const selected = button.dataset.kind;
      if (parsed.kind !== "") {
        searchFilters.setKind("");
        setSearchQuery((selected ? selected + " " : "") + parsed.withoutKind);
      } else {
        searchFilters.setKind(selected);
        search.offset = 0;
        requestSearch();
        dom.searchInput.focus();
      }
    });
  }
  async function turnSearchPage(step) {
    search.offset = Math.max(0, search.offset + step * searchLimit);
    if (await requestSearch()) dom.searchResults.focus({ preventScroll: true });
  }
  byId("searchPrev").addEventListener("click", () => turnSearchPage(-1));
  byId("searchNext").addEventListener("click", () => turnSearchPage(1));
  byId("searchLocate").addEventListener("click", event => locateSearchItem(selection(search)[0], event.shiftKey).catch(report));
  byId("searchOpen").addEventListener("click", () => api.picker ? api.picker.fromSearch() : open(selection(search)[0]));
  dom.searchResults.addEventListener("click", e => {
    const row = e.target.closest("[data-position]");
    if (row) select(search, search.items[+row.dataset.position], e, +row.dataset.position);
  });
  dom.searchResults.addEventListener("dblclick", e => {
    const row = e.target.closest("[data-position]");
    if (row) open(search.items[+row.dataset.position]);
  });
  dom.searchResults.addEventListener("contextmenu", e => {
    e.preventDefault();
    const row = e.target.closest("[data-position]") || (e.target === dom.searchResults && dom.searchResults.querySelector(".current"));
    if (!row) return;
    const item = search.items[+row.dataset.position];
    if (item && !search.selected.has(item.path)) select(search, item, {}, +row.dataset.position);
    api.context?.(e, search, item);
  });
  dom.searchPanel.addEventListener("click", e => { if (e.target === dom.searchPanel) closeSearch(); });
  dom.searchInput.addEventListener("keydown", async e => {
    if (e.defaultPrevented || searchComposing || e.isComposing || e.keyCode === 229 || e.repeat) return;
    const cmd = window.FileSkiffShortcuts.action(e);
    const locate = cmd === "locate" || cmd === "locateNew";
    if (e.metaKey || e.getModifierState?.("AltGraph") || (e.ctrlKey && !e.altKey && !e.shiftKey && /^[acvxyz]$/i.test(e.key))) return;
    // Keep native editing intact. Only modified keys or function keys may
    // reveal a result while the user is still typing the query.
    if (locate && !e.ctrlKey && !e.altKey && !/^F\d+$/.test(e.key) && e.key !== "Enter") return;
    if (!locate && (e.altKey || e.ctrlKey || !["ArrowUp", "ArrowDown", "Enter"].includes(e.key))) return;
    e.preventDefault();
    const hadCursor = search.cursor >= 0;
    // Flush a pending debounce once. An in-flight query already owns the
    // reader, so wait for it instead of submitting the same SQL again.
    if (searchPending) {
      if (!searchPending.done) requestSearch();
      const job = searchPending;
      if (!job || job.handlingKey) return;
      job.handlingKey = true;
      if (!await job.done || job.epoch !== search.epoch || document.activeElement !== dom.searchInput) return;
    }
    if (!searchOpen() || !search.items.length) return;
    if (locate || e.key === "Enter") {
      if (search.cursor < 0 && ["similar","subsequence"].includes(search.items[0].matchKind)) {
        select(search, search.items[0], {}, 0);
        return;
      }
      const item = search.items[search.cursor] || search.items[0];
      if (locate) locateSearchItem(item, cmd === "locateNew").catch(report);
      else open(item);
      return;
    }
    const cursor = hadCursor ? search.cursor : -1;
    const last = search.items.length - 1;
    const index = e.key === "ArrowUp" ? (cursor > 0 ? cursor - 1 : last) : Math.min(last, cursor + 1);
    dom.searchResults.focus({ preventScroll: true });
    select(search, search.items[index], { shiftKey: e.shiftKey }, index);
    dom.searchResults.children[index]?.scrollIntoView({ block: "nearest" });
  });
  dom.searchResults.addEventListener("keydown", e => {
    if (e.isComposing || e.altKey || e.metaKey || e.ctrlKey || !search.items.length) return;
    if (e.key === "Home" || e.key === "End" || e.key === "PageDown" || e.key === "PageUp") {
      e.preventDefault();
      const page = Math.max(1, Math.floor(dom.searchResults.clientHeight / dom.searchResults.firstElementChild.offsetHeight) - 1);
      const distance = { Home: -searchLimit, End: searchLimit, PageDown: page, PageUp: -page }[e.key];
      moveSelection(distance, e.shiftKey);
    }
  });
  document.addEventListener("keydown", e => {
    if (e.defaultPrevented || e.isComposing || editTarget(e.target) || e.target.closest?.(".preview-player") ||
      floating() || pageFor() || searchOpen() || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === "Escape") {
      if (gesture) finishGesture(null, false);
      else if (activePane()?.filter) clearFilter();
      else if (activePane()) clearSelection(activePane());
    }
  });
  window.addEventListener("pagehide", () => { if (saveQueued && !settingsError) saveNow(); });

  // The native controller routes a command to one HWND. Recompute the tab
  // choice here so a preceding command can never invalidate the routing plan.
  function commandError(code, message, safe = false) {
    return Object.assign(new Error(message), {code, safe});
  }
  function navigationPlan(req) {
    if (req.recycleBin) {
      const existing = pageOfKind('recycleBin')?.tab;
      if (existing && state.tabs.includes(existing)) return [{tab:existing,side:visibleSide(existing)}];
      const tab = tabObject(req.targets[0].folder);
      tab.binOrigin = state.activeTab;
      return [{tab,side:'left'}];
    }
    const named = req.tab ? state.tabs.find(t => t.id === req.tab) : null;
    if (req.tab && !named) throw commandError('tab_not_found', 'Tab no longer exists.', true);
    const preferred = named || currentTab();
    if (req.pane === 'right' && !preferred?.split)
      throw commandError('invalid_argument', 'The target tab has no right pane.', true);
    const tabs = preferred ? [preferred, ...state.tabs.filter(t => t !== preferred)] : [];
    if (!req.targets.length) {
      if (!preferred) throw commandError('not_ready','No active tab.',true);
      return [{tab:preferred,side:req.pane || visibleSide(preferred)}];
    }
    if (req.split) {
      const tab = tabObject(req.targets[0].folder);
      tab.split = true;
      tab.right = makePane(tab.id+'r',req.targets[1].folder);
      return [{tab,side:'left',target:req.targets[0]},{tab,side:'right',target:req.targets[1]}];
    }
    const used = new Set();
    return req.targets.map(target => {
      let tab = (named || req.pane) ? preferred : null;
      let side = req.pane || visibleSide(tab);
      if (!tab && !req.newTab) {
        for (const existing of tabs) {
          if (used.has(existing) || pageFor(existing)) continue;
          const match = (splitVisible(existing) ? [existing.active, existing.active==='left'?'right':'left'] : ['left'])
            .find(s => same(existing[s].path,target.folder));
          if (match) { tab=existing; side=match; break; }
        }
      }
      if (!tab) {tab=tabObject(target.folder);side='left';}
      used.add(tab);
      return {tab,side,target};
    });
  }
  async function executeNavigation(req) {
    const plan = navigationPlan(req);
    const extra = [...new Set(plan.map(op=>op.tab))].filter(t=>!state.tabs.includes(t));
    if(state.tabs.length+extra.length>MAX_TABS)
      throw commandError('tab_limit','The window has reached its tab limit.',true);
    const first=plan[0], foreground=!req.background || !state.tabs.length;
    if (document.querySelector('dialog:modal:not(.quick-look)') ||
        (window.QingyuPreview.isOpen() && (!foreground || !window.QingyuPreview.close())))
      throw commandError('busy','Close the current dialog or save the preview edit first.',true);
    const virtualTarget = plan.find(op => op.target && pageFor(op.tab));
    if (virtualTarget && (!foreground || virtualTarget.tab !== currentTab() || !leavePage(false)))
      throw commandError('busy', 'This tab is showing a virtual location.', true);
    if(foreground) {
      closeSearch();
      if (shelfOpen() && (req.split || req.pane === 'right')) window.FileSkiffShelf.close();
    }
    clearTimeout(filterTimer);
    state.tabs.push(...extra);
    const jobs=plan.map(op=>{
      const pane=op.tab[op.side];
      op.pane=pane;
      if (req.recycleBin) return true;
      if (!op.target) {
        if (pageFor(op.tab)) return true;
        if (pane.key!=null && !pane.loading) return true;
        if (pane.loadTask && pane.loading) return pane.loadTask;
      }
      const target=op.target || {folder:pane.path,selection:[],hidden:[]};
      pane.startup=null;
      const task=browse(pane,target.folder,{command:target,skipReveal:true,reset:true,refresh:true});
      if (desktopWarm && !sessionReady) pane.loadTask=task;
      op.epoch=pane.epoch;
      return task;
    });
    if (foreground) {
      if (!shelfOpen()) first.tab.active=first.side;
      switchTab(first.tab.id);
      if (req.recycleBin) {
        window.FileSkiffBin.show();
        if (!extra.length) pageFor(first.tab)?.refresh();
      }
    } else { renderTabs(); save(); }
    const loaded=await Promise.all(jobs);
    const results=plan.map(({tab,pane,target,side,epoch},i)=>{
      if (!target && pageFor(tab)) return {tabId:tab.id,pane:'left',path:null,view:pageFor(tab).kind,selectionCount:0,ready:true};
      if (!loaded[i] || pane.loading || pane.key===null || pane.error ||
          !state.tabs.includes(tab) || tab[side]!==pane || (epoch!==undefined && epoch!==pane.epoch) ||
          (target && !same(pane.path,target.folder)))
        throw commandError('not_ready',pane.error || 'The view changed while loading.');
      if(target && (target.selection.length!==pane.selected.size ||
         !target.selection.every(path=>pane.selected.has(path))))
        throw commandError('not_ready','The requested selection could not be confirmed.');
      if (!pane.viewport?.isConnected && pane.cursor>=0)
        pane.resume={first:pane.cursor,fraction:0,reveal:true};
      return {tabId:tab.id,pane:side,path:pane.path,selectionCount:pane.selected.size,ready:true};
    });
    if(foreground && activePane()!==first.pane)
      throw commandError('not_ready','The active tab changed.');
    if(foreground && !pageFor()) focusDirectory(first.pane);
    const preview=!!first.target?.preview;
    if(preview){
      const file=first.pane.selected.values().next().value;
      if(!file || !window.QingyuPreview.supports(file) ||
          !await window.QingyuPreview.show(file,{playMedia:!req.background}) ||
          !window.QingyuPreview.isOpen() || activePane()!==first.pane || !first.pane.selected.has(file.path))
        throw commandError('preview_failed','The requested preview could not be displayed.');
    }
    renderTabs();save();
    return {ok:true,status:'ready',safeToRetry:false,results,previewed:preview,
      tabId:first.tab.id,createdTabs:extra.map(tab=>tab.id)};
  }
  let commandChain=Promise.resolve();
  async function handleCommand(req) {
    let result;
    try {
      result=await executeNavigation(req);
    } catch(error) {
      result={ok:false,error:error.code || 'not_ready',message:error.message || String(error),safeToRetry:!!error.safe};
    }
    const reply={...result,token:req.token};
    const snapshot=windowSnapshot();
    if(result.ok && result.results.some(r=>snapshot.tabs.find(tab=>tab.id===r.tabId)?.panes[r.pane]?.truncated)){
      Object.assign(reply,{ok:false,error:'too_large',message:'Selection exceeds snapshot limit.',safeToRetry:false});
    }
    await rpc("cli_result",{reply,snapshot});
  }
  window.fileSkiffCommand=req=>{
    commandChain=commandChain.then(()=>handleCommand(req)).catch(report);
  };

  async function boot() {
    try {
      const result = await rpc("load_state");
      state.prefs.language = result.language;
      setLanguage(result.locale);
      state.about = result.about;
      window.QingyuPreview.configure(result.previewFormats);
      state.defaultPath = result.path;
      const old = result.state || {};
      if (result.picker) api.picker = window.FileSkiffPicker(result.picker);
      // Older profiles have no onboarding flag and should open as usual.
      // An explicit launch target defers setup to the next ordinary window.
      state.prefs.setupPending = !result.stateError && result.state == null;
      state.locations = Array.isArray(result.locations) ? result.locations : [];
      state.favorites = (Array.isArray(old.favorites) ? old.favorites : result.favorites || [])
        .filter(place => typeof place?.path === "string" && typeof place?.name === "string");
      for (const key of Object.keys(state.prefs)) {
        if (typeof state.prefs[key] === "boolean" && typeof old.prefs?.[key] === "boolean") state.prefs[key] = old.prefs[key];
      }
      window.FileSkiffShortcuts.load(old.prefs?.shortcuts);
      state.prefs.matchMode = old.prefs?.matchMode === "pinyin" ? "pinyin" : "literal";
      matchMode.value = state.prefs.matchMode;
      state.prefs.viewMode = validViewMode(old.prefs?.viewMode) ? old.prefs.viewMode : "details";
      if (old.prefs?.phone && typeof old.prefs.phone === "object") state.prefs.phone = old.prefs.phone;
      document.documentElement.classList.toggle("reduce-motion", state.prefs.reduceMotion);
      if (["light", "dark", "system"].includes(old.prefs?.theme)) state.prefs.theme = old.prefs.theme;
      if (document.documentElement.hasAttribute("data-desktop-look")) {
        applyAppearance();
        return window.startDesktopLook();
      }
      applyAppearance();
      installResizeHandles(old.prefs);
      setupViewShortcuts();
      window.FileSkiffShelf?.init();
      const launch = result.launch || [];
      if (api.picker) { state.prefs.restoreTabs = false; state.prefs.showExtensions = true; state.prefs.sidebarHidden = false; applyAppearance(); }
      if (result.automation) {
        // Start all requested panes before taking the session baseline.
        commandChain=handleCommand({...result.automation,targets:launch,newTab:true}).catch(report);
      } else if (launch.length) {
        // Legacy graphical launches retain lazy loading.
        state.tabs = launch.map(target => {
          const tab = tabObject(target.folder);
          tab.left.startup = target;
          tab.left.revealed = target.hidden;
          return tab;
        });
        switchTab(state.tabs[0].id);
      } else {
        const pages = state.prefs.restoreTabs && Array.isArray(old.tabs) ? old.tabs.slice(0, MAX_TABS) : [];
        state.tabs = pages.length ? pages.map(tab => tabObject(state.defaultPath, tab)) : [tabObject(state.defaultPath)];
        switchTab(state.tabs[Math.min(state.tabs.length - 1, Math.max(0, Number(old.active) || 0))].id);
      }
      // Startup normalization is a baseline, never an edit to a different window.
      // IPC serializes the first snapshot synchronously before any later edits.
      if (api.picker) {
        api.picker.start();
      } else if (result.stateError) {
        protectSettings(result.stateError);
      } else {
        rpc("save_state", { ...sessionSnapshot(), initial: true }).catch(report);
      }
      sessionReady = !api.picker;
      contextDirty = sessionReady;
      if (sessionReady) publishContext();
      // A status request starts the index service. Desktop opens leave it
      // dormant until showSearch issues its first query or status request.
      if (!api.picker && !desktopWarm) rpc("search", { action: "status", slot: "index-status" }).then(data => {
        if (!data || search.epoch) return;
        search.status = data.status; search.version = data.version; search.building = data.building;
      }).catch(() => {});
      if (desktopWarm) {
        // A hidden WebView may suspend animation frames. Mount file names
        // (or the empty/error view) before presenting, without waiting for
        // thumbnails, other tabs or the command acknowledgement.
        const pane = activePane();
        await pane?.loadTask;
        if (pane?.viewport?.isConnected && pane === activePane()) {
          if (pane.error) {renderTabs();renderSidebar();renderChrome();}
          renderRows(pane);
        }
      }
      rpc("ready").catch(() => {});
      if (desktopWarm) document.dispatchEvent(new Event("fileskiff:desktop-activated"));
      requestAnimationFrame(() => {
        if (!api.picker && !launch.length && state.prefs.setupPending) window.FileSkiffWelcome.show();
      });
    } catch (error) {
      dom.workspace.replaceChildren(el("p", "empty", error.message));
      report(error);
    }
  }
  // The native reply can arrive before the last inline module is parsed.
  window.addEventListener("DOMContentLoaded", () => {
    if (!desktopWarm) return boot();
    // Install the one-shot entry point before announcing readiness. Until
    // claimed, the page must not open a directory or write a session.
    window.fileSkiffActivate = function activate() {
      if (window.fileSkiffActivate !== activate) return;
      delete window.fileSkiffActivate;
      document.documentElement.removeAttribute("data-desktop-warm");
      return boot();
    };
    // Resolve the initial styles and font metrics before the first click.
    // No session data or directory has been requested yet.
    void document.body.offsetWidth;
    rpc("desktop_prepared").catch(report);
  }, { once:true });
})();
