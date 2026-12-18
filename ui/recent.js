(() => {
  'use strict';
  const q = window.Qingyu;
  const {t, locale, quantity} = window.FileSkiffI18n;
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  function icon(glyph) {
    const node = el('span', 'icon icon-' + glyph);
    node.setAttribute('aria-hidden', 'true');
    return node;
  }
  function button(cls, title, glyph, click) {
    const node = el('button', cls);
    node.type = 'button';
    if (glyph) {
      node.title = title;
      node.setAttribute('aria-label', title);
      node.append(icon(glyph));
    } else node.textContent = title;
    node.addEventListener('click', click);
    return node;
  }

  // Keep recording off the navigation critical path. A Clear or List must
  // never overtake a previous write from this window.
  let pending = Promise.resolve();
  function request(action, data = {}) {
    const reply = pending.then(() => q.rpc('recent', {action, ...data}));
    pending = reply.catch(() => {});
    return reply;
  }
  function record(path, isDir) {
    if (path) request('record', {path, isDir}).catch(() => {});
  }

  function build(previous) {
    const panel = el('section', 'recent-view');
    panel.id = 'recentView';
    panel.setAttribute('aria-labelledby', 'recentTitle');
    const heading = el('header', 'recent-heading');
    const title = el('h2', '', t('最近访问', 'Recent items'));
    title.id = 'recentTitle';
    const count = el('span', 'recent-total');
    const back = button('icon-button', t('后退','Back'), 'back', goBack);
    back.id = 'recentBack';
    const reload = button('icon-button', t('刷新','Refresh'), 'refresh', refresh);
    reload.id = 'recentRefresh';
    const clear = button('recent-clear', t('清空记录', 'Clear history'), '', () => confirmClear(true));
    clear.id = 'recentClear';
    heading.append(back, title, count, clear, reload);
    const search = el('div', 'recent-search');
    const input = el('input');
    input.id = 'recentFilter';
    input.type = 'search';
    input.placeholder = t('搜索名称或路径', 'Search names or paths');
    input.setAttribute('aria-label', input.placeholder);
    input.spellcheck = false;
    input.autocomplete = 'off';
    search.append(icon('search'), input);
    const tools = el('div','recent-tools');
    const tabs = el('div', 'recent-tabs');
    tools.append(search, tabs);
    const list = el('div', 'recent-list');
    const footer = el('footer', 'recent-footer');
    const recording = el('label', 'recent-record');
    const enabled = el('input', 'pref-switch');
    enabled.type = 'checkbox';
    enabled.id = 'recentEnabled';
    enabled.setAttribute('role', 'switch');
    recording.append(enabled, el('span', '', t('记录最近访问', 'Keep recent items')));
    const note = el('span', 'recent-note');
    note.setAttribute('role', 'status');
    footer.append(recording, note);
    const prompt = el('div', 'recent-confirm');
    prompt.setAttribute('role', 'alert');
    const cancel = button('', t('取消', 'Cancel'), '', () => confirmClear(false));
    const yes = button('primary', t('清空', 'Clear'), '', () => mutate('clear'));
    yes.id = 'recentConfirmClear';
    prompt.append(el('span', '', t('清空全部访问记录？文件和文件夹会保留。', 'Clear all history? Files and folders will be kept.')), cancel, yes);
    prompt.hidden = true;

    const saved = previous?.snapshot();
    let history = null, downloads = null, mode = saved?.mode || 'all', busy = false;
    let downloadEpoch = 0, downloading = false;
    input.value = saved?.filter || '';
    let error = '', downloadError = '';
    const date = new Intl.DateTimeFormat(locale(), {year:'numeric',month:'short',day:'numeric'});
    const clock = new Intl.DateTimeFormat(locale(), {hour:'2-digit',minute:'2-digit'});
    const day = value => new Date(value).toDateString();
    const today = day(Date.now()), yesterdayDate = new Date();
    yesterdayDate.setDate(yesterdayDate.getDate() - 1);
    const yesterday = day(yesterdayDate);

    function goBack() {
      if (!prompt.hidden) confirmClear(false);
      else q.leavePage();
    }
    function refresh() {
      if (busy || !prompt.hidden) return;
      if (mode === 'downloads') loadDownloads();
      else mutate('list');
    }
    function confirmClear(showing, focus = true) {
      prompt.hidden = !showing;
      for (const node of [list, tools, clear, reload, footer]) node.inert = showing;
      if (showing) cancel.focus();
      else if (focus) input.focus();
    }
    async function mutate(action, data) {
      if (busy) return;
      if (!prompt.hidden) confirmClear(false);
      busy = true;
      list.inert = true;
      reload.disabled = clear.disabled = enabled.disabled = true;
      error = '';
      try {
        history = await request(action, data);
      } catch (err) { error = err.message; }
      finally {
        busy = false;
        list.inert = false;
        if (panel.isConnected) paint();
      }
    }
    async function loadDownloads() {
      // This is a live, opt-in view, never part of the stored history.
      const folder = q.state.locations.find(item => item.kind === 'downloads');
      const epoch = ++downloadEpoch;
      downloadError = '';
      downloading = true;
      paint();
      try {
        const result = await q.rpc('browse', {
          path:folder.path, recentDownloads:true, refresh:true,
          showHidden:q.state.prefs.showHidden, showProtected:q.state.prefs.showProtected,
          slot:'recent-downloads'
        });
        if (epoch === downloadEpoch) downloads = result.files;
      } catch (err) {
        if (epoch === downloadEpoch) downloadError = err.message;
      }
      if (epoch !== downloadEpoch || !panel.isConnected) return;
      downloading = false;
      if (mode === 'downloads') paint();
    }
    const choices = [
      ['all',t('全部','All')], ['files',t('文件','Files')], ['folders',t('文件夹','Folders')]
    ];
    if (q.state.locations.some(item => item.kind === 'downloads' && item.path)) {
      choices.push(['downloads', t('下载', 'Downloads')]);
    }
    for (const [key, name] of choices) {
      const tab = button('', name, '', () => {
        if (mode === key) return;
        mode = key;
        list.scrollTop = 0;
        if (key === 'downloads' && !downloading) loadDownloads();
        else paint();
      });
      tab.dataset.filter = key;
      tabs.append(tab);
    }

    function row(item, time, live) {
      const line = el('div', 'recent-row');
      const open = button('recent-open', '', '', () => {
        q.open(item);
      });
      const caption = el('span', 'recent-caption');
      caption.append(el('strong', '', q.basename(item.path)), el('span', '', q.parentOf(item.path) || item.path));
      open.title = item.path;
      open.append(q.fileIcon(item,'recent-icon'), caption, el('time', '', time ? clock.format(time) : ''));
      if (item.isDir) open.addEventListener('auxclick', event => {
        if (event.button === 1) q.addTab(item.path);
      });
      line.append(open);
      if (q.parentOf(item.path)) line.append(button('icon-button recent-locate', t('打开所在位置','Open file location'), 'folder', () => {
        if (!q.leavePage(false)) return;
        q.locateSearchItem(item).catch(err => q.toast(err.message,true));
      }));
      line.append(button('icon-button recent-copy', t('复制路径','Copy path'), 'copy', async () => {
        try {
          await q.rpc('copy_text', {text:item.path});
          note.textContent = t('已复制路径', 'Path copied');
        } catch (err) { note.textContent = err.message; }
      }));
      if (!live) line.append(button('icon-button recent-remove', t('从最近记录移除', 'Remove from recent items'), 'close',
        () => mutate('remove', {path:item.path})));
      return line;
    }
    function paint() {
      const live = mode === 'downloads';
      const source = live ? downloads : history?.items;
      const failure = live ? downloadError : error;
      const needle = input.value.trim().toLowerCase();
      const items = (source || []).filter(item =>
        (mode !== 'files' || !item.isDir) && (mode !== 'folders' || item.isDir) &&
        (!needle || item.path.toLowerCase().includes(needle)));
      for (const tab of tabs.children) tab.setAttribute('aria-pressed', String(tab.dataset.filter === mode));
      clear.hidden = recording.hidden = live;
      reload.disabled = busy || (live && downloading);
      clear.disabled = busy || !history?.items.length;
      enabled.disabled = busy || !history;
      enabled.checked = !!history?.enabled;
      count.textContent = source && !failure ? quantity(items.length) : '';
      note.textContent = live ? t('下载文件夹中的文件，按修改时间排列', 'Files in Downloads, sorted by date modified')
        : history?.enabled ? t('仅保留在青屿中打开的最近 100 项', 'Keeps the last 100 items opened in FileSkiff')
        : history ? t('已停止记录新的访问', 'New visits are not recorded') : '';
      const fragment = document.createDocumentFragment();
      if (failure || !items.length) {
        const message = failure || (!source ? t('正在读取…','Loading…')
          : needle ? t('没有匹配项','No matches')
          : live ? t('下载文件夹中没有文件','No files in Downloads')
          : t('暂无访问记录','No recent items'));
        fragment.append(el('div', 'recent-empty', message));
      } else {
        let previous = '';
        for (const item of items) {
          const time = live ? item.modified : item.time;
          const stamp = time && day(time);
          if (stamp && previous !== stamp) {
            const text = stamp === today ? t('今天','Today') : stamp === yesterday ? t('昨天','Yesterday') : date.format(time);
            fragment.append(el('div', 'recent-day', text));
            previous = stamp;
          }
          fragment.append(row(item, time, live));
        }
      }
      list.replaceChildren(fragment);
      q.scheduleIcons();
    }
    input.addEventListener('input', () => { list.scrollTop = 0; paint(); });
    enabled.addEventListener('change', () => mutate('enable', {enabled:enabled.checked}));
    panel.addEventListener('keydown', event => {
      if (event.isComposing || !prompt.hidden || busy) return;
      const rows = [...list.querySelectorAll('.recent-open')];
      if (event.target === input && event.key === 'Enter') {
        event.preventDefault();
        if (!event.repeat) rows[0]?.click();
      } else if ((event.target === input || event.target.matches('.recent-open')) && ['ArrowDown','ArrowUp'].includes(event.key)) {
        event.preventDefault();
        const index = rows.indexOf(event.target);
        if (event.key === 'ArrowUp' && index <= 0) input.focus();
        else rows[Math.min(rows.length-1,index+(event.key==='ArrowDown'?1:-1))]?.focus();
      }
    });
    panel.append(heading, tools, prompt, list, footer);
    return {
      panel, title:title.textContent, glyph:'history',
      snapshot: () => ({mode, filter:input.value, offset:list.scrollTop}),
      focus() {
        if (!prompt.hidden) { cancel.focus(); return; }
        input.focus({preventScroll:true});
        input.select();
      },
      async start() {
        paint();
        await mutate('list');
        if (!panel.isConnected) return;
        if (mode === 'downloads' && !downloading && !downloads) await loadDownloads();
        if (saved) list.scrollTop = saved.offset;
      },
      dismiss() { if (!prompt.hidden) confirmClear(false, false); },
      dispose() { ++downloadEpoch; panel.remove(); },
      mutating: () => false,
      resume: refresh, goBack, refresh
    };
  }
  window.FileSkiffRecent = {show: () => q.showPage('recent', build), record};
})();
