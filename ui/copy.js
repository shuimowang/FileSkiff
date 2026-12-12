(() => {
  'use strict';
  const q = window.Qingyu;
  const { t } = window.FileSkiffI18n;
  const panel = document.createElement('section');
  panel.id = 'copyProgress';
  panel.setAttribute('aria-label', t('复制', 'Copy'));
  if (panel.showPopover) panel.popover = 'manual';
  const rows = new Map();
  let pending = 0, timer = 0, serial = 0;

  function dismiss() {
    if (panel.hidePopover && panel.matches(':popover-open')) panel.hidePopover();
    panel.remove();
    panel.replaceChildren();
    rows.clear();
  }

  function make(id) {
    const row = document.createElement('article');
    const name = document.createElement('bdi');
    const detail = document.createElement('span');
    const stop = document.createElement('button');
    const bar = document.createElement('progress');
    row.dataset.task = id;
    stop.type = 'button';
    stop.addEventListener('click', () => {
      stop.disabled = true;
      request(id).catch(error => {
        stop.disabled = false;
        q.toast(error.message, true);
      });
    });
    row.append(name, detail, bar, stop);
    panel.append(row);
    return { row, name, detail, bar, stop };
  }

  function render(tasks) {
    if (!tasks.length) { dismiss(); return; }
    // A shelf copy can begin inside a modal and finish on the main screen.
    const host = [...document.querySelectorAll('dialog:modal')].at(-1) || document.body;
    if (panel.parentElement !== host) {
      dismiss();
      host.append(panel);
    }
    for (const [id, view] of rows) {
      if (!tasks.some(task => task.id === id)) {
        view.row.remove();
        rows.delete(id);
      }
    }
    for (const task of tasks) {
      const view = rows.get(task.id) || make(task.id);
      rows.set(task.id, view);
      const copy = t('正在复制…', 'Copying…');
      view.name.textContent = task.name || t('正在检查所选项目…', 'Checking selected items…');
      view.name.title = task.name;
      view.stop.disabled = task.cancelled;
      view.stop.textContent = task.cancelled ? t('正在取消…', 'Cancelling…') : t('取消', 'Cancel');
      view.bar.setAttribute('aria-label', copy + ' ' + task.name);
      const meter = task.totalBytes && task.name;
      if (!meter) view.bar.removeAttribute('value');
      else view.bar.value = Math.min(1, task.bytes / task.totalBytes);
      const n = Math.min(task.count, task.position ?? task.completed + Number(!!task.name));
      view.detail.textContent = (task.name ? copy + ' ' : '') + n + ' / ' + task.count +
        (meter ? ' · ' + q.formatSize(task.bytes) + ' / ' + q.formatSize(task.totalBytes) : '');
    }
    if (panel.showPopover && !panel.matches(':popover-open')) panel.showPopover();
  }

  async function request(cancel) {
    const id = ++serial;
    const tasks = await q.rpc('copy_status', cancel ? { cancel } : {});
    if (pending && serial === id) render(tasks);
  }
  async function poll() {
    timer = 0;
    try { await request(); } catch { /* A later poll can refresh a busy view. */ }
    if (pending && !timer) timer = setTimeout(poll, 130);
  }
  function finished() {
    if (--pending) return;
    ++serial;
    clearTimeout(timer);
    timer = 0;
    dismiss();
  }
  window.FileSkiffCopy = {
    track(task) {
      if (!pending++) timer = setTimeout(poll, 100);
      task.then(finished, finished).catch(() => {});
    },
  };
})();
