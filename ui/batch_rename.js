
(() => {
  "use strict";
  const q = window.Qingyu;
  const { t } = window.FileSkiffI18n;
  const element = (tag, className, value) => {
    const item = document.createElement(tag);
    if (className) item.className = className;
    if (value !== undefined) item.textContent = value;
    return item;
  };
  const button = (label, className) => {
    const item = element("button", className, label);
    item.type = "button";
    return item;
  };
  const check = (label, checked) => {
    const container = element("label", "batch-rename-check");
    const input = element("input");
    input.type = "checkbox";
    input.checked = checked;
    container.append(input, document.createTextNode(label));
    return { container, input };
  };
  const field = (label, input) => {
    const container = element("label", "batch-rename-field");
    container.append(element("span", "", label), input);
    return container;
  };
  const text = () => {
    const input = element("input");
    input.type = "text";
    input.maxLength = 255;
    input.spellcheck = false;
    input.autocomplete = "off";
    return input;
  };
  const number = (value, min, max) => {
    const input = element("input");
    input.type = "number";
    input.value = value;
    input.min = min;
    input.max = max;
    input.step = "1";
    input.required = true;
    return input;
  };
  const set = () => {
    const input = element("select");
    const modes = [
      ["none", t("关闭", "Off")],
      ["append", t("追加到名称后", "Append to name")],
      ["replace", t("替代原主名", "Replace name")],
    ];
    for (const [value, label] of modes) {
      const option = element("option", "", label);
      option.value = value;
      input.append(option);
    }
    return input;
  };

  function show(items) {
    if (!items?.length || document.querySelector(".batch-rename-dialog[open]")) return;

    const modal = element("dialog", "dialog batch-rename-dialog");
    modal.setAttribute("aria-labelledby", "batch-rename-title");
    const title = element("h2", "", t("批量重命名", "Batch rename"));
    title.id = "batch-rename-title";
    const close = button("×", "batch-rename-close");
    close.setAttribute("aria-label", t("关闭批量重命名", "Close batch rename"));
    const header = element("header", "batch-rename-header");
    header.append(title, close);

    const form = element("form", "batch-rename-form");
    form.noValidate = true;
    const find = text(), replace = text(), prefix = text(), suffix = text();
    const preserve = check(t("保留扩展名", "Keep extensions"), true), match = check(t("区分大小写", "Match case"), false);
    const numbering = set(), first = number(1, 0, 4294967295), digits = number(3, 1, 9);
    digits.className = "batch-rename-digits";
    form.append(field(t("查找文本", "Find"), find), field(t("替换为", "Replace with"), replace),
      field(t("前缀", "Prefix"), prefix), field(t("后缀", "Suffix"), suffix));
    const options = element("div", "batch-rename-options");
    options.append(preserve.container, match.container, field(t("编号", "Numbering"), numbering),
      field(t("起始编号", "Start at"), first), field(t("编号位数", "Digits"), digits));
    form.append(options);
    form.addEventListener("submit", event => event.preventDefault());

    const table = element("table", "batch-rename-table");
    table.setAttribute("aria-label", t("名称预览", "File name preview"));
    const head = element("thead"), titles = element("tr");
    for (const label of [t("原名称", "Original name"), t("新名称", "New name"), t("状态", "Status")]) {
      const cell = element("th", "", label);
      cell.scope = "col";
      titles.append(cell);
    }
    head.append(titles);
    const body = element("tbody");
    table.append(head, body);
    const view = element("div", "batch-rename-scroll");
    view.append(table);
    const status = element("p", "batch-rename-summary", t("正在检查所选项目…", "Checking selected items…"));
    status.setAttribute("role", "status");
    const recovery = element("ul", "batch-rename-recovery");
    recovery.hidden = true;

    const refresh = button(t("重新检查", "Recheck"));
    const reset = button(t("清除手动修改", "Reset manual edits"));
    const cancel = button(t("取消", "Cancel"));
    const commit = button(t("应用更名", "Rename"), "primary");
    const actions = element("div", "batch-rename-actions");
    actions.append(refresh, reset, cancel, commit);
    const footer = element("footer", "batch-rename-footer");
    footer.append(status, actions);
    modal.append(header, form, view, recovery, footer);
    document.body.append(modal);

    const paths = items.map(item => item.path);
    const overrides = Object.create(null);
    let version = 0, timer, busy = false, current = undefined;
    const rows = items.map((item, index) => {
      const row = element("tr");
      const name = element("td", "batch-rename-old", item.name || q.basename(item.path));
      name.title = item.path;
      const changed = text();
      changed.setAttribute("aria-label", t("新名称 ", "New name for ") + (item.name || q.basename(item.path)));
      changed.value = name.textContent;
      changed.disabled = true;
      changed.addEventListener("input", () => {
        overrides[index] = changed.value;
        schedule();
      });
      const next = element("td", "batch-rename-next");
      next.append(changed);
      const result = element("td", "batch-rename-status", t("待检查", "Pending"));
      row.append(name, next, result);
      body.append(row);
      return { row, changed, result };
    });

    function collect() {
      return {
        paths, overrides: { ...overrides },
        rules: {
          find: find.value, replace: replace.value, prefix: prefix.value, suffix: suffix.value,
          preserveExtension: preserve.input.checked, matchCase: match.input.checked,
          numbering: numbering.value, first: first.disabled ? 1 : first.valueAsNumber,
          digits: digits.disabled ? 3 : digits.valueAsNumber,
        },
      };
    }

    function syncButtons() {
      first.disabled = busy || numbering.value === "none";
      digits.disabled = busy || numbering.value === "none";
      commit.disabled = busy || !current?.token;
      refresh.disabled = busy;
      reset.disabled = busy || !Object.keys(overrides).length;
      close.disabled = cancel.disabled = busy;
      for (const item of [find, replace, prefix, suffix, preserve.input, match.input, numbering]) item.disabled = busy;
    }

    function render(result) {
      for (const {index, oldName, newName, changed, error} of result.rows) {
        const control = rows[index];
        if (!control) continue;
        control.changed.disabled = false;
        if (document.activeElement !== control.changed) control.changed.value = newName;
        control.changed.title = newName;
        control.row.classList.toggle("batch-rename-error", Boolean(error));
        control.row.classList.toggle("batch-rename-changed", changed && !error);
        control.result.textContent = error || (newName !== oldName ? t("可更名", "Ready") : t("保留原名", "Unchanged"));
        control.result.title = control.result.textContent;
        control.changed.setAttribute("aria-invalid", String(Boolean(error)));
      }
      status.textContent = t(
        `已选 ${paths.length} 项，${result.changed} 项可更名` + (result.errors ? `，${result.errors} 项待处理。` : "。"),
        `${paths.length} selected · ${result.changed} ready` + (result.errors ? ` · ${result.errors} unresolved` : "")
      );
    }

    async function requestPreview(cycle) {
      if (!modal.open || busy || cycle !== version) return;
      if (!form.checkValidity()) {
        status.textContent = t("请输入有效的起始编号和位数。", "Enter a valid starting number and digit count.");
        return;
      }
      const input = collect();
      try {
        const result = await q.rpc("batch_rename_preview", { ...input, slot: "batch-rename-preview" });
        if (cycle !== version || !modal.open || busy) return;
        current = { input, token: result.token };
        render(result);
      } catch (error) {
        if (cycle !== version || !modal.open) return;
        status.textContent = error.message || String(error);
      } finally {
        if (cycle === version && modal.open) syncButtons();
      }
    }

    function schedule(wait = 140) {
      clearTimeout(timer);
      current = undefined;
      const cycle = ++version;
      syncButtons();
      status.textContent = t("正在检查名称…", "Checking names…");
      timer = setTimeout(() => requestPreview(cycle), wait);
    }

    form.addEventListener("input", () => schedule());
    form.addEventListener("change", () => schedule());
    refresh.addEventListener("click", () => schedule(0));
    reset.addEventListener("click", () => {
      for (const key of Object.keys(overrides)) delete overrides[key];
      schedule(0);
    });
    cancel.addEventListener("click", () => modal.close());
    close.addEventListener("click", () => modal.close());
    modal.addEventListener("cancel", event => { if (busy) event.preventDefault(); });
    modal.addEventListener("close", () => {
      clearTimeout(timer);
      version++;
      modal.remove();
    }, { once: true });

    commit.addEventListener("click", async () => {
      if (busy || !current?.token) return;
      const approved = current;
      current = undefined;
      busy = true;
      clearTimeout(timer);
      ++version;
      recovery.hidden = true;
      recovery.replaceChildren();
      for (const {changed} of rows) changed.disabled = true;
      status.textContent = t("正在重命名…", "Renaming…");
      syncButtons();
      try {
        const result = await q.rpc("batch_rename_apply", { ...approved.input, token: approved.token });
        if (result.applied) {
          modal.close();
          q.toast(t(`已重命名 ${result.changed} 项`, result.changed === 1 ? "Renamed 1 item" : `Renamed ${result.changed} items`));
        } else {
          status.textContent = result.message;
          for (const item of result.failures || []) {
            const row = rows[item.index];
            if (row) {
              row.row.classList.add("batch-rename-error");
              row.result.textContent = t("尚未恢复", "Not restored");
              row.result.title = item.error;
            }
            const note = element("li", "");
            note.append(element("span", "", t("原路径 ", "Original path · ") + item.originalPath),
              element("code", "", t("实际位置 ", "Current path · ") + item.actualPath));
            recovery.append(note);
          }
          recovery.hidden = !recovery.childElementCount;
        }
        q.refresh(true);
      } catch (error) {
        status.textContent = error.message || String(error);
      } finally {
        busy = false;
        if (modal.open) {
          for (const {changed} of rows) changed.disabled = false;
          syncButtons();
        }
      }
    });

    syncButtons();
    modal.showModal();
    find.focus();
    schedule(0);
  }

  window.QingyuBatchRename = { show };
})();
