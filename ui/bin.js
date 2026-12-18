(() => {
  'use strict';
  const q = window.Qingyu;
  const { t, locale, quantity } = window.FileSkiffI18n;
  const rowHeight = 39;
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  function icon(key) {
    const node = el('span', 'icon icon-' + key);
    node.setAttribute('aria-hidden', 'true');
    return node;
  }
  function button(id, text, glyph, action, compact = false) {
    const node = el('button', compact ? 'icon-button' : 'tool-button');
    node.type = 'button';
    if (id) node.id = id;
    node.title = text;
    node.setAttribute('aria-label', text);
    if (glyph) node.append(icon(glyph));
    if (!compact) node.append(el('span', '', text));
    node.addEventListener('click', action);
    return node;
  }
  // Never ask the shell to resolve the path of a deleted item.
  function fileIcon(item) {
    if (item.isDir) return icon('folder');
    const ext = item.name.split('.').pop().toLowerCase();
    if (/^(zip|7z|tar|bz2|rar|gz|xz)$/.test(ext)) return icon('archive');
    if (/^(jpg|jpeg|png|gif|bmp|webp|heic|svg|avif)$/.test(ext)) return icon('bin-picture');
    if (/^(mp4|mkv|mov|wav|mp3|webm|avi|flac)$/.test(ext)) return icon('bin-media');
    return icon('preview');
  }
  // One view of the active job moves between the centered progress dialog
  // and the strip above the list. Minimizing never cancels or resubmits.
  let nextJob = 0;
  function activity(panel, controls) {
    const notice = el('div', 'bin-notice');
    notice.id = 'binNotice';
    notice.hidden = true;
    const dialog = el('dialog', 'dialog bin-progress-dialog');
    dialog.id = 'binProgressDialog';
    dialog.setAttribute('aria-labelledby', 'binProgressTitle');
    dialog.setAttribute('aria-describedby', 'binProgressDetail');
    const body = el('div', 'bin-progress');
    const marker = el('span', 'bin-progress-symbol');
    marker.setAttribute('aria-hidden', 'true');
    const title = el('strong');
    title.id = 'binProgressTitle';
    const detail = el('span', 'bin-progress-detail');
    detail.id = 'binProgressDetail';
    const bar = el('progress');
    bar.id = 'binProgress';
    bar.setAttribute('aria-labelledby', title.id);
    bar.setAttribute('aria-describedby', detail.id);
    const status = el('div', 'bin-progress-text');
    status.setAttribute('role', 'status');
    status.setAttribute('aria-atomic', 'true');
    status.append(title, detail);
    body.append(marker, status, bar);
    const minimize = button('binMinimize', t('收起', 'Minimize'), '', collapse);
    const expand = button('binExpand', t('查看进度', 'Show progress'), '', expandProgress);
    const dismiss = button('binDismiss', t('关闭', 'Close'), 'close', reset, true);
    notice.append(body, expand, dismiss);
    dialog.append(minimize);
    controls.after(notice);
    panel.append(dialog);
    let run = null;
    function collapse() {
      if (!dialog.open) return;
      dialog.close();
      notice.prepend(body);
      notice.hidden = false;
      if (run && active()) expand.focus({preventScroll:true});
    }
    dialog.addEventListener('cancel', event => {
      event.preventDefault();
      collapse();
    });
    function expandProgress() {
      if (!run || dialog.open || !active()) return;
      notice.hidden = true;
      dialog.prepend(body);
      dialog.showModal();
      minimize.focus({preventScroll:true});
    }
    function reset() {
      if (!run) notice.hidden = true;
    }
    const stages = ['checking','processing','verifying','refreshing'];
    function progress(job, phase, done, total) {
      if (!run || run.job !== job || total !== run.total ||
          !Number.isSafeInteger(done) || done < 0 || done > total ||
          !stages.includes(phase) || stages.indexOf(phase) < stages.indexOf(run.phase) ||
          (phase === run.phase && done < run.done)) return;
      run.phase = phase;
      run.done = done;
      if (phase === 'processing') {
        bar.value = done;
        detail.textContent = t('已处理 {done} / {total} 项', 'Processed {done} of {total}', {done,total});
      } else {
        bar.removeAttribute('value');
        detail.textContent = phase === 'checking' ? t('正在核对 {n} 个项目…', 'Checking {n} items…', {n:total})
          : phase === 'verifying' ? t('正在核实操作结果…', 'Verifying the result…')
          : t('正在刷新回收站…', 'Refreshing the Recycle Bin…');
      }
    }
    function start(restoring, emptying, total) {
      const job = ++nextJob;
      run = {job, total};
      notice.dataset.state = 'running';
      title.textContent = emptying ? t('正在清空回收站…', 'Emptying the Recycle Bin…')
        : restoring ? t('正在还原…', 'Restoring…') : t('正在永久删除…', 'Deleting permanently…');
      marker.textContent = '';
      bar.max = total;
      bar.hidden = expand.hidden = notice.hidden = false;
      dismiss.hidden = true;
      progress(job, 'checking', 0, total);
      if (emptying) expandProgress();
      return job;
    }
    function finish(state, message, extra) {
      run = null;
      collapse();
      notice.dataset.state = state;
      title.textContent = message;
      detail.textContent = extra;
      marker.textContent = state === 'success' ? '✓' : '!';
      bar.hidden = expand.hidden = true;
      dismiss.hidden = false;
      notice.hidden = false;
      if (!active() || !panel.isConnected) q.toast([message, extra].filter(Boolean).join(' · '), state !== 'success');
    }
    return {start, progress, finish, reset, collapse};
  }

  const active = () => q.pageFor()?.kind === 'recycleBin';
  function build(previous) {
    const title = t('回收站', 'Recycle Bin');
    const invalid = t('操作结果无效。', 'Invalid operation result.');
    const collator = new Intl.Collator(locale(), { numeric:true, sensitivity:'base' });
    const date = new Intl.DateTimeFormat(locale(), {
      year:'numeric', month:'2-digit', day:'2-digit', hour:'2-digit', minute:'2-digit', hourCycle:'h23'
    });
    const selected = new Set();
    let items = [], view = [], partial = false, busy = false, mutating = false;
    let loadError = '', pending = null, cursor = -1, anchor = -1;
    let order = 'deleted', descending = true;
    const panel = el('section', 'bin-view');
    panel.id = 'binView';
    panel.setAttribute('aria-labelledby', 'binTitle');
    panel.style.setProperty('--bin-row-height', rowHeight + 'px');
    const main = el('div', 'bin-main');
    const header = el('header', 'bin-header');
    const heading = el('h2', '', title);
    heading.id = 'binTitle';
    const count = el('span', 'bin-total');
    const empty = button('binEmpty', t('清空回收站', 'Empty Recycle Bin'), 'recycle', () => ask(true));
    const refresh = button('binRefresh', t('刷新', 'Refresh'), 'refresh', () => load(), true);
    const back = button('binBack', t('后退','Back'), 'back', () => q.leavePage(), true);
    header.append(back, heading, count, empty, refresh);

    const controls = el('div', 'bin-tools');
    const field = el('div', 'bin-search');
    const input = el('input');
    input.type = 'search';
    input.id = 'binFilter';
    input.placeholder = t('搜索名称或原位置', 'Search names or original locations');
    input.setAttribute('aria-label', input.placeholder);
    input.autocomplete = 'off';
    input.spellcheck = false;
    field.append(icon('search'), input);
    const restore = button('binRestore', t('还原所选', 'Restore selected'), 'bin-restore', () => {
      if (!blocked() && selected.size) perform('restore', [...selected]);
    });
    const copy = button('binCopy', t('复制原路径', 'Copy original path'), 'copy', copyPaths);
    const remove = button('binDelete', t('永久删除', 'Delete permanently'), 'recycle', () => ask(false));
    controls.append(field, restore, copy, remove);

    const warning = el('div', 'bin-warning');
    warning.hidden = true;
    const errors = el('details', 'bin-errors');
    errors.id = 'binErrors';
    errors.hidden = true;
    const grid = el('div', 'bin-grid');
    const columns = el('div', 'bin-columns');
    const all = el('input');
    all.id = 'binAll';
    all.type = 'checkbox';
    all.title = t('全选当前结果', 'Select all results');
    all.setAttribute('aria-label', all.title);
    columns.append(all);
    const sorts = [];
    for (const [key, label] of [
      ['name', t('名称', 'Name')], ['original', t('原位置', 'Original location')],
      ['deleted', t('删除时间', 'Date deleted')], ['size', t('大小', 'Size')]
    ]) {
      const sort = button('', label, '', () => {
        if (blocked()) return;
        descending = order === key ? !descending : key === 'deleted' || key === 'size';
        order = key;
        rebuild();
      });
      sort.className = 'bin-sort';
      sort.dataset.sort = key;
      sorts.push(sort);
      columns.append(sort);
    }

    const list = el('div', 'bin-list');
    list.id = 'binList';
    list.tabIndex = 0;
    list.setAttribute('role', 'listbox');
    list.setAttribute('aria-label', title);
    list.setAttribute('aria-multiselectable', 'true');
    const rows = el('div', 'bin-rows');
    const placeholder = el('div', 'bin-placeholder');
    placeholder.id = 'binPlaceholder';
    const message = el('div');
    const retry = button('binRetry', t('重试', 'Retry'), 'refresh', () => load());
    placeholder.append(icon('recycle'), message, retry);
    list.append(rows, placeholder);
    grid.append(columns, list);

    const footer = el('footer', 'bin-footer');
    const status = el('span', 'bin-status');
    status.id = 'binStatus';
    status.setAttribute('role', 'status');
    const feedback = el('span', 'bin-feedback');
    feedback.setAttribute('role', 'status');
    footer.append(status, feedback);
    main.append(header, controls, warning, grid, errors, footer);
    const task = activity(panel, controls);
    const prompt = el('section', 'bin-prompt');
    prompt.id = 'binPrompt';
    prompt.setAttribute('role', 'alertdialog');
    prompt.setAttribute('aria-labelledby', 'binQuestion');
    prompt.setAttribute('aria-describedby', 'binExplanation');
    const question = el('strong');
    question.id = 'binQuestion';
    const explanation = el('div', '', t('此操作无法撤销。', 'This cannot be undone.'));
    explanation.id = 'binExplanation';
    const details = el('div', 'bin-targets');
    const cancel = button('binCancel', t('取消', 'Cancel'), '', cancelDelete);
    const confirm = button('binConfirm', t('永久删除', 'Delete permanently'), '', () => {
      if (!pending || busy) return;
      const {ids, trigger} = pending;
      hidePrompt();
      perform('delete', ids, trigger === empty);
    });
    prompt.append(question, explanation, details, cancel, confirm);
    prompt.hidden = true;
    // Emptying the bin needs a decision in the center of the window.
    // Selected items keep their inline confirmation and the same ID checks.
    const emptyDialog = el('dialog', 'dialog bin-empty-dialog');
    emptyDialog.id = 'binEmptyDialog';
    emptyDialog.setAttribute('role', 'alertdialog');
    emptyDialog.setAttribute('aria-labelledby', question.id);
    emptyDialog.setAttribute('aria-describedby', explanation.id);
    const warningText = el('div', 'bin-empty-text');
    const disclosure = el('details', 'bin-empty-details');
    disclosure.append(el('summary', '', t('详细信息', 'Details')));
    const buttons = el('footer', 'bin-empty-buttons');
    emptyDialog.append(icon('recycle'), warningText, buttons);
    emptyDialog.addEventListener('cancel', event => {
      event.preventDefault();
      cancelDelete();
    });
    panel.append(main, prompt, emptyDialog);

    function blocked() {
      return !panel.isConnected || busy || !!pending || !!loadError;
    }
    function update() {
      const n = selected.size;
      const locked = blocked();
      const filtered = !!input.value.trim();
      back.disabled = mutating;
      refresh.disabled = retry.disabled = busy || !!pending;
      input.disabled = mutating;
      restore.disabled = copy.disabled = remove.disabled = locked || !n;
      empty.disabled = locked || filtered || partial || !items.length;
      all.disabled = locked || !view.length;
      all.checked = !!n && n === view.length;
      all.indeterminate = !!n && n < view.length;
      list.setAttribute('aria-busy', String(busy));
      list.tabIndex = view.length && !locked ? 0 : -1;
      for (const sort of sorts) {
        sort.disabled = locked || !items.length;
        sort.setAttribute('aria-pressed', String(sort.dataset.sort === order));
        sort.dataset.direction = sort.dataset.sort === order ? (descending ? 'desc' : 'asc') : '';
      }
      count.textContent = loadError || busy ? '' : quantity(items.length);
      if (mutating || busy || loadError) status.textContent = '';
      else if (n) status.textContent = t('已选择 {n} 项', '{n} selected', {n});
      else status.textContent = filtered ? t('找到 {n} 项', '{n} results', {n:view.length}) : '';
      for (const line of rows.children) {
        const checked = selected.has(line.dataset.id);
        line.setAttribute('aria-selected', String(checked));
        line.firstElementChild.checked = checked;
        line.classList.toggle('focused', +line.dataset.index === cursor);
      }
      if (cursor >= 0 && rows.querySelector('#binOption' + cursor)) {
        list.setAttribute('aria-activedescendant', 'binOption' + cursor);
      } else list.removeAttribute('aria-activedescendant');
    }
    function row(item, i) {
      const line = el('div', 'bin-row');
      line.dataset.id = item.id;
      line.dataset.index = String(i);
      line.id = 'binOption' + i;
      line.setAttribute('role', 'option');
      line.setAttribute('aria-setsize', String(view.length));
      line.setAttribute('aria-posinset', String(i + 1));
      const check = el('input', 'bin-check');
      check.type = 'checkbox';
      check.tabIndex = -1;
      check.setAttribute('aria-label', item.name);
      const name = el('span', 'bin-name');
      name.append(fileIcon(item), el('bdi', '', item.name));
      const folder = el('bdi', 'bin-original', item.parent);
      const time = el('span', 'bin-date', item.deleted == null ? '—' : date.format(item.deleted));
      const bytes = el('span', 'bin-bytes', item.size == null ? '—' : q.formatSize(item.size));
      line.title = item.original;
      line.append(check, name, folder, time, bytes);
      return line;
    }
    let startAt = -1, stopAt = -1;
    function paint(force = false) {
      const virtual = view.length > 140;
      const start = virtual ? Math.max(0, Math.floor(list.scrollTop / rowHeight) - 5) : 0;
      const stop = virtual ? Math.min(view.length, Math.ceil((list.scrollTop + list.clientHeight) / rowHeight) + 5) : view.length;
      if (!force && start === startAt && stop === stopAt) return;
      startAt = start;
      stopAt = stop;
      const batch = document.createDocumentFragment();
      for (let i = start; i < stop; ++i) batch.append(row(view[i], i));
      rows.style.paddingTop = start * rowHeight + 'px';
      rows.style.paddingBottom = (view.length - stop) * rowHeight + 'px';
      rows.replaceChildren(batch);
      update();
    }
    function rebuild() {
      const needle = input.value.trim().toLowerCase();
      view = items.filter(item => !needle || item.original.toLowerCase().includes(needle) || item.name.toLowerCase().includes(needle));
      const numeric = order === 'size' || order === 'deleted';
      const key = order === 'original' ? 'parent' : order;
      view.sort((a, b) => {
        if (a[key] == null || b[key] == null) return Number(a[key] == null) - Number(b[key] == null);
        return (descending ? -1 : 1) * (numeric ? a[key] - b[key] : collator.compare(a[key], b[key]));
      });
      cursor = anchor = -1;
      list.scrollTop = 0;
      placeholder.hidden = !!view.length;
      retry.hidden = !loadError;
      if (!view.length) {
        placeholder.classList.toggle('failed', !!loadError);
        message.textContent = loadError || (busy ? t('正在读取…', 'Loading…')
          : needle ? t('没有匹配项', 'No matches')
          : partial ? t('未能读取回收站中的项目', 'Could not read items from the Recycle Bin')
          : t('回收站是空的', 'The Recycle Bin is empty'));
      }
      paint(true);
    }
    function select(index, toggle, range) {
      if (blocked() || !view[index]) return;
      if (!toggle) selected.clear();
      if (range && anchor >= 0) {
        for (let i = Math.min(index, anchor); i <= Math.max(index, anchor); ++i) selected.add(view[i].id);
      } else {
        const id = view[index].id;
        if (toggle && selected.has(id)) selected.delete(id);
        else selected.add(id);
        anchor = index;
      }
      cursor = index;
      list.focus({preventScroll:true});
      update();
    }
    function selectAll(checked) {
      if (blocked()) return;
      selected.clear();
      if (checked) for (const item of view) selected.add(item.id);
      anchor = cursor = -1;
      update();
    }

    function clearErrors() {
      errors.hidden = true;
      errors.replaceChildren();
    }
    function showErrors(failed) {
      if (!failed.length) return;
      const label = t('未完成 {n} 项', '{n} failed', {n:failed.length});
      const lines = el('div');
      for (const failure of failed.slice(0, 100)) {
        lines.append(el('p', '', [failure.name, failure.message].filter(Boolean).join(' · ')));
      }
      if (failed.length > 100) lines.append(el('p', '', t('仅显示前 100 项', 'Showing the first 100 items')));
      errors.replaceChildren(el('summary', '', label), lines);
      errors.hidden = false;
      errors.open = true;
    }
    async function load(preserve = false) {
      if (busy || pending || !panel.isConnected) return;
      busy = true;
      items = [];
      selected.clear();
      loadError = '';
      partial = false;
      warning.hidden = true;
      if (!preserve) {
        task.reset();
        clearErrors();
        feedback.textContent = '';
      }
      rebuild();
      try {
        const result = await q.rpc('bin', {action:'list'});
        if (!panel.isConnected) return;
        const ids = new Set();
        if (!Array.isArray(result?.items) || typeof result.truncated !== 'boolean' ||
            !Number.isSafeInteger(result.skipped) || result.skipped < 0) throw Error(invalid);
        items = result.items.map(item => {
          if (typeof item?.id !== 'string' || !item.id || ids.has(item.id) ||
              typeof item.name !== 'string' || !item.name || typeof item.original !== 'string' || !item.original) {
            throw Error(invalid);
          }
          ids.add(item.id);
          return {
            ...item, parent:q.parentOf(item.original) || item.original,
            deleted:Number.isFinite(item.deleted) && Math.abs(item.deleted) <= 8.64e15 ? item.deleted : null,
            size:Number.isFinite(item.size) && item.size >= 0 ? item.size : null
          };
        });
        partial = result.truncated || result.skipped > 0;
        if (partial) {
          warning.textContent = t('列表不完整，无法清空回收站。', 'The list is incomplete. Emptying the Recycle Bin is disabled.')
            + (result.skipped ? ' ' + t('已跳过 {n} 项。', 'Skipped {n} items.', {n:result.skipped}) : '');
          warning.hidden = false;
        }
      } catch (error) {
        loadError = error.message || String(error);
      } finally {
        busy = false;
        if (panel.isConnected) rebuild();
      }
    }
    async function copyPaths() {
      if (blocked() || !selected.size) return;
      const text = view.filter(item => selected.has(item.id)).map(item => item.original).join('\r\n');
      copy.disabled = true;
      try {
        await q.rpc('copy_text', {text});
        if (panel.isConnected && !busy) feedback.textContent = t('已复制路径', 'Path copied');
      } catch (error) {
        if (panel.isConnected && !busy) showErrors([{message:error.message || String(error)}]);
      } finally { update(); }
    }
    function ask(everything) {
      if (blocked() || (everything ? empty.disabled : remove.disabled)) return;
      if (everything && (partial || input.value.trim() || view.length !== items.length)) return;
      const targets = view.filter(item => everything || selected.has(item.id));
      if (!targets.length) return;
      // Retain only IDs from this exact snapshot. A new arrival in the bin
      // cannot be added to a batch after the user has read the confirmation.
      pending = {ids:targets.map(item => item.id), trigger:everything ? empty : remove};
      question.textContent = everything
        ? t('永久删除回收站中的全部 {n} 项？', 'Permanently delete all {n} items in the Recycle Bin?', {n:targets.length})
        : t('永久删除所选的 {n} 项？', 'Permanently delete {n} selected items?', {n:targets.length});
      details.textContent = targets.slice(0, 10).map(item =>
        item.deleted == null ? item.original : date.format(item.deleted) + '  ·  ' + item.original
      ).join('\n') + (targets.length > 10 ? '\n…' : '');
      if (everything) {
        disclosure.open = false;
        disclosure.append(details);
        warningText.append(question, explanation, disclosure);
        buttons.append(cancel, confirm);
        cancel.autofocus = true;
        emptyDialog.showModal();
      } else {
        main.inert = true;
        prompt.hidden = false;
      }
      details.scrollTop = 0;
      update();
      cancel.focus({preventScroll:true});
    }
    function hidePrompt() {
      pending = null;
      if (emptyDialog.open) {
        emptyDialog.close();
        cancel.autofocus = false;
        prompt.append(question, explanation, details, cancel, confirm);
      }
      prompt.hidden = true;
      main.inert = false;
      details.textContent = '';
    }
    function cancelDelete() {
      if (!pending) return;
      const trigger = pending.trigger;
      hidePrompt();
      update();
      trigger.focus();
    }
    async function perform(action, ids, emptying = false) {
      if (blocked() || !ids.length) return;
      const restoring = action === 'restore';
      busy = mutating = true;
      feedback.textContent = '';
      clearErrors();
      update();
      const job = task.start(restoring, emptying, ids.length);
      let result = null;
      try {
        const args = restoring ? {action, ids, job} : {action, ids, job, acknowledged:true};
        const reply = await q.rpc('bin', args);
        if (!Number.isInteger(reply?.succeeded) || reply.succeeded < 0 || !Array.isArray(reply.failed) ||
            reply.succeeded + reply.failed.length !== ids.length ||
            !reply.failed.every(item => typeof item?.message === 'string')) throw Error(invalid);
        result = reply;
        showErrors(reply.failed);
        if (restoring && reply.succeeded) {
          const parents = new Set(items.filter(item => selected.has(item.id)).map(item => item.parent.toLowerCase()));
          for (const pane of [q.activePane(), q.otherPane()]) {
            if (pane?.key && !pane.loading && parents.has(pane.path.toLowerCase())) q.refresh(pane);
          }
        }
      } catch (error) {
        showErrors([{message:error.message || String(error)}]);
      } finally {
        // Verification, completion and refreshing the UI are distinct. A
        // processed item is not necessarily deleted, and new items can arrive.
        task.progress(job, 'refreshing', 0, ids.length);
        busy = false;
        await load(true);
        const n = result?.succeeded ?? 0;
        const failed = result?.failed.length ?? 0;
        const state = !result ? 'unknown' : !n ? 'error' : failed || loadError ? 'partial' : 'success';
        const message = !result ? t('无法确认操作结果', 'Could not verify the result')
          : !n ? (restoring ? t('未能还原任何项目', 'Could not restore any items') : t('未能删除任何项目', 'Could not delete any items'))
          : restoring ? t('已还原 {n} 项', '{n} restored', {n})
          : emptying && !items.length && !partial && state === 'success'
            ? t('回收站已清空，永久删除了 {n} 项', 'Recycle Bin emptied · {n} permanently deleted', {n})
            : t('已永久删除 {n} 项', '{n} permanently deleted', {n});
        const extra = [
          failed ? t('未完成 {n} 项', '{n} failed', {n:failed}) : '',
          loadError ? t('列表刷新失败，请刷新后核对。', 'Refresh failed. Refresh the list to check.') : ''
        ].filter(Boolean).join(' · ');
        mutating = false;
        task.finish(state, message, extra);
        update();
        if (panel.isConnected && active()) input.focus({preventScroll:true});
      }
    }

    input.addEventListener('input', () => {
      selected.clear();
      rebuild();
    });
    all.addEventListener('change', () => selectAll(all.checked));
    list.addEventListener('click', event => {
      const target = event.target.closest('.bin-row');
      if (!target || blocked()) { update(); return; }
      select(+target.dataset.index, event.ctrlKey || (event.target.matches('.bin-check') && !event.shiftKey), event.shiftKey);
    });
    list.addEventListener('scroll', () => paint(), {passive:true});
    const resize = new ResizeObserver(() => paint(true));
    panel.addEventListener('keydown', event => {
      if (event.isComposing) return;
      const key = event.key;
      if (event.repeat && [' ', 'Enter', 'Delete'].includes(key)) event.preventDefault();
      if (key === 'F5' || (event.ctrlKey && key.toLowerCase() === 'r')) {
        event.preventDefault();
        if (!event.repeat && !pending && !busy) load();
        return;
      }
      if (pending || busy || event.altKey || event.metaKey) return;
      if (event.ctrlKey && key.toLowerCase() === 'f') {
        event.preventDefault(); input.focus(); input.select(); return;
      }
      if (!view.length || blocked()) return;
      if (event.target === input && key !== 'ArrowDown') return;
      if (event.ctrlKey && key.toLowerCase() === 'a') {
        event.preventDefault(); selectAll(true); list.focus(); return;
      }
      if (event.ctrlKey && key.toLowerCase() === 'c' && selected.size) {
        event.preventDefault();
        if (!event.repeat && !copy.disabled) copyPaths();
        return;
      }
      if (event.target !== input && !list.contains(event.target)) return;
      if (key === 'Delete' && !event.repeat) { event.preventDefault(); ask(false); return; }
      if (key === ' ') {
        event.preventDefault();
        if (!event.repeat) select(Math.max(cursor, 0), true, false);
        return;
      }
      const step = Math.max(1, Math.floor(list.clientHeight / rowHeight) - 1);
      const jump = {ArrowDown:1, ArrowUp:-1, PageDown:step, PageUp:-step};
      if (!Object.hasOwn(jump, key) && key !== 'Home' && key !== 'End') return;
      event.preventDefault();
      const next = key === 'Home' ? 0 : key === 'End' ? view.length - 1 :
        Math.min(view.length - 1, Math.max(0, cursor + jump[key]));
      const top = next * rowHeight;
      if (top < list.scrollTop) list.scrollTop = top;
      else if (top + rowHeight > list.scrollTop + list.clientHeight) list.scrollTop = top + rowHeight - list.clientHeight;
      paint();
      select(next, false, event.shiftKey);
    });
    if (previous) input.value = previous.input.value;
    return {
      panel, title, glyph: 'recycle', input,
      start() { resize.observe(list); load(); },
      mutating: () => mutating,
      progress: task.progress,
      focus: () => (pending ? cancel : input).focus({preventScroll:true}),
      dismiss: () => { task.collapse(); if (pending) { hidePrompt(); update(); } },
      dispose: () => { task.collapse(); if (pending) hidePrompt(); resize.disconnect(); panel.remove(); },
      goBack: () => { if (pending) cancelDelete(); else q.leavePage(); },
      refresh: () => load()
    };
  }

  window.FileSkiffBin = {
    show: () => q.showPage('recycleBin', build),
    progress: (job, phase, done, total) => q.pageOfKind('recycleBin')?.progress(job, phase, done, total)
  };
})();
