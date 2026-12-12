(() => {
  "use strict";

  const q = window.Qingyu;
  const { t, onChange } = window.FileSkiffI18n;
  const workspace = document.getElementById("workspace");
  const menu = document.getElementById("menu");
  const tip = document.createElement("div");
  tip.className = "file-infotip";
  tip.id = "fileInfoTip";
  tip.hidden = true;
  tip.setAttribute("role", "tooltip");
  document.body.append(tip);

  let date, integer;
  function formatters() {
    const locale = t("zh-CN", "en-US");
    date = new Intl.DateTimeFormat(locale, {
      year: "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23"
    });
    integer = new Intl.NumberFormat(locale);
  }
  formatters();
  onChange(() => { hide(); formatters(); });
  let hover;
  let timer;

  const observer = new MutationObserver(() => {
    if (hover && !current(hover)) hide();
  });

  function hide() {
    if (!hover) return;
    clearTimeout(timer);
    observer.disconnect();
    hover.row.removeAttribute("aria-describedby");
    hover = null;
    tip.hidden = true;
    tip.replaceChildren();
  }

  function current(target) {
    return hover === target && target.row.isConnected && target.row.entry === target.entry
      && menu.hidden && !q.searchOpen() && !document.querySelector("dialog:modal")
      && target.row.contains(document.elementFromPoint(target.x, target.y));
  }

  function place({ x, y }) {
    const margin = 8;
    const width = tip.offsetWidth, height = tip.offsetHeight;
    const left = Math.max(margin, Math.min(x + 12, innerWidth - width - margin));
    const top = y + height + 24 <= innerHeight - margin ? y + 22 : Math.max(margin, y - height - 10);
    tip.style.left = left + "px";
    tip.style.top = top + "px";
  }

  function text(tag, value) {
    const node = document.createElement(tag);
    node.textContent = value;
    return node;
  }

  function field(details, key, value) {
    details.append(text("dt", key), text("dd", value));
  }

  async function folderDetails(target, details) {
    const { showHidden, showProtected } = q.state.prefs;
    const result = await q.rpc("folder_tip", {
      path: target.entry.path, showHidden, showProtected, slot: "folder-tip"
    }).catch(() => null);
    if (!result || !current(target) || showHidden !== q.state.prefs.showHidden ||
        showProtected !== q.state.prefs.showProtected) return;
    const { folders, files, names, partial } = result;
    const total = folders + files;
    if (partial && !total) return;
    const counts = [];
    if (folders) counts.push(folders + t(" 个文件夹", folders === 1 ? " folder" : " folders"));
    if (files) counts.push(files + t(" 个文件", files === 1 ? " file" : " files"));
    field(details, t("内容", "Contents"), total ? (partial ? t("至少 ", "At least ") : "") + counts.join(" · ") : t("没有可见项目", "No visible items"));
    if (names.length) {
      const samples = text("div", names.join(t("、", ", ")) + (partial || total > names.length ? "…" : ""));
      samples.className = "infotip-samples";
      tip.append(samples);
    }
    place(target);
  }

  function show(target) {
    if (!current(target)) return hide();
    const { row, entry } = target;
    const heading = document.createElement("div");
    heading.className = "infotip-heading";
    const source = row.querySelector("img.file-icon, img.file-thumbnail");
    if (source) heading.append(source.cloneNode(false));
    heading.append(text("strong", entry.name));

    const details = document.createElement("dl");
    const flags = entry.attributes;
    const kind = entry.isDir ? t("文件夹", "Folder") : entry.extension ? entry.extension.toUpperCase() + t(" 文件", " file") : t("文件", "File");
    const tags = [kind];
    if (flags & 2) tags.push(t("隐藏", "Hidden"));
    if (flags & 4) tags.push(t("系统", "System"));
    if (!entry.isDir && flags & 1) tags.push(t("只读", "Read-only"));
    if (flags & 0x400) tags.push(t("重解析点", "Reparse point"));
    if (flags & 0x1000) tags.push(t("脱机", "Offline"));
    field(details, t("类型", "Type"), tags.join(" · "));
    if (!entry.isDir && Number.isFinite(entry.size)) {
      const bytes = entry.size >= 1024 ? t("（", " (") + integer.format(entry.size) + t(" 字节）", " bytes)") : "";
      field(details, t("大小", "Size"), q.formatSize(entry.size) + bytes);
    }
    if (Number.isFinite(entry.modified)) field(details, t("修改时间", "Modified"), date.format(entry.modified));
    tip.replaceChildren(heading, details);
    tip.hidden = false;
    row.setAttribute("aria-describedby", tip.id);
    place(target);

    observer.observe(workspace, { childList: true, subtree: true });
    observer.observe(menu, { attributes: true, attributeFilter: ["hidden"] });
    if (entry.isDir && !(flags & 0x1400)) folderDetails(target, details);
  }

  workspace.addEventListener("pointermove", event => {
    if (!q.state.prefs.showTips || event.buttons || event.pointerType === "touch" || !event.isPrimary) return hide();
    const row = event.target.closest(".file-row[data-position]");
    if (!row?.entry) return hide();
    const x = event.clientX, y = event.clientY;
    if (hover?.row === row && hover.entry === row.entry && Math.abs(x - hover.x) < 8 && Math.abs(y - hover.y) < 8) return;
    hide();
    const target = { row, entry: row.entry, x, y };
    hover = target;
    timer = setTimeout(() => show(target), 480);
  }, { passive: true });

  workspace.addEventListener("pointerleave", hide);
  for (const type of ["pointerdown", "pointercancel", "keydown", "scroll", "wheel", "dragstart", "contextmenu"]) {
    document.addEventListener(type, hide, { capture: true, passive: true });
  }
  window.addEventListener("blur", hide);
  window.addEventListener("resize", hide);
})();
