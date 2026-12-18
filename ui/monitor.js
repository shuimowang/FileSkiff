(() => {
  "use strict";
  const q = window.Qingyu;
  const { t, locale, onChange, quantity } = window.FileSkiffI18n;
  const dialog = document.createElement("dialog");
  dialog.id = "monitor-panel";
  dialog.className = "dialog";
  document.body.append(dialog);
  const events = [
    [1, "Created", "新建"], [2, "Deleted", "删除"],
    [4, "Changed", "修改"], [8, "Renamed", "重命名"]
  ];
  const eventNames = new Map(events.map(([, kind, label]) => [kind, label]));
  const clock = () => new Intl.DateTimeFormat(locale(), { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });
  let date = clock();
  onChange(() => { date = clock(); });
  const request = (action, args = {}) => q.rpc("monitor", { action, ...args });
  const node = (tag, className, text) => {
    const item = document.createElement(tag);
    if (className) item.className = className;
    if (text != null) item.textContent = text;
    return item;
  };
  const command = (text, callback, kind = "tool-button") => {
    const item = node("button", kind, text);
    item.type = "button";
    item.addEventListener("click", callback);
    return item;
  };
  const folded = path => (path || "").replaceAll("/", "\\").replace(/\\+$/u, "").toLocaleLowerCase();
  let session;
  let opening = 0;
  let position;

  function close() {
    if (!session) return;
    clearInterval(session.timer);
    session = null;
    dialog.classList.remove("monitor-dialog");
    dialog.removeAttribute("aria-labelledby");
  }

  function place() {
    if (!dialog.open || !position) return;
    const bounds = dialog.getBoundingClientRect();
    const clamp = (value, limit) => Math.min(Math.max(value, 8), Math.max(limit - 8, 8));
    Object.assign(dialog.style, {
      left: clamp(position.x, innerWidth - bounds.width) + "px",
      top: clamp(position.y, innerHeight - bounds.height) + "px",
      right: "auto", bottom: "auto"
    });
  }

  function movable(header) {
    let drag;
    header.addEventListener("pointerdown", event => {
      if (event.button !== 0 || event.target.closest("button")) return;
      const bounds = dialog.getBoundingClientRect();
      drag = { id: event.pointerId, x: event.clientX - bounds.left, y: event.clientY - bounds.top };
      header.setPointerCapture(event.pointerId);
      event.preventDefault();
    });
    header.addEventListener("pointermove", event => {
      if (drag?.id !== event.pointerId) return;
      position = { x: event.clientX - drag.x, y: event.clientY - drag.y };
      place();
    });
    header.addEventListener("lostpointercapture", () => { drag = null; });
  }

  window.addEventListener("resize", place);
  dialog.addEventListener("keydown", event => {
    if (event.key !== "Escape" || !session) return;
    event.preventDefault();
    event.stopPropagation();
    if (session.editor) {
      if (!session.saving) { session.editor = false; render(session); }
    } else dialog.close();
  });

  function name(session, key) {
    return session.data?.rules.find(rule => rule.key === key);
  }

  function title(id, text) {
    const heading = node("h2", "monitor-title", text);
    heading.id = id;
    return heading;
  }

  function grid(columns, label) {
    const wrap = node("div", "monitor-grid");
    const table = node("table");
    table.setAttribute("aria-label", label);
    const head = table.createTHead().insertRow();
    for (const [text, cls] of columns) {
      const th = node("th", cls, text);
      th.scope = "col";
      head.append(th);
    }
    const body = table.createTBody();
    wrap.append(table);
    return { wrap, body };
  }

  function selectRow(row, chosen, choose, activate) {
    row.tabIndex = chosen ? 0 : -1;
    row.classList.toggle("chosen", chosen);
    row.addEventListener("click", () => choose(true));
    row.addEventListener("keydown", event => {
      if (event.key === " " || event.key === "Enter") {
        event.preventDefault();
        if (event.key === "Enter" && activate) activate();
        else choose(true);
      }
      if (event.key === "ArrowUp" || event.key === "ArrowDown") {
        const next = event.key === "ArrowUp" ? row.previousElementSibling : row.nextElementSibling;
        if (next) { event.preventDefault(); next.click(); }
      }
    });
    if (activate) row.addEventListener("dblclick", activate);
  }

  function fillRow(row, values) {
    for (const [text, cls] of values) {
      const cell = node("td", cls, text);
      if (text) cell.title = text;
      row.append(cell);
    }
  }

  function fillEmpty(body, text) {
    const cell = body.insertRow().insertCell();
    cell.className = "monitor-empty";
    cell.colSpan = 3;
    cell.textContent = text;
  }

  function repaintRows(body, render, focus) {
    const scroll = body.closest(".monitor-grid");
    const scrollTop = scroll.scrollTop;
    body.replaceChildren();
    render();
    scroll.scrollTop = scrollTop;
    if (focus) body.querySelector(".chosen")?.focus({ preventScroll: true });
  }

  function monitorSummary(data) {
    if (!data) return t("正在读取规则…", "Loading rules…");
    if (data.paused) return t("监控服务未运行，已启用的规则已暂停。", "The monitoring service is offline. Enabled rules are paused.");
    if (!data.control) return t("监控由另一个青屿窗口管理。", "Another FileSkiff window is managing these rules.");
    if (!data.rules.length) return t("关闭所有窗口后，青屿会留在托盘继续监控。无需开启 Win+E 或登录启动。",
      "FileSkiff keeps monitoring from the tray after all windows close, even with Win+E and sign-in startup off.");
    const enabled = data.rules.filter(rule => rule.enabled).length;
    if (!enabled) return t("所有规则已暂停。选择一条规则，点击「启用」即可恢复监控。",
      "All rules are paused. Select a rule and click Enable to resume monitoring.");
    const parts = [t("正在监控 {folders}", "Monitoring {folders}", { folders: quantity(data.active, "folder") })];
    if (data.active < enabled) parts.push(t("{n} 个正在连接或重试", "{n} connecting or retrying", { n: enabled - data.active }));
    if (enabled < data.rules.length) parts.push(t("{n} 个已暂停", "{n} paused", { n: data.rules.length - enabled }));
    if (data.active) parts.push(t("关闭窗口后继续监控，从托盘退出青屿时停止", "Monitoring continues until you quit FileSkiff from the tray"));
    return parts.join(" · ");
  }

  function canEdit(current) {
    const data = current.data;
    return data?.control && !data.paused && !data.problem && !current.offline && !current.saving;
  }

  function paint(current, focus = "", keepRows = false) {
    if (session !== current || current.editor) return;
    const data = current.data;
    const ui = current.ui;
    const summary = current.error || data?.problem || monitorSummary(data);
    if (ui.status.textContent !== summary) ui.status.textContent = summary;
    ui.status.classList.toggle("error", Boolean(current.error || data?.problem));
    ui.resume.hidden = !data?.paused || current.offline;
    ui.resume.disabled = current.saving || Boolean(data?.problem);
    const unlocked = canEdit(current);
    const selected = name(current, current.selectedRule);
    const picked = data?.events.find(item => item.id === current.selectedEvent);
    ui.add.disabled = !unlocked;
    ui.edit.disabled = ui.toggle.disabled = ui.remove.disabled = !unlocked || !selected;
    ui.toggle.textContent = selected?.enabled ? t("暂停", "Pause") : t("启用", "Enable");
    ui.locate.disabled = !picked?.folder;
    ui.copy.disabled = !picked?.path;
    ui.clear.disabled = !data?.events.length || !unlocked;
    if (keepRows) {
      for (const [rows, key] of [[ui.rules.body.rows, selected?.key], [ui.log.body.rows, picked?.id]]) {
        for (const [index, row] of Array.from(rows).entries()) {
          const wasSelected = key !== undefined && row.dataset.key === String(key);
          row.classList.toggle("chosen", wasSelected);
          if (row.dataset.key !== undefined) row.tabIndex = wasSelected || (!key && index === 0) ? 0 : -1;
        }
      }
      const body = focus === "rule" ? ui.rules.body : ui.log.body;
      body.querySelector(".chosen")?.focus({ preventScroll: true });
      return;
    }
    const ruleFocused = ui.rules.body.contains(document.activeElement);
    const logFocused = ui.log.body.contains(document.activeElement);
    repaintRows(ui.rules.body, () => {
      if (!data?.rules.length) fillEmpty(ui.rules.body, data ? t("暂未添加监控规则", "No monitoring rules yet.") : t("正在读取…", "Loading…"));
      for (const [index, rule] of (data?.rules || []).entries()) {
        const row = ui.rules.body.insertRow();
        const labels = events.filter(([flag]) => rule.events & flag)
          .map(([, kind, label]) => t(label, kind)).join(t("、", ", "));
        const state = current.offline ? t("不可用", "Unavailable")
          : data.paused ? t("已暂停", "Paused") : rule.state;
        fillRow(row, [[rule.folder, "path"], [labels], [state, "state"]]);
        row.dataset.key = rule.key;
        const select = () => { current.selectedRule = rule.key; paint(current, "rule", true); };
        selectRow(row, rule.key === current.selectedRule, select, unlocked ? () => edit(current, rule) : null);
        if (index === 0 && !selected) row.tabIndex = 0;
      }
    }, focus === "rule" || ruleFocused);
    repaintRows(ui.log.body, () => {
      if (!data?.events.length) fillEmpty(ui.log.body, t("暂无变化记录", "No changes recorded yet."));
      for (const [index, item] of (data?.events || []).entries()) {
        const row = ui.log.body.insertRow();
        const key = item.id;
        const time = Number.isFinite(item.time) ? date.format(item.time) : "";
        const detail = item.note || (item.oldPath ? `${item.oldPath} → ${item.path}` : item.path);
        const event = eventNames.get(item.kind);
        fillRow(row, [[time], [event ? t(event, item.kind) : t("监控状态", "Monitor")], [detail, "path"]]);
        row.dataset.key = key;
        const select = () => { current.selectedEvent = key; paint(current, "event", true); };
        selectRow(row, key === current.selectedEvent, select, item.folder ? () => locate(item) : null);
        if (index === 0 && !picked) row.tabIndex = 0;
      }
    }, focus === "event" || logFocused);
  }

  function report(error) {
    return error?.message || String(error);
  }

  function locate(record) {
    if (record?.folder) request("locate", { folder: record.folder, path: record.path })
      .catch(error => q.toast(report(error), true));
  }

  function selectedEvent(current) {
    return current.data.events.find(item => item.id === current.selectedEvent);
  }

  function render(current) {
    current.refreshEditor = null;
    const shell = node("section", "monitor-shell");
    const header = node("header", "monitor-header");
    movable(header);
    const labels = node("div");
    const summary = node("p", "monitor-status");
    summary.setAttribute("role", "status");
    labels.append(title("monitor-title", t("文件夹监控", "Folder monitor")), summary);
    const resume = command(t("恢复监控", "Resume monitoring"), () => save(current, "resume"), "primary");
    resume.id = "monitor-resume";
    const done = command(t("关闭", "Close"), () => dialog.close());
    header.append(labels, resume, done);
    const ruleTools = node("div", "monitor-controls");
    const ruleToolsLabel = node("h3", "", t("监控规则", "Rules"));
    const add = command(t("添加文件夹", "Add folder"), () => edit(current), "primary");
    const editRule = command(t("编辑", "Edit"), () => edit(current, name(current, current.selectedRule)));
    const toggle = command(t("暂停", "Pause"), () => {
      const rule = name(current, current.selectedRule);
      if (rule) save(current, "save", { ...rule, enabled: !rule.enabled });
    });
    const remove = command(t("移除规则", "Remove rule"), () => save(current, "remove", { key: current.selectedRule }));
    ruleTools.append(ruleToolsLabel, add, editRule, toggle, remove);
    const rules = grid([
      [t("文件夹", "Folder"), "path"], [t("记录事件", "Events"), "event-types"], [t("状态", "Status"), "rule-state"]
    ], t("监控规则", "Rules"));
    const eventTools = node("div", "monitor-controls");
    const logToolsLabel = node("h3", "", t("变化记录", "Activity"));
    const open = command(t("打开所在目录", "Open location"), () => locate(selectedEvent(current)));
    const copy = command(t("复制路径", "Copy path"), () => {
      const item = selectedEvent(current);
      if (item?.path) q.rpc("copy_text", { text: item.path }).then(() => q.toast(t("已复制路径", "Path copied")))
        .catch(error => q.toast(report(error), true));
    });
    const clear = command(t("清空记录", "Clear log"), () => save(current, "clear"));
    eventTools.append(logToolsLabel, open, copy, clear);
    const log = grid([
      [t("时间", "Time"), "event-time"], [t("事件", "Event"), "event-kind"], [t("路径或状态", "Path or status"), "path"]
    ], t("变化记录", "Activity"));
    shell.append(header, ruleTools, rules.wrap, eventTools, log.wrap);
    dialog.setAttribute("aria-labelledby", "monitor-title");
    dialog.replaceChildren(shell);
    place();
    current.ui = { status: summary, resume, rules, log, add, edit: editRule, toggle, remove, locate: open, copy, clear };
    paint(current);
  }

  async function poll(current) {
    if (session !== current || current.polling || current.saving || !dialog.open) return;
    current.polling = true;
    // The standby process can restart with a lower version. Only discard
    // stale replies when the user has saved or switched sessions/languages.
    const language = locale();
    const generation = current.generation;
    const fresh = () => session === current && language === locale() && current.generation === generation;
    try {
      const version = current.language === language && !current.offline ? current.data?.version : undefined;
      const data = await request("status", { version });
      if (fresh() && Array.isArray(data.rules)) {
        // Without a worker, snapshots share version 0 even if a different
        // window has changed a paused rule. Skip only identical snapshots.
        if (!current.offline && current.language === language && data.version === 0 &&
            current.data?.version === 0 && JSON.stringify(current.data) === JSON.stringify(data)) return;
        current.language = language;
        current.offline = false;
        current.data = data;
        current.error = "";
        paint(current);
      }
    } catch (error) {
      if (fresh()) { current.offline = true; current.error = report(error); paint(current); }
    } finally {
      current.polling = false;
    }
  }

  async function save(current, action, args = {}, errors) {
    if (current.saving || session !== current) return;
    // A user may have exited standby while this editor was open.
    if (action !== "resume" && !canEdit(current)) {
      if (errors) errors.textContent = current.error || current.data?.problem || monitorSummary(current.data);
      return;
    }
    current.generation++;
    current.saving = true;
    current.error = "";
    paint(current);
    try {
      const data = await request(action, args);
      if (session !== current) return;
      current.data = data;
      if (action === "save") {
        const picked = data.rules.find(rule => folded(rule.folder) === folded(args.folder));
        current.selectedRule = picked?.key;
      } else if (action === "remove") current.selectedRule = null;
      if (current.editor) { current.editor = false; render(current); }
    } catch (error) {
      if (session === current) {
        if (errors) errors.textContent = report(error);
        else current.error = report(error);
      }
    } finally {
      current.saving = false;
      paint(current);
    }
  }

  function checkbox(text, checked) {
    const label = node("label", "monitor-checkbox");
    const box = node("input");
    box.type = "checkbox";
    box.checked = checked;
    label.append(box, node("span", "", text));
    return [label, box];
  }

  function edit(current, rule, draft) {
    current.editor = true;
    const form = node("form", "monitor-editor");
    const header = node("header", "monitor-header");
    movable(header);
    const back = () => { current.editor = false; render(current); };
    header.append(title("monitor-title", rule ? t("编辑监控规则", "Edit monitoring rule") : t("添加监控规则", "Add monitoring rule")));
    const path = node("input", "monitor-input");
    path.id = "monitor-path";
    path.value = draft?.folder ?? (rule?.folder || current.folder || q.activePane()?.path || "");
    path.required = true;
    path.spellcheck = false;
    const errors = node("p", "monitor-error");
    errors.setAttribute("role", "alert");
    const browse = command(t("浏览…", "Browse…"), async () => {
      browse.disabled = true;
      try {
        const result = await request("choose", { folder: path.value });
        if (result && session === current) path.value = result;
      } catch (error) { errors.textContent = report(error); }
      finally { browse.disabled = false; }
    });
    const pathLabel = node("label", "monitor-label", t("监控文件夹", "Folder to monitor"));
    pathLabel.htmlFor = path.id;
    const picker = node("div", "monitor-picker");
    picker.append(path, browse);
    const [recLabel, recursive] = checkbox(t("包含子文件夹", "Include subfolders"), draft?.recursive ?? Boolean(rule?.recursive));
    const types = node("fieldset", "monitor-types");
    types.append(node("legend", "monitor-label", t("记录哪些变化", "Events to record")));
    const eventMask = draft?.events ?? rule?.events;
    const flags = events.map(([flag, kind, label]) => {
      const [labelNode, input] = checkbox(t(label, kind), eventMask === undefined || Boolean(eventMask & flag));
      types.append(labelNode);
      return [flag, input];
    });
    const [notifyLabel, notify] = checkbox(t("显示 Windows 通知", "Show Windows notifications"), draft?.notify ?? rule?.notify ?? true);
    const options = node("details", "monitor-action-options");
    options.id = "monitor-action-options";
    const summary = node("summary");
    const action = node("input", "monitor-input");
    action.id = "monitor-action";
    action.value = draft?.actionId ?? rule?.actionId ?? "";
    action.spellcheck = false;
    action.autocomplete = "off";
    action.setAttribute("aria-describedby", "monitor-action-help");
    const actionLabel = node("label", "monitor-label", t("动作 ID 或分享 ID", "Action ID or share ID"));
    actionLabel.htmlFor = action.id;
    const help = node("p", "monitor-help", t(
      "只填写已安装且信任的动作。匹配的变化会自动触发动作，事件以 JSON 分批传入。清空 ID 可取消联动，保留记录和通知设置。",
      "Choose an installed action you trust. Matching events run it automatically in JSON batches. Clear the ID to keep only the log and your notification settings."));
    help.id = "monitor-action-help";
    const updateSummary = () => {
      summary.textContent = action.value.trim()
        ? t("匹配时自动运行 Quicker 动作", "Run a Quicker action automatically on matching events")
        : t("变化时运行 Quicker 动作（可选）", "Run a Quicker action on changes (optional)");
    };
    action.addEventListener("input", updateSummary);
    updateSummary();
    options.append(summary, actionLabel, action, help);
    options.open = draft?.actionOpen ?? Boolean(action.value.trim());
    options.addEventListener("toggle", () => {
      if (session === current && options.isConnected) place();
    });
    const footer = node("footer", "dialog-actions");
    const cancel = command(t("取消", "Cancel"), back);
    const commit = node("button", "primary", t("保存规则", "Save rule"));
    commit.type = "submit";
    footer.append(cancel, commit);
    form.append(header, pathLabel, picker, recLabel, types, notifyLabel, options, errors, footer);
    const readEditor = () => ({
      folder: path.value, recursive: recursive.checked, notify: notify.checked, actionId: action.value,
      events: flags.reduce((mask, [flag, input]) => input.checked ? mask | flag : mask, 0)
    });
    current.refreshEditor = () => edit(current, rule, { ...readEditor(), actionOpen: options.open });
    form.noValidate = true;
    form.addEventListener("submit", async event => {
      event.preventDefault();
      const values = readEditor();
      errors.textContent = "";
      if (!values.folder.trim()) {
        errors.textContent = t("请选择要监控的文件夹。", "Choose a folder to monitor.");
        path.focus();
        return;
      }
      if (!values.events) { errors.textContent = t("请至少勾选一种文件变化。", "Select at least one event type."); return; }
      commit.disabled = cancel.disabled = true;
      await save(current, "save", { ...values, key: rule?.key, folder: values.folder.trim(),
        actionId: values.actionId.trim(), enabled: rule?.enabled ?? true }, errors);
      if (errors.textContent && values.actionId.trim()) options.open = true;
      commit.disabled = cancel.disabled = false;
    });
    dialog.setAttribute("aria-labelledby", "monitor-title");
    dialog.replaceChildren(form);
    place();
    if (!draft) path.focus();
  }

  // The monitor is modeless. Switching languages must keep an unsaved rule intact.
  onChange(() => {
    if (!session || !dialog.open) return;
    if (session.editor) session.refreshEditor();
    else render(session);
    poll(session);
  });

  async function show(folder, editRequested = false) {
    const start = ++opening;
    if (session) close();
    if (dialog.open) dialog.close();
    // Native dialog close events are queued. Associate cleanup with the new session.
    await new Promise(resolve => setTimeout(resolve, 0));
    if (start !== opening) return;
    const focusBefore = document.activeElement;
    const current = { folder, selectedRule: null, selectedEvent: null, generation: 0 };
    session = current;
    dialog.classList.add("monitor-dialog");
    render(current);
    dialog.addEventListener("close", () => {
      if (session === current && !dialog.open) {
        if (document.activeElement === document.body && focusBefore?.isConnected) focusBefore.focus();
        close();
      }
    }, { once: true });
    dialog.show();
    place();
    await poll(current);
    if (session !== current) return;
    if (editRequested && folder && current.data) {
      const existing = current.data.rules.find(rule => folded(rule.folder) === folded(folder));
      if (existing) { current.selectedRule = existing.key; paint(current, "rule"); }
      else if (canEdit(current)) edit(current);
    }
    current.timer = setInterval(() => poll(current), 650);
  }

  window.QingyuMonitor = { show };
})();
