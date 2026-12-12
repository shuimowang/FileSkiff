(() => {
  'use strict';
  const q = window.Qingyu;
  const { t, quantity } = window.FileSkiffI18n;
  let running = false;
  let dialog;

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  }
  function icon(name) {
    const glyph = el('span', 'icon icon-' + name);
    glyph.setAttribute('aria-hidden', 'true');
    return glyph;
  }
  function button(cls, label, handler, glyph) {
    const control = el('button', cls);
    control.type = 'button';
    if (glyph) control.append(icon(glyph));
    control.append(el('span', '', label));
    control.addEventListener('click', handler);
    return control;
  }
  const canRetry = row => typeof row.failure.retry === 'string' && row.failure.retry.length > 0;
  const moved = count => t('已将 {items} 移到回收站', 'Moved {items} to the Recycle Bin', { items: quantity(count) });
  const summary = (total, left) => t('已移入 {done} / {total} 项 · 剩余 {left} 项',
    '{done} of {total} moved · {left} remaining', { done: total - left, total, left });

  // Only a receipt for this exact batch may mark any of its paths as completed.
  async function request(paths, retry) {
    const result = await q.rpc('recycle', { paths, retry });
    const valid = new Set(paths);
    // An initial selection can contain both a folder and its descendants.
    // The host coalesces those paths. A retry already contains distinct roots.
    if (!Number.isInteger(result?.total) || result.total < 1 || result.total > paths.length ||
        (retry && result.total !== paths.length) || !Array.isArray(result.failures) ||
        result.completed + result.failures.length !== result.total ||
        !result.failures.every(item => item && valid.delete(item.path))) {
      throw Error(t('操作结果无效。', 'Invalid operation result.'));
    }
    return result;
  }

  async function refresh(paths) {
    // Windows may finish after the active pane or selection has changed.
    const parents = new Set(paths.map(path => q.parentOf(path)?.toLowerCase()));
    const tasks = [];
    for (const pane of [q.activePane(), q.otherPane()]) {
      if (pane?.key != null && !pane.loading && parents.has(pane.path.toLowerCase())) tasks.push(q.refresh(pane));
    }
    if (q.searchOpen()) tasks.push(q.refresh(q.searchPane));
    await Promise.allSettled(tasks);
  }

  function show({ total, failures }) {
    const panel = dialog = el('dialog', 'dialog recycle-dialog');
    panel.id = 'recycleDialog';
    panel.setAttribute('aria-labelledby', 'recycleTitle');
    const header = el('header');
    const title = el('h2', '', t('未能移入回收站', 'Could not move to the Recycle Bin'));
    title.id = 'recycleTitle';
    const status = el('p', 'recycle-status');
    status.setAttribute('role', 'status');
    const caption = el('div');
    caption.append(title, status);
    header.append(icon('recycle'), caption);
    const list = el('div', 'recycle-list');
    list.id = 'recycleList';
    list.tabIndex = 0;
    const notice = el('p', 'recycle-notice');
    notice.setAttribute('role', 'alert');
    const foot = el('footer');
    const help = el('span', '', t('仅可重试能安全核验的项目。', 'Only verified items can be retried.'));
    const all = button('recycle-all primary', '', () => retry(rows.filter(canRetry)));
    all.id = 'recycleRetryAll';
    const close = button('', t('关闭', 'Close'), () => panel.close());
    close.id = 'recycleClose';
    close.autofocus = true;
    foot.append(help, all, close);
    let rows = failures.map(failure => ({ failure, revision: 0 }));
    let shown = 0, busy = false;
    const batch = 24;
    const more = button('recycle-more', t('显示更多', 'Show more'), () => append(batch));
    list.append(more);
    list.addEventListener('scroll', () => {
      if (list.scrollHeight - list.clientHeight - list.scrollTop < 96) append(batch);
    }, { passive: true });
    panel.append(header, list, notice, foot);
    document.body.append(panel);
    const current = () => dialog === panel && panel.open;
    panel.addEventListener('close', () => {
      if (dialog === panel) dialog = null;
      panel.remove();
    }, { once: true });

    function unlock(row,app,control) {
      if (!current() || busy || row.loading || !canRetry(row)) return;
      const revision = row.revision;
      const line = row.confirm;
      const prompt = el('p','',t('请求关闭下列窗口？请先保存打开的文档。','Ask this window to close? Save your documents first.'));
      const name = el('bdi','recycle-window',app.title);
      const buttons = el('div','recycle-actions');
      const cancel = button('',t('取消','Cancel'),()=>{
        line.replaceChildren();
        control.focus({preventScroll:true});
      });
      const confirm = button('recycle-confirm-close',t('请求关闭窗口','Ask window to close'),async()=>{
        if (!current() || busy || row.loading || row.revision !== revision || !confirm.isConnected) return;
        busy = true;
        update();
        const {path,retry} = row.failure;
        line.textContent = t('正在等待文件释放…','Waiting for the file to be released…');
        try {
          const result = await q.rpc('release_lock',{path,retry,ticket:app.ticket});
          if (!current() || row.revision !== revision) return;
          if (result.released) {
            row.info.replaceChildren();
            line.replaceChildren();
            row.reason.textContent=t('占用已解除。点击「重试」移入回收站。','Lock released. Click Retry to move the item to the Recycle Bin.');
            row.reason.classList.add('released');
          } else {
            line.textContent=t('已请求关闭。请处理应用中的保存提示，再刷新占用状态。','Close requested. Respond to any save prompt in the app, then refresh.');
          }
        } catch(error) {
          if(current() && row.revision===revision)line.textContent=error.message;
        } finally {
          busy=false;
          if(current()){
            row.info.querySelectorAll('.recycle-unlock').forEach(item=>item.remove());
            update();
            row.again.focus({preventScroll:true});
          }
        }
      });
      buttons.append(cancel,confirm);
      line.replaceChildren(prompt,name,buttons);
      cancel.focus({preventScroll:true});
      line.scrollIntoView({block:'nearest'});
    }

    function appRow(row,app) {
      const line=el('div','recycle-owner');
      const details=el('div','recycle-owner-details');
      details.append(el('bdi','',app.name+' · PID '+app.pid));
      line.append(details);
      if(app.ticket && app.title && canRetry(row)){
        const caption=el('bdi','recycle-window',app.title);
        caption.title=app.title;
        details.append(caption);
        const action=button('recycle-unlock',t('解除占用','Release lock'),()=>unlock(row,app,action));
        action.disabled=busy;
        line.append(action);
      } else {
        details.append(el('span','',t('请在应用中手动关闭文件。','Close the file in the app.')));
      }
      return line;
    }

    async function holders(row) {
      if (!current() || row.loading || !row.node?.isConnected) return;
      const revision = ++row.revision;
      row.loading = row.check.disabled = true;
      row.confirm.replaceChildren();
      row.reason.classList.remove('released');
      row.reason.textContent = row.failure.reason;
      row.info.textContent = t('正在读取…', 'Loading…');
      row.info.classList.remove('error');
      try {
        const apps = await q.rpc('file_holders', { path: row.failure.path, retry: row.failure.retry });
        if (!current() || revision !== row.revision) return;
        if (!apps.length) row.info.textContent = t('未检测到占用程序', 'No app detected');
        else {
          const names = apps.map(app => appRow(row, app));
          row.info.replaceChildren(el('span', '', t('可能正在使用此项目', 'May be in use by')), ...names);
        }
      } catch (error) {
        if (!current() || revision !== row.revision) return;
        row.info.classList.add('error');
        row.info.textContent = error.message;
      } finally {
        if (revision === row.revision) {
          row.check.lastElementChild.textContent = t('刷新', 'Refresh');
          row.loading = false;
          row.check.disabled = busy;
        }
      }
    }

    function renderItem(row) {
      const { path } = row.failure;
      const item = row.node = el('article', 'recycle-row');
      const label = el('strong', 'recycle-name');
      label.append(el('bdi', '', q.basename(path)));
      label.title = path;
      const address = el('bdi', 'recycle-path', path);
      const reason = row.reason = el('p', 'recycle-reason', row.failure.reason);
      const info = row.info = el('div', 'recycle-holders');
      info.setAttribute('role', 'status');
      const actions = el('div', 'recycle-actions');
      const checkLabel = t('查看占用程序', 'Check which apps are using this item');
      row.check = button('recycle-check', checkLabel, () => holders(row), 'refresh');
      row.check.title = checkLabel;
      const copyLabel = t('复制路径', 'Copy path');
      const copy = button('recycle-copy', copyLabel, async () => {
        copy.disabled = true;
        try {
          await q.rpc('copy_text', { text: path });
          if (!current()) return;
          copy.lastElementChild.textContent = t('已复制', 'Copied');
          setTimeout(() => { copy.lastElementChild.textContent = copyLabel; }, 1600);
        } catch (error) {
          if (current()) notice.textContent = error.message;
        } finally { copy.disabled = false; }
      }, 'copy');
      row.again = button('recycle-retry', t('重试', 'Retry'), () => retry([row]));
      row.again.disabled = busy || !canRetry(row);
      actions.append(row.check, copy, row.again);
      row.confirm=el('div','recycle-confirm');
      row.confirm.setAttribute('role','status');
      item.append(label, address, reason, info, row.confirm, actions);
      return item;
    }

    function append(count) {
      const end = Math.min(shown + count, rows.length);
      const fragment = document.createDocumentFragment();
      while (shown < end) fragment.append(renderItem(rows[shown++]));
      more.before(fragment);
      more.hidden = shown >= rows.length;
    }
    function update() {
      let eligible = 0;
      for (const row of rows) {
        if (canRetry(row)) eligible++;
        if (row.again) {
          row.again.disabled = busy || !canRetry(row);
          row.check.disabled = busy || row.loading;
          row.info.querySelectorAll('.recycle-unlock').forEach(b=>b.disabled=busy);
          row.confirm.querySelectorAll('button').forEach(b=>b.disabled=busy);
        }
      }
      status.textContent = summary(total, rows.length);
      help.hidden = eligible === rows.length;
      all.disabled = busy || !eligible;
      all.textContent = busy ? t('正在重试…', 'Retrying…')
        : t('重试剩余项', 'Retry remaining') + ' (' + eligible + ')';
    }

    async function retry(targets) {
      if (!current() || running || !targets.length || !targets.every(canRetry)) return;
      running = busy = true;
      const paths = targets.map(row => row.failure.path);
      const tokens = targets.map(row => row.failure.retry);
      notice.textContent = '';
      update();
      try {
        const result = await request(paths, tokens);
        const attempted = new Set(targets);
        const failed = new Map(result.failures.map(item => [item.path, item]));
        rows = rows.filter(row => {
          if (!attempted.has(row)) return true;
          ++row.revision;
          const next = failed.get(row.failure.path);
          if (!next) {
            if (row.node) { row.node.remove(); shown--; }
            return false;
          }
          row.failure = next;
          if (row.node) {
            row.confirm.replaceChildren();
            row.reason.classList.remove('released');
            row.reason.textContent = next.reason;
            row.info.replaceChildren();
            row.loading = row.check.disabled = false;
            row.check.lastElementChild.textContent = row.check.title;
          }
          return true;
        });
        if (!rows.length || !current()) {
          if (current()) panel.close();
          q.toast(rows.length ? summary(total, rows.length) : moved(total), rows.length > 0);
        } else {
          append(Math.max(0, batch - shown));
          if (attempted.has(rows[0])) holders(rows[0]);
        }
        if (result.completed) await refresh(paths);
      } catch (error) {
        if (current()) notice.textContent = error.message;
        else q.toast(error.message, true);
      } finally {
        running = busy = false;
        if (current()) update();
      }
    }

    panel.addEventListener('cancel',event=>{
      const cancel=panel.querySelector('.recycle-confirm button');
      if(cancel){event.preventDefault();cancel.click();}
    });
    function present() {
      // Do not stack a late result over a dialog the user just opened.
      const other = document.querySelector('dialog:modal');
      if (other) { other.addEventListener('close', present, { once: true }); return; }
      panel.showModal();
      append(batch);
      update();
      holders(rows[0]);
    }
    present();
  }

  async function run(paths) {
    if (!paths.length || running || dialog) return;
    running = true;
    try {
      const result = await request(paths);
      if (result.failures.length) {
        show(result);
        if (result.completed) refresh(paths).catch(() => {});
      } else {
        q.toast(moved(result.completed));
        await refresh(paths);
      }
    } finally { running = false; }
  }
  window.FileSkiffRecycle = { run };
})();
