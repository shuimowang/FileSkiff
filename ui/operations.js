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
  const interrupted = () => t('中断的复制', 'Interrupted copies');
  const retention = item => item.persisted ? t('重启后可恢复', 'Saved for restart') : t('仅本次运行', 'This session only');
  const dismissLabel = () => t('放弃恢复', 'Dismiss recovery');
  const requirements = () => t(
    '重启后恢复仅适用于已核验并成功保存的本机普通文件批次，最多 500 项，清单不超过 1 MiB。',
    'Restart recovery requires a verified local batch of up to 500 regular files and a saved list of at most 1 MiB.');
  const running = new Set();
  let snapshot = null, changing = false, version = 0, confirmClear = false, retry, indicator;
  let checked = false;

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

  // The review works with an immutable batch identity. Paths are display-only.
  const review = el('dialog', 'dialog operations-dialog');
  review.id = 'copyReview';
  review.setAttribute('aria-labelledby', 'copyReviewTitle');
  const reviewHeader = el('header', 'operations-header');
  const reviewTitle = el('h2');
  reviewTitle.id = 'copyReviewTitle';
  const reviewClose = button('copyReviewClose', () => review.close());
  reviewClose.append(icon('close'));
  reviewHeader.append(icon('copy'), reviewTitle, reviewClose);
  const summary = el('section', 'copy-summary');
  const destination = el('bdi');
  const counts = el('strong');
  const exceptions = el('span');
  const retentionNote = el('p', 'copy-retention');
  summary.append(counts, destination, exceptions, retentionNote);
  const outcome = el('div', 'operations-notice');
  outcome.setAttribute('role', 'status');
  const issues = el('div', 'operations-list copy-issues');
  issues.tabIndex = 0;
  const actions = el('footer', 'operations-footer');
  const allLabel = el('label');
  const all = el('input');
  all.type = 'checkbox';
  const allText = el('span');
  allLabel.append(all, allText);
  const recheck = button('copyRecheck', () => inspectFailures());
  const retryAll = button('copyRetryAll', () => retryCopies([...selected]));
  retryAll.className = 'primary';
  actions.append(allLabel, recheck, retryAll);
  review.append(reviewHeader, summary, outcome, issues, actions);
  document.body.append(review);
  let batch, reviewId, attempt = 0, copying = false;
  const selected = new Set();
  review.addEventListener('cancel', e => { if (copying) e.preventDefault(); });
  review.addEventListener('close', () => {
    ++attempt;
    recheck.disabled = issues.inert = false;
    selected.clear();
    batch = null;
    issues.replaceChildren();
    dialog.querySelector('#review-' + reviewId)?.focus({preventScroll:true});
  });

  function showFailures(id) {
    if (review.open || changing) return;
    confirmClear = false;
    renderTools();
    reviewId = id;
    reviewTitle.textContent = t('未完成的复制项', 'Incomplete copies');
    reviewClose.title = t('关闭', 'Close');
    reviewClose.setAttribute('aria-label', reviewClose.title);
    recheck.textContent = t('刷新', 'Refresh');
    allText.textContent = t('全选', 'Select all');
    summary.hidden = true;
    issues.scrollTop = 0;
    review.showModal();
    reviewClose.focus({preventScroll:true});
    inspectFailures(true);
  }

  function selectionChanged() {
    const count = batch?.items.filter(item => item.retryable).length || 0;
    all.indeterminate = selected.size > 0 && selected.size < count;
    all.checked = count > 0 && count === selected.size;
    all.disabled = !count || copying;
    retryAll.disabled = copying || !selected.size;
    retryAll.textContent = t('重试所选 ({n})', 'Retry selected ({n})', {n:selected.size});
  }

  all.addEventListener('change', () => {
    if (!batch || copying) return;
    selected.clear();
    if (all.checked) for (const item of batch.items) if (item.retryable) selected.add(item.id);
    for (const box of issues.querySelectorAll('input')) box.checked = selected.has(Number(box.value));
    selectionChanged();
  });

  function issueRow(item) {
    const row = el('article', 'copy-issue');
    const check = el('input');
    check.type = 'checkbox';
    check.value = item.id;
    check.disabled = !item.retryable;
    check.checked = selected.has(item.id);
    check.setAttribute('aria-label', item.path);
    check.addEventListener('change', () => {
      if (check.checked) selected.add(item.id);
      else selected.delete(item.id);
      selectionChanged();
    });
    const text = el('div', 'ops-copy');
    const name = el('strong', '', q.basename(item.path));
    name.title = item.path;
    const path = el('bdi', '', q.parentOf(item.path));
    path.title = item.path;
    text.append(name, path, el('span', 'copy-reason', item.reason));
    const one = button('retry-' + item.id, () => retryCopies([item.id]));
    one.className = 'copy-retry-one';
    one.disabled = !item.retryable;
    one.textContent = item.retryable ? t('重试', 'Retry') : t('需重新选择', 'Reselect');
    one.setAttribute('aria-label', one.textContent + ' · ' + item.path);
    row.append(check, text, one);
    return row;
  }

  function renderFailures(data, first = false) {
    batch = data;
    retentionNote.replaceChildren(el('b', '', retention(data)));
    retentionNote.title = requirements();
    if (!data.persisted) retentionNote.append(retentionNote.title);
    retentionNote.classList.toggle('saved', !!data.persisted);
    const remaining = new Set(data.items.filter(item => item.retryable).map(item => item.id));
    if (first) for (const id of remaining) selected.add(id);
    for (const id of selected) if (!remaining.has(id)) selected.delete(id);
    summary.hidden = false;
    counts.textContent = t('已复制 {done}/{total} 项，剩余 {n} 项', 'Copied {done} of {total} · {n} remaining',
      {done:data.completed, total:data.total, n:data.failed});
    destination.textContent = t('目标', 'To') + ' · ' + data.destination;
    destination.title = data.destination;
    exceptions.textContent = data.omitted
      ? t('另有 {n} 项超出记录上限，需从原位置重新选择。', '{n} more items exceed the history limit. Select them again at the source.', {n:data.omitted})
      : '';
    const position = issues.scrollTop;
    issues.replaceChildren(...data.items.map(issueRow));
    issues.scrollTop = position;
    selectionChanged();
  }

  function report(message, failed = false) {
    outcome.classList.toggle('error', failed);
    outcome.textContent = message;
  }

  async function inspectFailures(first = false, problem = '') {
    if (copying || recheck.disabled) return;
    const ticket = ++attempt;
    recheck.disabled = true;
    issues.inert = true;
    all.disabled = retryAll.disabled = true;
    report(t('正在检查所选项目…', 'Checking selected items…'));
    try {
      const data = await q.rpc('copy_failures', {id:reviewId});
      if (ticket !== attempt || !review.open) return;
      renderFailures(data, first || !batch);
      report(problem, !!problem);
    } catch (e) {
      if (ticket !== attempt || !review.open) return;
      batch = null;
      selected.clear();
      issues.replaceChildren();
      summary.hidden = true;
      selectionChanged();
      report(e.message || String(e), true);
    } finally {
      if (ticket === attempt) {
        recheck.disabled = false;
        issues.inert = false;
      }
    }
  }

  async function retryCopies(ids) {
    if (copying || recheck.disabled || !batch || !ids.length) return;
    const {id, revision, destination: target} = batch;
    copying = changing = true;
    reviewClose.disabled = recheck.disabled = issues.inert = true;
    selectionChanged();
    drawEntry();
    report(t('正在复制…', 'Copying…'));
    let problem;
    try {
      const data = await q.rpc('copy_retry', {id, revision, ids});
      if (!data.failed && !data.cancelled) {
        review.close();
        feedback(t('复制已完成，共 {n} 项。', 'Copy complete · {n} items.', {n:data.total}));
      } else {
        renderFailures(data);
        if (data.cancelled) report(t('已取消', 'Cancelled'));
        else if (data.copied) report(t('本次已复制 {n} 项。', 'Copied {n} items on this attempt.', {n:data.copied}));
        else report(t('未能复制所选项目，请查看下方原因。', 'Could not copy the selected items. See the details below.'), true);
      }
    } catch (e) {
      problem = e.message || String(e);
    } finally {
      copying = changing = false;
      reviewClose.disabled = recheck.disabled = issues.inert = false;
      selectionChanged();
      if (review.open && !review.contains(document.activeElement)) reviewClose.focus({preventScroll:true});
      drawEntry();
      load();
      for (const pane of [q.activePane(), q.otherPane()]) {
        if (pane && q.same(pane.path, target)) q.refresh(pane, true).catch(() => {});
      }
      if (q.searchOpen()) q.refresh(q.searchPane).catch(() => {});
    }
    if (problem && review.open) await inspectFailures(false, problem);
  }

  function drawEntry() {
    const n = running.size;
    const busy = changing || n > 0;
    const interruptedCopy = !busy && snapshot?.items.some(item => item.restored && item.copyFailures);
    entry.title = busy ? t('查看进行中的操作', 'View running operations') : t('查看文件操作记录', 'View file history');
    const failed = snapshot?.items.reduce((sum, item) => sum + (item.copyFailures || 0), 0) || 0;
    if (!busy && failed) entry.title = t('查看未完成的复制项 ({n})', 'Review incomplete copies ({n})', {n: failed});
    if (interruptedCopy) entry.title = interrupted() + ' · ' + entry.title;
    entry.setAttribute('aria-label', entry.title);
    entry.classList.toggle('running', busy);
    entry.classList.toggle('interrupted', !!interruptedCopy);
    const caption = busy ? t('进行中', 'Running') : interruptedCopy ? interrupted() : title();
    entry.replaceChildren(icon('ops-history'), el('span', 'ops-caption', caption));
    if (n > 1) entry.append(el('span', '', String(n)));
    if (!busy && failed) entry.append(el('span', 'ops-badge', failed > 99 ? '99+' : String(failed)));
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
    for (const [control, action, caption] of [
      [undo, 'undo', t('撤销', 'Undo')],
      [redo, 'redo', t('重做', 'Redo')],
    ]) {
      const shortcut = window.FileSkiffShortcuts.first(action);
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
    if (confirmClear) {
      help.textContent = snapshot?.items.some(item => item.persisted)
        ? t('清空操作记录和已保存的恢复记录？源文件和已复制的文件都会保留。', 'Clear history and saved recovery records? Your files will stay in place.')
        : t('清空后无法撤销历史操作，文件会保留。', 'Clearing removes undo history. Your files stay in place.');
    } else {
      help.textContent = t('仅支持撤销单项重命名和可验证的同卷移动。', 'Undo is available for single renames and verified moves on the same drive.');
    }
  }

  function confirmDismiss(item, anchor) {
    if (changing || running.size || snapshot?.busy || !item.persisted || !dialog.open || review.open) return;
    confirmClear = false;
    renderTools();
    const prompt = el('dialog', 'dialog copy-dismiss-dialog');
    prompt.id = 'copyDismissDialog';
    const caption = el('h2', '', t('放弃这条复制记录的恢复？', 'Dismiss this recovery record?'));
    caption.id = 'copyDismissTitle';
    prompt.setAttribute('aria-labelledby', caption.id);
    const note = el('p', '', t(
      '只移除这条记录。源文件、已复制的文件和其他操作记录都会保留。',
      'Only this record will be removed. Source files, completed copies and other records will stay in place.'));
    note.id = 'copyDismissNote';
    prompt.setAttribute('aria-describedby', note.id);
    const route = el('div', 'copy-dismiss-route');
    route.append(el('bdi', '', item.source), el('bdi', '', item.target));
    const controls = el('div', 'dialog-actions');
    const keep = button('copyDismissCancel', () => prompt.close());
    keep.textContent = t('取消', 'Cancel');
    keep.autofocus = true;
    const remove = button('copyDismissConfirm', async () => {
      if (changing || !prompt.open || !dialog.open) return;
      if (running.size || snapshot?.busy || !snapshot?.items.includes(item)) {
        prompt.close();
        feedback(t('操作记录已变化，请刷新后重试。', 'History changed. Refresh and try again.'), true);
        return;
      }
      changing = keep.disabled = remove.disabled = true;
      ++version;
      clearTimeout(retry);
      renderTools();
      try {
        snapshot = await rpc('dismiss', item.id);
        feedback(t('已放弃此项恢复。', 'Recovery record dismissed.'));
      } catch (error) {
        snapshot = null;
        feedback(error.message || String(error), true);
      } finally {
        changing = false;
        prompt.close();
        drawEntry();
        render();
        if (dialog.open && !snapshot) load();
      }
    });
    remove.textContent = dismissLabel();
    controls.append(keep, remove);
    prompt.append(caption, route, note, controls);
    prompt.addEventListener('cancel', event => { if (changing) event.preventDefault(); });
    prompt.addEventListener('close', () => {
      prompt.remove();
      if (dialog.open && !review.open && !dialog.contains(document.activeElement))
        (anchor.isConnected ? anchor : close).focus({ preventScroll: true });
    }, { once: true });
    document.body.append(prompt);
    prompt.showModal();
  }

  function row(item) {
    const state = item.undone ? 'undone' : item.state;
    const detail = el('details', 'ops-row ' + state);
    detail.classList.toggle('ops-restored', !!item.restored);
    detail.dataset.id = item.id;
    const summary = el('summary');
    const body = el('div', 'ops-copy');
    const name = el('strong');
    name.append(el('bdi', '', item.source ? q.basename(item.source) : label(item.kind)));
    // A restored source is the first unfinished path, not the first
    // item in the original batch. The progress counter still uses that batch.
    const namedCount = item.restored ? item.copyFailures : item.count;
    if (namedCount > 1) {
      name.append(el('span', 'ops-count', t('另有 {n} 项', '+ {n} more', {n:namedCount-1})));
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
    if (item.copyFailures) {
      const review = button('review-' + item.id, event => {
        event.preventDefault();
        event.stopPropagation();
        showFailures(item.id);
      });
      review.className = 'ops-review';
      review.setAttribute('aria-haspopup', 'dialog');
      review.textContent = t('查看未完成项 ({n})', 'Review incomplete items ({n})', {n: item.copyFailures});
      const group = el('div', 'ops-recovery');
      const state = el('span', 'ops-retention', item.restored
        ? t('上次中断', 'Restored after restart') : retention(item));
      state.title = requirements();
      state.classList.toggle('saved', !!item.persisted);
      group.append(review, state);
      if (item.persisted) {
        const dismiss = button('dismiss-' + item.id, event => {
          event.preventDefault();
          event.stopPropagation();
          confirmDismiss(item, dismiss);
        });
        dismiss.textContent = dismissLabel();
        dismiss.className = 'ops-dismiss';
        dismiss.setAttribute('aria-haspopup', 'dialog');
        dismiss.disabled = changing || !!running.size || !!snapshot?.busy;
        group.append(dismiss);
      }
      summary.append(group);
    }
    detail.append(summary);
    for (const [text, path] of [
      [item.restored ? t('未完成的复制项', 'Incomplete copies')
        : item.count > 1 ? t('首项', 'First item') : t('来源', 'From'), item.source],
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

  async function load(restore = false) {
    const ticket = ++version;
    clearTimeout(retry);
    try {
      if (restore) checked = true;
      const data = restore ? await q.rpc('operations', { action: 'status', restore: true }) : await rpc('status');
      if (ticket !== version || changing) return;
      snapshot = data;
      drawEntry();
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
    load(true);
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
    if (changing || running.size || review.open) return;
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
      if (dialog.open) render();
      if (failed || dialog.open || snapshot?.items.some(row => row.copyFailures)) load();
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
    if (event.defaultPrevented || event.isComposing || q.pageFor()) return;
    const action = window.FileSkiffShortcuts.action(event);
    if (!['undo', 'redo'].includes(action) || event.target.isContentEditable ||
        event.target.closest?.('input,textarea,select,[role="textbox"],.monitor-dialog,.pdf-reader,.office-reader') ||
        document.querySelector('dialog:modal:not(#operationsDialog), #menu:not([hidden])')) return;
    event.preventDefault();
    if (!event.repeat && !confirmClear) run(action);
  });
  onChange(() => { drawEntry(); render(); });
  drawEntry();
  // No automatic retries, dialogs or file checks. Opening History always
  // requests a fresh snapshot in case another window claimed a batch.
  const startup = () => { if (!checked && !dialog.open && !changing) load(true); };
  function scheduleStartup() {
    if (window.requestIdleCallback) window.requestIdleCallback(startup, { timeout: 1200 });
    else setTimeout(startup, 180);
  }
  if (document.documentElement.hasAttribute("data-desktop-warm")) {
    document.addEventListener("fileskiff:desktop-activated", scheduleStartup, { once: true });
  } else if(!document.documentElement.hasAttribute("data-desktop-look")) scheduleStartup();
  window.FileSkiffOperations = { track, show: open };
})();
