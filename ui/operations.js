(() => {
  'use strict';
  const q = window.Qingyu;
  const { t, onChange } = window.FileSkiffI18n;
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  };
  const icon = name => {
    const image = el('span', 'icon icon-' + name);
    image.setAttribute('aria-hidden', 'true');
    return image;
  };
  function button(id, fn) {
    const control = el('button');
    control.id = id;
    control.type = 'button';
    control.addEventListener('click', fn);
    return control;
  }
  const rpc = (action, id) => q.rpc('operations', { action, id });
  const label = kind => ({
    rename: t('重命名', 'Rename'), move: t('移动', 'Move'), copy: t('复制', 'Copy'),
    paste: t('粘贴', 'Paste'), recycle: t('移到回收站', 'Recycle'),
  })[kind] || t('文件操作', 'File operation');
  const describe = state => ({
    done: t('已完成', 'Done'), undone: t('已撤销', 'Undone'), failed: t('失败', 'Failed'),
    partial: t('部分完成', 'Partial'), cancelled: t('已取消', 'Cancelled'), running: t('进行中', 'Running'),
  })[state];
  const title = () => t('操作记录', 'History');
  const running = new Set();
  let snapshot = null, changing = false, version = 0, confirmClear = false, retry, indicator;

  const entry = button('operationsButton', open);
  entry.setAttribute('aria-haspopup', 'dialog');
  entry.setAttribute('aria-controls', 'operationsDialog');
  document.getElementById('viewShortcuts').before(entry);
  const dialog = el('dialog', 'dialog operations-dialog');
  dialog.id = 'operationsDialog';
  dialog.setAttribute('aria-labelledby', 'operationsTitle');
  const header = el('header', 'operations-header');
  const heading = el('h2');
  heading.id = 'operationsTitle';
  const close = button('operationsClose', () => dialog.close());
  close.append(icon('close'));
  header.append(icon('ops-history'), heading, close);
  const tools = el('div', 'operations-tools');
  const undo = button('operationsUndo', () => run('undo'));
  const redo = button('operationsRedo', () => run('redo'));
  tools.append(undo, redo);
  const notice = el('div', 'operations-notice');
  notice.setAttribute('role', 'status');
  const list = el('div', 'operations-list');
  list.tabIndex = 0;
  const footer = el('footer', 'operations-footer');
  const help = el('span');
  const cancel = button('operationsKeep', () => { confirmClear = false; renderTools(); });
  const clear = button('operationsClear', () => {
    if (confirmClear) run('clear');
    else { confirmClear = true; renderTools(); }
  });
  footer.append(help, cancel, clear);
  dialog.append(header, tools, notice, list, footer);
  document.body.append(dialog);

  function drawEntry() {
    const n = running.size;
    const busy = changing || n > 0;
    entry.title = busy ? t('查看进行中的操作', 'View running operations') : t('查看文件操作记录', 'View file history');
    entry.setAttribute('aria-label', entry.title);
    entry.classList.toggle('running', busy);
    entry.replaceChildren(icon('ops-history'), el('span', 'ops-caption', busy ? t('进行中', 'Running') : title()));
    if (n > 1) entry.append(el('span', '', String(n)));
  }

  function feedback(message = '', error = false) {
    if (!dialog.open) {
      if (message) q.toast(message, error);
      return;
    }
    notice.classList.toggle('error', error);
    notice.textContent = message;
  }

  function candidate(action) {
    return snapshot?.items.find(item => item.id === snapshot[action + 'Id']);
  }

  function renderTools() {
    const blocked = changing || running.size > 0 || !snapshot || snapshot.busy;
    for (const [control, action, caption, shortcut] of [
      [undo, 'undo', t('撤销', 'Undo'), 'Ctrl+Z'],
      [redo, 'redo', t('重做', 'Redo'), 'Ctrl+Y'],
    ]) {
      const item = candidate(action);
      const file = item && q.basename(action === 'undo' ? item.target : item.source);
      const name = item ? caption + ' · ' + label(item.kind) : caption;
      const details = el('span', 'ops-copy');
      details.append(el('strong', '', name), el('bdi', '', file || t('暂无可用操作', 'Nothing available')));
      control.disabled = blocked || !item || !(action === 'undo' ? snapshot.canUndo : snapshot.canRedo);
      control.replaceChildren(icon('ops-' + action), details, el('kbd', '', shortcut));
      control.title = item ? name + '\n' + item.source + ' → ' + item.target : shortcut;
      control.setAttribute('aria-keyshortcuts', shortcut.replace('Ctrl', 'Control'));
    }
    clear.disabled = blocked || !snapshot.items.length;
    clear.textContent = confirmClear ? t('确认清空', 'Clear now') : t('清空记录', 'Clear history');
    clear.classList.toggle('confirm', confirmClear);
    cancel.hidden = !confirmClear;
    cancel.textContent = t('取消', 'Cancel');
    help.textContent = confirmClear
      ? t('清空后无法撤销历史操作，文件会保留。', 'Clearing removes undo history. Your files stay in place.')
      : t('仅支持撤销单项重命名和可验证的同卷移动。', 'Undo is available for single renames and verified moves on the same drive.');
  }

  function row(item) {
    const state = item.undone ? 'undone' : item.state;
    const detail = el('details', 'ops-row ' + state);
    detail.dataset.id = item.id;
    const summary = el('summary');
    const body = el('div', 'ops-copy');
    const name = el('strong');
    name.append(el('bdi', '', item.source ? q.basename(item.source) : label(item.kind)));
    if (item.count > 1) {
      name.append(el('span', 'ops-count', t('等 ' + item.count + ' 项', '+ ' + (item.count - 1) + ' more')));
    }
    const route = el('span', 'ops-route');
    const kind = label(item.kind);
    route.append(kind);
    if (item.target) {
      route.append(' → ', el('bdi', '', item.kind === 'rename' ? q.basename(item.target) : item.target));
    } else if (item.source) {
      route.append(' · ', el('bdi', '', q.parentOf(item.source) || item.source));
    }
    body.append(name, route);
    const info = el('div', 'ops-result');
    const progress = item.count > 1 && state !== 'running' ? item.completed + '/' + item.count + ' · ' : '';
    const stamp = new Date(item.time);
    const date = el('time', '', stamp.toLocaleTimeString(document.documentElement.lang,
      { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false }));
    date.title = stamp.toLocaleString(document.documentElement.lang);
    info.append(el('span', 'ops-state', progress + describe(state)), date);
    summary.append(icon(item.kind === 'move' ? 'ops-move' : item.kind), body, info, icon('ops-more'));
    if (item.error) summary.append(el('span', 'ops-error', item.error));
    detail.append(summary);
    for (const [text, path] of [
      [item.count > 1 ? t('首项', 'First item') : t('来源', 'From'), item.source],
      [t('目标', 'To'), item.target],
    ]) {
      if (!path) continue;
      const line = el('div', 'ops-path');
      line.append(el('span', '', text), el('bdi', '', path));
      detail.append(line);
    }
    return detail;
  }

  function render() {
    if (!dialog.open) return;
    heading.textContent = t('文件操作记录', 'File history');
    close.title = t('关闭', 'Close');
    close.setAttribute('aria-label', close.title);
    list.setAttribute('aria-label', heading.textContent);
    renderTools();
    const expanded = new Set(Array.from(list.querySelectorAll('details[open]'), d => d.dataset.id));
    const position = list.scrollTop;
    const nodes = [...running, ...(snapshot?.items || [])].map(item => {
      const node = row(item);
      if (expanded.has(node.dataset.id)) node.open = true;
      return node;
    });
    if (!nodes.length) {
      const empty = el('div', 'ops-empty');
      empty.append(icon('ops-history'), el('strong', '', snapshot ? t('暂无操作记录', 'No operations yet') : t('正在读取…', 'Loading…')));
      if (snapshot) empty.append(el('span', '', t('本次运行中最近的 100 条操作会显示在这里。', 'The last 100 operations from this session will appear here.')));
      nodes.push(empty);
    }
    list.replaceChildren(...nodes);
    list.scrollTop = position;
  }

  async function load() {
    const ticket = ++version;
    clearTimeout(retry);
    try {
      const data = await rpc('status');
      if (ticket !== version || changing) return;
      snapshot = data;
      render();
      if (dialog.open && data.busy && !running.size) retry = setTimeout(load, 650);
    } catch (e) {
      if (ticket !== version || !dialog.open) return;
      snapshot = null;
      renderTools();
      feedback(e.message || String(e), true);
      const empty = el('div', 'ops-empty');
      const again = button('operationsRetry', () => {
        again.disabled = true;
        feedback();
        load();
      });
      again.textContent = t('重新读取', 'Retry');
      empty.append(again);
      list.replaceChildren(empty);
    }
  }

  function open() {
    if (dialog.open || document.querySelector('dialog:modal')) return;
    snapshot = null;
    notice.textContent = '';
    confirmClear = false;
    list.replaceChildren();
    dialog.showModal();
    render();
    close.focus({ preventScroll: true });
    load();
  }

  async function refreshResult(item, action) {
    const from = action === 'undo' ? item.target : item.source;
    const to = action === 'undo' ? item.source : item.target;
    if (q.searchOpen()) return q.refresh(true);
    const active = q.activePane();
    const selection = active?.selectionSerial;
    await Promise.all([active, q.otherPane()].filter(Boolean).map(pane => {
      if (q.same(pane.path, from)) return q.navigate(to, pane);
      // A second pane may currently show a child of the renamed folder.
      if (pane.path?.[from.length] === '\\' && q.same(pane.path.slice(0, from.length), from)) {
        return q.navigate(to + pane.path.slice(from.length), pane);
      }
      if (q.same(pane.path, q.parentOf(from)) || q.same(pane.path, q.parentOf(to))) return q.refresh(pane);
    }));
    if (active && active === q.activePane() && !q.searchOpen() &&
        selection === active.selectionSerial && q.same(active.path, q.parentOf(to))) {
      await q.revealPath(active, to);
    }
  }

  async function run(action) {
    if (changing || running.size) return;
    changing = true;
    ++version;
    clearTimeout(retry);
    drawEntry();
    renderTools();
    try {
      if (!dialog.open) snapshot = await rpc('status');
      if (!snapshot || snapshot.busy) {
        feedback(t('请等待文件操作完成。', 'Wait for file operations to finish.'));
        return;
      }
      const item = candidate(action);
      if (action !== 'clear' && !item) {
        feedback(action === 'undo' ? t('没有可撤销的操作', 'Nothing to undo') : t('没有可重做的操作', 'Nothing to redo'));
        return;
      }
      // A copy or recycle cannot safely be rolled back. Do not let Ctrl+Z
      // silently reach past one of those and move a different item instead.
      if (!dialog.open && action === 'undo' && snapshot.items.some(other =>
        other.id > item.id && !other.undone && other.completed > 0)) {
        open();
        feedback(t('最近的操作不能撤销，请确认下方的项目。', 'The latest operation is not reversible. Check the item before undoing.'));
        return;
      }
      snapshot = await rpc(action, item?.id);
      if (item) {
        const message = action === 'undo' ? t('已撤销', 'Undone') : t('已重做', 'Redone');
        feedback(message + ' · ' + q.basename(action === 'undo' ? item.source : item.target));
        await refreshResult(item, action).catch(() => feedback(t('操作已完成，请刷新目录。', 'Operation completed. Refresh the folder.'), true));
      } else {
        feedback(t('操作记录已清空', 'History cleared'));
      }
    } catch (e) {
      feedback(e.message || String(e), true);
      if (dialog.open) snapshot = null;
      if (action !== 'clear') q.refresh(true).catch(() => {});
    } finally {
      changing = false;
      confirmClear = false;
      drawEntry();
      render();
      if (dialog.open && !snapshot) load();
    }
  }

  function track(command, args, promise) {
    if (!['transfer', 'rename', 'paste', 'recycle'].includes(command)) return promise;
    const kind = command === 'transfer' ? (args.move ? 'move' : 'copy') : command;
    const item = { id: 'pending-' + ++version, kind, time: Date.now(), state: 'running',
      source: args.paths?.[0] || (kind === 'rename' ? args.path : ''),
      target: kind === 'rename' ? args.name : (args.path || ''), count: args.paths?.length || 1 };
    running.add(item);
    confirmClear = false;
    if (dialog.open) render();
    if (running.size === 1) indicator = setTimeout(drawEntry, 150);
    const finish = failed => {
      running.delete(item);
      if (!running.size) clearTimeout(indicator);
      drawEntry();
      if (dialog.open) { render(); load(); }
      if (failed) return q.refresh(true);
    };
    promise.then(() => finish(false), () => finish(true)).catch(() => {});
    return promise;
  }

  dialog.addEventListener('click', event => {
    if (event.target !== dialog) return;
    const box = dialog.getBoundingClientRect();
    if (event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom) dialog.close();
  });
  dialog.addEventListener('close', () => { clearTimeout(retry); confirmClear = false; });
  document.addEventListener('keydown', event => {
    if (event.defaultPrevented || event.isComposing || !event.ctrlKey || event.altKey || event.shiftKey || event.metaKey) return;
    const key = event.key.toLowerCase();
    if (!['z', 'y'].includes(key) || event.target.isContentEditable ||
        event.target.closest?.('input,textarea,select,[role="textbox"],.monitor-dialog') ||
        document.querySelector('dialog:modal:not(#operationsDialog), #menu:not([hidden])')) return;
    event.preventDefault();
    if (!event.repeat && !confirmClear) run(key === 'z' ? 'undo' : 'redo');
  });
  onChange(() => { drawEntry(); render(); });
  drawEntry();
  window.FileSkiffOperations = { track, show: open };
})();
