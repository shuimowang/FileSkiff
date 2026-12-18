(() => {
  'use strict';
  const q = window.Qingyu;
  const { t, quantity } = window.FileSkiffI18n;
  const itemCount = count => quantity(count);
  const selectedCount = count => t('已选择 {n} 项', '{n} selected', {n:count});
  const pageSize = 240;
  let jobCounter = 0;
  const newJob = () => Date.now().toString(36) + '-' + (++jobCounter).toString(36);
  const formats = /\.(zip|7z|rar|tar|t?gz|bz2|tbz2?|t?xz|t?zst)$/iu;
  const isArchive = path => formats.test(path || '');
  const node = (tag, label, css) => {
    const element = document.createElement(tag);
    if (label !== undefined) element.textContent = label;
    if (css) element.className = css;
    return element;
  };
  const button = (label, action, css) => {
    const element = node('button', label, css);
    element.type = 'button';
    element.addEventListener('click', action);
    return element;
  };
  const input = (type, value = '') => {
    const result = node('input');
    result.type = type;
    result.value = value;
    return result;
  };
  function modal(css, title) {
    const dialog = node('dialog', undefined, 'dialog archive-dialog ' + css);
    dialog.setAttribute('aria-label', title);
    const header = node('header', undefined, 'archive-header');
    const heading = node('h2', title);
    const close = button('×', () => dialog.close(), 'archive-close');
    close.title = close.ariaLabel = t('关闭', 'Close');
    header.append(heading, close);
    dialog.append(header);
    dialog.addEventListener('close', () => dialog.remove(), {once:true});
    document.body.append(dialog);
    return {dialog, heading, close};
  }
  function message(error) {
    const value = error?.message || String(error);
    return value.replace(/^ARCHIVE_CANCELLED:\s*/u,'');
  }
  function passwordError(error) {
    const text = message(error);
    if (text.startsWith('ARCHIVE_PASSWORD_REQUIRED')) return t('请输入压缩包密码。', 'Enter the archive password.');
    if (text.startsWith('ARCHIVE_PASSWORD_INVALID')) return t('密码不正确，或加密数据已损坏。', 'The password is incorrect or the encrypted data is damaged.');
    return '';
  }
  function cleanName(path, folder = false) {
    let name = q.basename(path || '') || t('压缩包', 'Archive');
    if (!folder) name = name.replace(/\.[^.]+$/u, '') || name;
    return name.replace(/[<>:"/\\|?*\u0000-\u001f]/gu, '_').replace(/[. ]+$/u, '') || t('压缩包', 'Archive');
  }
  function suggestedName(items, destination, format = 'zip') {
    return (items.length === 1 ? cleanName(items[0].path, items[0].isDir) : cleanName(destination, true)) + '.' + format;
  }
  async function cancelJob(job, status, control) {
    if (!job) return;
    control.disabled = true;
    try {
      await q.rpc('archive_cancel', {job});
      status.textContent = t('正在取消…', 'Canceling…');
    } catch (error) {
      status.textContent = message(error);
      control.disabled = false;
    }
  }
  async function quick(items, destination, separate = false) {
    if (!items.length || !destination) return;
    const job = newJob();
    const {dialog, close} = modal('archive-small', t('正在压缩', 'Creating archive'));
    close.hidden = true;
    const status = node('p', t('正在压缩 {items}…', 'Compressing {items}…', {items:itemCount(items.length)}), 'archive-status');
    status.setAttribute('role', 'status');
    const actions = node('div', undefined, 'dialog-actions');
    const stop = button(t('取消压缩', 'Cancel compression'), () => cancelJob(job,status,stop));
    actions.append(stop);
    dialog.append(status,actions);
    dialog.addEventListener('cancel',event => { event.preventDefault(); stop.click(); });
    dialog.showModal();
    try {
      const result = await q.rpc('archive_create', {paths:items.map(item => item.path), destination, separate, format:'zip', job});
      q.refresh(true);
      q.toast(result.paths.length === 1
        ? t('已创建 ', 'Created ') + q.basename(result.paths[0])
        : t('已创建 {n} 个压缩包', 'Created {n} archives', {n:result.paths.length}));
    } finally {
      dialog.close();
    }
  }
  function folderField(value) {
    const field = node('div', undefined, 'archive-folder-field');
    const folder = input('text', value);
    folder.ariaLabel = t('保存目录', 'Save to');
    const choose = button(t('浏览…', 'Browse…'), async () => {
      choose.disabled = true;
      try {
        const chosen = await q.rpc('pick_folder', {path:folder.value});
        if (chosen) folder.value = chosen;
      } catch (error) {
        q.toast(message(error), true);
      } finally {
        choose.disabled = false;
      }
    });
    field.append(folder, choose);
    return {field, folder, choose};
  }
  function create(items, destination, options = {}) {
    if (!items.length || !destination) return;
    if (options.shelf !== undefined && (!Number.isSafeInteger(options.shelf?.revision) ||
      !Array.isArray(options.shelf.ids) || options.shelf.ids.length !== items.length ||
      !options.shelf.ids.every(Number.isSafeInteger))) {
      q.toast(t('暂存清单已变化，请重新选择。', 'The shelf changed. Select the files again.'), true);
      return;
    }
    // Keep shelf IDs and source paths in the same order as when the dialog opened.
    const paths = items.map(item => item.path);
    const shelf = options.shelf && {revision:options.shelf.revision, ids:options.shelf.ids.slice()};
    const {dialog, close} = modal('archive-small', shelf
      ? t('从暂存清单创建压缩包', 'Create archive from file shelf')
      : t('新建压缩包', 'New archive'));
    const form = node('form', undefined, 'archive-form');
    const file = input('text', shelf && paths.length > 1
      ? t('暂存清单.zip', 'File shelf.zip') : suggestedName(items,destination));
    file.required = true;
    form.noValidate = true;
    file.ariaLabel = t('压缩包文件名', 'Archive file name');
    const dest = folderField(destination);
    const format = node('select');
    format.ariaLabel = t('压缩格式', 'Archive format');
    for (const type of ['zip', '7z']) {
      const option = node('option', type.toUpperCase());
      option.value = type;
      format.append(option);
    }
    format.addEventListener('change', () => { file.value = file.value.replace(/\.(zip|7z)$/iu,'') + '.' + format.value; });
    const status = node('p', selectedCount(items.length), 'archive-status');
    status.setAttribute('role', 'status');
    const submit = node('button', t('压缩', 'Create'), 'primary');
    submit.type = 'submit';
    const actions = node('div', undefined, 'dialog-actions');
    const dismiss = button(t('取消', 'Cancel'), () => dialog.close());
    let job;
    const stop = button(t('取消压缩', 'Cancel compression'), () => cancelJob(job,status,stop));
    stop.hidden = true;
    actions.append(dismiss, stop, submit);
    if (shelf) {
      const seen = new Set(paths.map(path => q.basename(path).toUpperCase()));
      if (seen.size < paths.length) {
        const warning = node('aside', undefined, 'archive-name-note');
        const icon = node('span', undefined, 'icon icon-info');
        icon.setAttribute('aria-hidden','true');
        warning.append(icon, node('span', t(
          '清单中有同名项目。仅在压缩包内自动编号，保留文件扩展名，原文件和文件夹名称不变。',
          'Duplicate names will be numbered inside the archive. File extensions and original names on disk stay unchanged.')));
        form.append(warning);
      }
    }
    form.append(node('label', t('保存目录', 'Save to')), dest.field,
      node('label', t('文件名', 'File name')), file, node('label', t('格式', 'Format')), format, status, actions);
    dialog.append(form);
    let busy = false;
    dialog.addEventListener('cancel', event => { if (busy) { event.preventDefault(); stop.click(); } });
    form.addEventListener('submit', async event => {
      event.preventDefault();
      if (busy) return;
      const name = file.value.trim();
      if (!dest.folder.value.trim()) {
        status.textContent = t('请选择保存目录。', 'Choose a destination folder.');
        dest.folder.focus();
        return;
      }
      if (!name || /[<>:"/\\|?*\u0000-\u001f]/u.test(name) || /[. ]$/u.test(name)) {
        status.textContent = t('请输入有效的 Windows 文件名。', 'Enter a valid Windows file name.');
        file.focus();
        return;
      }
      const controls = [...form.querySelectorAll('button,input,select'), close].filter(control => control !== stop);
      busy = true;
      job = newJob();
      controls.forEach(control => { control.disabled = true; });
      stop.disabled = false;
      stop.hidden = false;
      status.textContent = t('正在压缩…', 'Compressing…');
      const filename = name.toLowerCase().endsWith('.' + format.value) ? name : name + '.' + format.value;
      try {
        const output = await q.rpc('archive_create', {
          paths, shelf, destination:dest.folder.value.trim(), job,
          target:dest.folder.value.trim().replace(/[\\/]+$/u,'') + '\\' + filename, format:format.value
        });
        dialog.close();
        q.refresh(true);
        q.toast(t('已创建 ', 'Created ') + q.basename(output.paths[0]));
      } catch (error) {
        status.textContent = message(error);
      } finally {
        busy = false;
        job = undefined;
        stop.hidden = true;
        controls.forEach(control => { control.disabled = false; });
      }
    });
    dialog.showModal();
    file.select();
  }
  // Bound work on the WebView thread and yield to user input, not just
  // promise callbacks. Discard partial results when the view has moved on.
  async function inSlices(tasks, active) {
    while (active()) {
      const deadline = performance.now() + 6;
      do {
        const step = tasks.next();
        if (step.done) return step.value;
      } while (performance.now() < deadline);
      // Use a normal task. Repeated boosted continuations can starve the
      // timers used for typing, keyboard navigation and preview cancellation.
      if (globalThis.scheduler?.postTask) await globalThis.scheduler.postTask(() => {});
      else await new Promise(resolve => setTimeout(resolve, 0));
    }
    return null;
  }

  function* indexEntries(entries, collator) {
    const groups = new Map();
    let encrypted = false;
    for (let i = 0; i < entries.length; ++i) {
      const entry = entries[i];
      const key = entry.parentPath ?? entry.path.slice(0,Math.max(0,entry.path.lastIndexOf('/')));
      if (!groups.has(key)) groups.set(key,[]);
      groups.get(key).push(entry);
      encrypted ||= !!entry.encrypted;
      if ((i & 255) === 255) yield;
    }
    // Native sort is synchronous. Sort short runs, then merge stably in
    // bounded chunks. Never reorder entries, whose indices are archive IDs.
    const compare = (a,b) => Number(b.isDir)-Number(a.isDir) ||
      collator.compare(a.name || a.path,b.name || b.path);
    const run = 128;
    for (const [key, group] of groups) {
      if (group.length <= run) {
        if (group.length > 1) group.sort(compare);
        yield;
        continue;
      }
      let ordered = true;
      for (let i = 1; i < group.length; ++i) {
        if (compare(group[i-1],group[i]) > 0) { ordered = false; break; }
        if ((i & 127) === 127) yield;
      }
      if (ordered) continue;
      let source = group, target = new Array(group.length);
      for (let start = 0; start < group.length; start += run) {
        const part = group.slice(start,start+run).sort(compare);
        for (let i = 0; i < part.length; ++i) source[start+i] = part[i];
        yield;
      }
      for (let width = run; width < group.length; width *= 2) {
        for (let start = 0; start < group.length; start += 2*width) {
          const middle = Math.min(start+width,group.length);
          const end = Math.min(start+2*width,group.length);
          let left = start, right = middle;
          for (let i = start; i < end; ++i) {
            target[i] = right === end || (left < middle && compare(source[left],source[right]) <= 0)
              ? source[left++] : source[right++];
            if ((i & 127) === 127) yield;
          }
        }
        [source,target] = [target,source];
      }
      groups.set(key,source);
    }
    return {groups,encrypted};
  }

  function* searchEntries(entries, folded, words) {
    const results = [];
    for (let i = 0; i < entries.length; ++i) {
      const entry = entries[i];
      if (!entry.isDir) {
        // Cache case-folded paths on first search, not when browsing.
        const path = folded[i] ??= entry.path.toLowerCase();
        if (words.every(word => path.includes(word))) results.push(entry);
      }
      if ((i & 127) === 127) yield;
    }
    return results;
  }

  function show(path, destination, initialMember = '') {
    let recorded = false;
    const {dialog, close} = modal('archive-browser', q.basename(path));
    const find = input('search');
    find.className = 'archive-search';
    find.placeholder = t('搜索包内文件名或路径', 'Search files by name or path');
    find.ariaLabel = find.placeholder;
    find.title = find.placeholder + ' (Ctrl+F)';
    find.spellcheck = false;
    find.autocomplete = 'off';
    find.maxLength = 256;
    close.before(find);
    const fields = node('div', undefined, 'archive-tools');
    const up = button(t('上一级', 'Up'), () => navigate(matches ? folder : parent(folder)));
    const here = button('', () => extract(false, false));
    const all = button(t('解压全部到…', 'Extract all to…'), () => extract(false, true));
    const chosen = button(t('解压所选到…', 'Extract selection to…'), () => extract(true, true));
    const stop = button(t('取消操作', 'Cancel'), () => {
      if (reading) dialog.close();
      else cancelJob(job,status,stop);
    });
    stop.hidden = true;
    const codec = node('select');
    codec.ariaLabel = t('ZIP 文件名编码', 'ZIP file name encoding');
    for (const [code, label] of [
      [0, t('自动', 'Auto')], [936, t('简体中文', 'Simplified Chinese')],
      [950, t('繁体中文', 'Traditional Chinese')], [437, 'CP437'], [65001, 'UTF-8']
    ]) {
      const option = node('option', label);
      option.value = code;
      codec.append(option);
    }
    const encoding = node('label',t('文件名编码', 'Name encoding'),'archive-encoding');
    encoding.hidden = !/\.zip$/iu.test(path);
    encoding.append(codec);
    codec.addEventListener('change', () => load());
    fields.append(up, here, all, chosen, stop, encoding);
    const breadcrumb = node('div', undefined, 'archive-breadcrumb');
    breadcrumb.ariaLabel = t('压缩包内当前位置', 'Current location in archive');
    const found = node('span', undefined, 'archive-found');
    const selectMatches = button(t('全选结果', 'Select results'), selectAll);
    const reveal = button(t('打开所在目录', 'Show in folder'), locate);
    reveal.title = reveal.textContent + ' (Ctrl+Enter)';
    const leaveSearch = button(t('清除搜索', 'Clear search'), () => navigate(folder));
    leaveSearch.title = leaveSearch.textContent + ' (Esc)';
    const lock = node('form', undefined, 'archive-password');
    const password = input('password');
    password.ariaLabel = t('压缩包密码', 'Archive password');
    password.placeholder = password.ariaLabel;
    password.maxLength = 256;
    password.autocomplete = 'off';
    const remember = input('checkbox');
    const keep = node('label');
    keep.append(remember, t('记住此压缩包密码', 'Remember this password'));
    const unlock = node('button', t('解锁', 'Unlock'));
    unlock.type = 'submit';
    const forget = button(t('忘记密码', 'Forget password'), async () => {
      await run(t('正在删除密码记录…', 'Removing saved password…'), async () => {
        await q.rpc('archive_forget', {path});
        savedPassword = false;
        typedVerified = false;
        password.value = '';
        remember.checked = false;
        if (headerEncrypted) {
          entries = [];
          folded = [];
          groups.clear();
          loaded = false;
          blockedForPassword = true;
          navigate('');
          say(t('已删除本机密码记录。请输入密码重新打开。', 'Saved password removed. Enter the password to reopen this archive.'));
        } else say(t('已删除本机密码记录。', 'Saved password removed.'));
      });
    });
    password.addEventListener('input', () => { typedVerified = false; });
    remember.addEventListener('change', () => {
      if (!remember.checked || !typedVerified || !password.value || busy) return;
      void run(t('正在保存密码记录…', 'Saving password…'), async () => {
        const query = args({job});
        const result = await q.rpc('archive_unlock',query);
        capturePassword(result,query);
        say(result.warning || (savedPassword ? t('此压缩包的密码已加密保存。', 'The password for this archive was encrypted and saved.') : t('请先解锁此压缩包。', 'Unlock this archive first.')));
      },true);
    });
    lock.addEventListener('submit', event => {
      event.preventDefault();
      if (!password.value && !savedPassword) { password.focus(); return; }
      void load(true);
    });
    lock.append(password, unlock, keep, forget);
    lock.hidden = true;

    const browser = node('div', undefined, 'archive-columns');
    const list = node('div', undefined, 'archive-members');
    list.setAttribute('role','listbox');
    list.setAttribute('aria-multiselectable','true');
    list.ariaLabel = t('压缩包文件', 'Archive contents');
    const preview = node('aside', t('选择一个文件以预览。', 'Select a file to preview it.'), 'archive-preview');
    preview.ariaLabel = t('压缩包内文件预览', 'Archived file preview');
    browser.append(list, preview);
    const status = node('p', '', 'archive-status');
    status.setAttribute('role','status');
    dialog.append(fields, breadcrumb, lock, browser, status);

    const defaultDirectory = destination || q.parentOf(path);
    const collator = new Intl.Collator(document.documentElement.lang, {numeric:true, sensitivity:'base'});
    let entries = [], groups = new Map(), selected = new Set(), rows = new Map(), folder = '', page = 0;
    let savedPassword = false, typedVerified = false, headerEncrypted = false, seenEncryption = false, loaded = false, stamp;
    let busy = false, job, blockedForPassword = false, previewEpoch = 0, previewTimer, anchor = -1, popup;
    let matches = null, filterTask = null, folded = [], reading = false;
    const currentEntries = () => matches ?? groups.get(folder) ?? [];
    const parent = value => value.includes('/') ? value.slice(0,value.lastIndexOf('/')) : '';
    const say = value => { status.textContent = value; };
    const args = extra => ({path,encoding:Number(codec.value),password:password.value || undefined,
      remember:remember.checked,archiveStamp:stamp,...extra});
    function capturePassword(result, query) {
      savedPassword = !!result.savedPassword;
      if (query.password && query.password === password.value && result.passwordVerified) typedVerified = true;
    }
    function controls() {
      const enabled = loaded && !!entries.length && !busy && !filterTask;
      const filtering = matches !== null;
      find.disabled = !loaded || busy;
      up.disabled = busy || (!folder && !filtering);
      up.textContent = filtering ? t('返回目录', 'Back') : t('上一级', 'Up');
      all.disabled = !enabled || filtering;
      all.hidden = filtering;
      here.disabled = !enabled || (filtering && !selected.size);
      chosen.disabled = !enabled || !selected.size;
      here.textContent = destination
        ? (selected.size || filtering ? t('解压所选到另一栏', 'Extract selection to other pane') : t('解压全部到另一栏', 'Extract all to other pane'))
        : (selected.size || filtering ? t('解压所选到此处', 'Extract selection here') : t('解压全部到此处', 'Extract all here'));
      if (filtering) {
        found.textContent = filterTask ? t('正在搜索…','Searching…') : quantity(matches.length, 'match') +
          (selected.size ? ' · ' + selectedCount(selected.size) : '');
        reveal.disabled = !enabled || selected.size !== 1;
        selectMatches.disabled = !enabled || !matches.length;
        leaveSearch.disabled = busy;
      }
      here.title = defaultDirectory || '';
      codec.disabled = busy;
      forget.disabled = busy || !savedPassword;
      unlock.disabled = busy;
      close.disabled = busy && !reading;
      stop.hidden = !job && !reading;
      if (!job) stop.disabled = false;
      lock.hidden = !(seenEncryption || savedPassword || blockedForPassword || headerEncrypted);
    }
    function failed(error) {
      const secret = passwordError(error);
      say(secret || message(error));
      if (secret) {
        typedVerified = false;
        blockedForPassword = true;
        controls();
        password.focus();
        password.select();
      }
      return secret;
    }
    async function run(title, action, cancellable = false) {
      if (busy) return;
      busy = true;
      if (cancellable) job = newJob();
      controls();
      say(title);
      try { await action(); }
      catch (error) { if (dialog.open) failed(error); }
      finally { job = undefined; busy = false; controls(); }
    }
    const previewJobs = new Map();
    function stopPreview(surface) {
      const active = previewJobs.get(surface);
      if (!active) return;
      previewJobs.delete(surface);
      q.rpc('archive_cancel', {job:active}).catch(() => {});
    }
    function resetPreview() {
      clearTimeout(previewTimer);
      stopPreview(preview);
      ++previewEpoch;
      window.QingyuPreview.clear(preview);
      preview.replaceChildren(node('p',t('选择一个文件以预览。', 'Select a file to preview it.')));
    }
    function renderSelection(autopreview = true) {
      for (const [id, row] of rows) row.setAttribute('aria-selected', String(selected.has(id)));
      controls();
      if (!autopreview) return;
      resetPreview();
      const one = selected.size === 1 ? entries[selected.values().next().value] : null;
      if (one && !one.isDir) {
        if (!window.QingyuPreview.supports(one, true)) {
          window.QingyuPreview.info(preview, one, true);
          return;
        }
        const epoch = previewEpoch;
        const playbackEpoch = window.QingyuPreview.playbackEpoch();
        previewTimer = setTimeout(() => showMember(one, preview, () => epoch === previewEpoch && dialog.open, playbackEpoch), 140);
      } else if (one?.isDir) {
        const children = groups.get(one.path) || [];
        const labels = node('ul');
        for (const child of children.slice(0,50)) labels.append(node('li',child.name || child.path));
        preview.replaceChildren(node('p',children.length ? itemCount(children.length) : t('此文件夹为空。', 'This folder is empty.')),labels);
        if (children.length > 50) preview.append(node('p',t('还可打开文件夹查看其余项目。', 'Open the folder to see the remaining items.')));
      } else if (selected.size > 1) preview.replaceChildren(node('p',selectedCount(selected.size) + t('。', '.')));
    }
    function pick(entry, index, event) {
      if (busy || filterTask) return;
      if (event.shiftKey && anchor >= 0) {
        selected = new Set(currentEntries().slice(Math.min(anchor,index),Math.max(anchor,index)+1).map(item => item.id));
      } else if (event.ctrlKey || event.metaKey) {
        if (selected.has(entry.id)) selected.delete(entry.id);
        else selected.add(entry.id);
        anchor = index;
      } else {
        if (selected.size === 1 && selected.has(entry.id)) return;
        selected = new Set([entry.id]);
        anchor = index;
      }
      renderSelection();
    }
    function draw() {
      const children = currentEntries();
      rows = new Map();
      list.replaceChildren();
      if (!children.length) list.append(node('p', matches ? t('没有匹配的文件。', 'No matching files.') :
        loaded ? t('此目录为空。', 'This folder is empty.') : t('正在列出压缩包…', 'Loading archive contents…'), 'archive-empty'));
      const start = page * pageSize;
      for (const [offset,entry] of children.slice(start,start+pageSize).entries()) {
        const index = start + offset;
        const row = node('button', undefined, 'archive-entry');
        row.type = 'button';
        row.setAttribute('role','option');
        row.setAttribute('aria-selected',String(selected.has(entry.id)));
        const glyph = node('span',undefined,'icon icon-' + (entry.isDir?'folder':'preview'));
        glyph.setAttribute('aria-hidden','true');
        const title = node('span',entry.name || entry.path.split('/').at(-1),'archive-entry-name');
        if (matches) {
          const label = node('span', undefined, 'archive-entry-location');
          label.append(title, node('span', entry.parentPath || '/', 'archive-entry-path'));
          row.append(glyph, label);
        } else row.append(glyph, title);
        row.append(node('span',entry.isDir?'':q.formatSize(entry.size),'archive-entry-size'));
        row.title = entry.path;
        row.addEventListener('click',event => pick(entry,index,event));
        row.addEventListener('dblclick',() => openEntry(entry));
        row.addEventListener('keydown',event => {
          if (busy || filterTask) return;
          if (event.key === 'Enter' && event.ctrlKey && matches) { event.preventDefault(); locate(); return; }
          if (event.key === 'Enter' && !event.ctrlKey) { event.preventDefault(); openEntry(entry); }
          if (event.key === ' ' && !event.ctrlKey) { event.preventDefault(); if (!entry.isDir && !event.repeat) openEntry(entry); }
          if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            focusEntry(index + (event.key === 'ArrowDown' ? 1 : -1), event);
          }
        });
        rows.set(entry.id,row);
        list.append(row);
      }
      if (children.length > pageSize) {
        const pages = Math.ceil(children.length/pageSize);
        const paging = node('div',undefined,'archive-paging');
        const move = delta => { page += delta; draw(); list.scrollTop = 0; };
        const previous = button(t('上一页', 'Previous page'),() => move(-1));
        const next = button(t('下一页', 'Next page'),() => move(1));
        previous.disabled = page < 1;
        next.disabled = page+1 >= pages;
        paging.append(previous,node('span',(page+1)+' / '+pages),next);
        list.append(paging);
      }
      controls();
    }
    function selectAll() {
      if (busy || filterTask) return;
      selected = new Set(currentEntries().map(item => item.id));
      anchor = -1;
      renderSelection();
    }
    function focusEntry(index, event = {}) {
      const next = currentEntries()[index];
      if (!next) return;
      if (!rows.has(next.id)) {
        page = Math.floor(index / pageSize);
        draw();
      }
      const row = rows.get(next.id);
      row.focus({preventScroll:true});
      row.scrollIntoView({block:'nearest'});
      if (!event.ctrlKey) pick(next,index,event);
    }
    function locate() {
      if (busy || !matches || selected.size !== 1) return;
      const entry = entries[selected.values().next().value];
      navigate(entry.parentPath,entry);
    }
    function cancelFilter() {
      clearTimeout(filterTask?.timer);
      filterTask = null;
    }
    function startFilter(immediate = false) {
      cancelFilter();
      const words = find.value.toLowerCase().replaceAll('\\','/').trim().split(/\s+/u).filter(Boolean);
      if (!words.length) { navigate(folder); return; }
      // Invalidate old results immediately, including hidden selections on other
      // pages. A pending search must never turn into an extract-all request.
      const task = filterTask = {words};
      matches = [];
      anchor = -1;
      selected.clear();
      rows.clear();
      resetPreview();
      breadcrumb.replaceChildren(found,selectMatches,reveal,leaveSearch);
      list.replaceChildren();
      controls();
      if (immediate) return finishFilter(task);
      task.timer = setTimeout(() => finishFilter(task), entries.length > 10000 ? 105 : 45);
    }
    async function finishFilter(task) {
      clearTimeout(task.timer);
      task.timer = undefined;
      const current = () => dialog.open && task === filterTask;
      const result = await inSlices(searchEntries(entries,folded,task.words),current);
      if (!current()) return;
      filterTask = null;
      matches = result;
      page = 0;
      draw();
      list.scrollTop = 0;
      if (task.first && matches.length && document.activeElement === find) {
        focusEntry(0);
        if (task.first === 'locate') locate();
      }
    }
    find.addEventListener('input', () => startFilter());
    function archiveKey(event) {
      if (event.target.closest?.('.office-reader')) return;
      if (!dialog.open || popup?.open || event.defaultPrevented || event.isComposing || busy || !loaded) return;
      if (event.ctrlKey && event.key.toLowerCase() === 'f') {
        event.preventDefault();
        find.focus();
        find.select();
      } else if (event.key === 'Escape' && matches) {
        event.preventDefault();
        navigate(folder);
        find.focus();
      } else if (event.target === find && ['Enter','ArrowDown'].includes(event.key)) {
        event.preventDefault();
        if (filterTask) {
          filterTask.first = event.ctrlKey && event.key === 'Enter' ? 'locate' : 'select';
          if (filterTask.timer !== undefined) void finishFilter(filterTask);
          return;
        }
        if (!currentEntries().length) return;
        focusEntry(0);
        if (event.ctrlKey && event.key === 'Enter') locate();
      } else if (event.ctrlKey && event.key.toLowerCase() === 'a' && list.contains(event.target)) {
        event.preventDefault();
        selectAll();
      }
    }
    document.addEventListener('keydown',archiveKey);
    function navigate(value, target) {
      cancelFilter();
      find.value = '';
      matches = null;
      folder = value;
      const index = target ? currentEntries().indexOf(target) : -1;
      page = index < 0 ? 0 : Math.floor(index / pageSize);
      selected = new Set();
      anchor = -1;
      breadcrumb.replaceChildren(button(t('压缩包根目录', 'Archive root'),() => navigate('')));
      let prefix = '';
      for (const part of value.split('/').filter(Boolean)) {
        prefix = prefix ? prefix + '/' + part : part;
        const pathPart = prefix;
        breadcrumb.append(node('span','›'),button(part,() => navigate(pathPart)));
      }
      resetPreview();
      draw();
      list.scrollTop = 0;
      if (index >= 0) focusEntry(index);
    }
    async function load(unlocking = false) {
      if (busy || !dialog.open) return;
      reading = true;
      cancelFilter();
      await run(t('正在读取压缩包…', 'Reading archive…'),async () => {
        resetPreview();
        const query = args({archiveStamp:undefined,job});
        const result = await q.rpc(unlocking?'archive_unlock':'archive_list',query);
        job = undefined;
        if (!dialog.open) return;
        const index = await inSlices(indexEntries(result.entries,collator),() => dialog.open);
        if (!index || !dialog.open) return;
        if (!recorded) {
          recorded = true;
          window.FileSkiffRecent.record(path, false);
        }
        entries = result.entries;
        groups = index.groups;
        folded = [];
        loaded = true;
        stamp = result.archiveStamp;
        capturePassword(result,query);
        headerEncrypted = !!result.headerEncrypted;
        seenEncryption = !!result.encrypted || index.encrypted;
        blockedForPassword = false;
        if (find.value.trim()) {
          if (!groups.has(folder)) folder = '';
          await startFilter(true);
        } else navigate(groups.has(folder) ? folder : '');
        const note = unlocking ? (savedPassword ? t('密码已保存。 ', 'Password saved. ') : t('已解锁。 ', 'Unlocked. ')) : '';
        const count = quantity(entries.length, 'entry');
        say(note + count + (result.warning ? ' · ' + result.warning : ''));
      }, true);
      reading = false;
      if (!dialog.open) return;
      controls();
      if (initialMember && loaded && dialog.open) {
        const relative = initialMember.replaceAll('\\','/').replace(/^(\.\/)+|\/+$/gu,'');
        const target = entries.find(entry => entry.path === relative);
        initialMember = '';
        if (target) navigate(target.isDir ? target.path : target.parentPath, target.isDir ? undefined : target);
      }
      if (loaded && dialog.open && !dialog.contains(document.activeElement)) find.focus();
    }
    function openEntry(entry) {
      if (busy || filterTask) return;
      if (entry.isDir) { navigate(entry.path); return; }
      if (popup?.open) return;
      if (!window.QingyuPreview.supports(entry, true)) {
        window.QingyuPreview.info(preview, entry, true);
        return;
      }
      if (entry.encrypted && !password.value && !savedPassword) {
        failed(new Error('ARCHIVE_PASSWORD_REQUIRED'));
        return;
      }
      let index = currentEntries().indexOf(entry);
      let revision = 0;
      const item = modal('archive-member-dialog', entry.name || entry.path);
      const surface = node('div',undefined,'archive-preview archive-large-preview');
      const bottom = node('div',undefined,'archive-paging');
      const previous = button(t('上一项', 'Previous'),() => change(-1));
      const position = node('span');
      const next = button(t('下一项', 'Next'),() => change(1));
      bottom.append(previous,position,next);
      item.dialog.append(surface,bottom);
      popup = item.dialog;
      function render() {
        const entry = currentEntries()[index];
        item.heading.textContent = entry.name || entry.path;
        position.textContent = (index+1) + ' / ' + currentEntries().length;
        previous.disabled = index <= 0;
        next.disabled = index+1 >= currentEntries().length;
        const active = ++revision;
        if (entry.isDir) {
          stopPreview(surface);
          window.QingyuPreview.clear(surface);
          surface.replaceChildren(node('p',t('文件夹', 'Folder')));
        }
        else showMember(entry,surface,() => item.dialog.open && revision === active);
      }
      function change(delta) {
        const target = index+delta;
        if (target < 0 || target >= currentEntries().length) return;
        index = target;
        surface.focus({preventScroll:true});
        render();
      }
      item.dialog.addEventListener('keydown',event => {
        if (window.QingyuPreview.officeKey(surface,event)) return;
        if (event.defaultPrevented || event.isComposing || event.ctrlKey || event.metaKey || event.altKey ||
          event.target.closest('input,select,textarea,video,audio,iframe')) return;
        if (window.QingyuPreview.pictureKey(surface,event) || event.shiftKey) return;
        if (event.key==='PageUp' || event.key==='PageDown') {
          const pages=surface.querySelectorAll('.preview-pages button');
          if (pages.length===2) {
            event.preventDefault();
            pages[event.key==='PageDown'?1:0].click();
          }
          return;
        }
        if (event.key === ' ' && event.target.tagName !== 'BUTTON') {
          event.preventDefault();
          if (!event.repeat) item.dialog.close();
        } else if (['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(event.key)) {
          event.preventDefault();
          change(['ArrowLeft','ArrowUp'].includes(event.key) ? -1 : 1);
        }
      });
      window.QingyuPreview.pausePlayback();
      item.dialog.showModal();
      item.dialog.addEventListener('close', () => {
        stopPreview(surface);
        window.QingyuPreview.clear(surface);
      }, {once:true});
      surface.tabIndex = 0;
      surface.focus();
      render();
    }
    async function showMember(entry, surface, active, playbackEpoch = window.QingyuPreview.playbackEpoch()) {
      const valid = active || (() => dialog.open);
      const showPage = async (page = 0) => {
        if (!valid()) return;
        // Replacing the page controls removes the focused button. Restore
        // focus inside this dialog first so arrow keys still change members.
        if (surface?.classList.contains('archive-large-preview') && surface.contains(document.activeElement))
          surface.focus({preventScroll:true});
        stopPreview(surface);
        if (!window.QingyuPreview.supports(entry, true)) {
          if (surface) window.QingyuPreview.info(surface, entry, true);
          return;
        }
        const previewJob = newJob();
        previewJobs.set(surface,previewJob);
        if (surface) {
          window.QingyuPreview.clear(surface);
          surface.replaceChildren(node('p',t('正在预览…', 'Loading preview…')));
        }
        try {
          const query = args({id:entry.id,page,job:previewJob});
          const result = await q.rpc('archive_preview',query);
          if (!valid() || previewJobs.get(surface) !== previewJob) {
            window.QingyuPreview.release(result.preview);
            return;
          }
          capturePassword(result,query);
          blockedForPassword = false;
          controls();
          if (surface) window.QingyuPreview.render(surface,result.preview,{name:entry.name || entry.path},
            {page,onPage:showPage,playMedia:playbackEpoch === window.QingyuPreview.playbackEpoch(),
              officeKey:JSON.stringify([path,stamp,entry.id]),
              officeRequest(office) {
                const job=newJob();
                const request=args({id:entry.id,office,job});
                return {
                  promise:q.rpc('archive_preview',request).then(reply=>reply.preview),
                  cancel:()=>q.rpc('archive_cancel',{job}).catch(()=>{})
                };
              }});
          else window.QingyuPreview.release(result.preview);
          if (result.warning) say(result.warning);
        } catch (error) {
          if (!valid() || previewJobs.get(surface) !== previewJob) return;
          const text = passwordError(error);
          if (surface) surface.replaceChildren(node('p',text || message(error)));
          if (text) failed(error);
        } finally {
          if (previewJobs.get(surface) === previewJob) previewJobs.delete(surface);
        }
      };
      return showPage();
    }
    async function extract(selection, choose) {
      if (busy || !loaded || filterTask || (matches && !selected.size)) return;
      const ids = (matches || selection || (!choose && selected.size)) ? [...selected] : undefined;
      let root = defaultDirectory;
      await run(choose?t('请选择解压位置。', 'Choose a destination folder.'):t('正在解压…', 'Extracting…'),async () => {
        if (choose) root = await q.rpc('pick_folder',{path:root});
        if (!root) { say(''); return; }
        job = newJob();
        controls();
        say(t('正在解压…', 'Extracting…'));
        const query = args({destination:root,ids,job});
        const result = await q.rpc('archive_extract',query);
        capturePassword(result,query);
        say(t('已解压到 ', 'Extracted to ') + result.path + (result.warning ? ' · ' + result.warning : ''));
        q.refresh(true);
      });
    }
    dialog.addEventListener('cancel',event => {
      if (busy && !reading) { event.preventDefault(); if (job) stop.click(); }
    });
    dialog.addEventListener('close',() => {
      document.removeEventListener('keydown',archiveKey);
      cancelFilter();
      if (reading && job) q.rpc('archive_cancel',{job}).catch(() => {});
      if (popup?.open) popup.close();
      resetPreview();
      entries = folded = [];
      groups.clear();
      rows.clear();
      selected.clear();
      matches = null;
      password.value = '';
    }, {once:true});
    draw();
    window.QingyuPreview.pausePlayback();
    dialog.showModal();
    load();
  }

  window.QingyuArchive = {isArchive, show, create, quick, suggestedName, isOpen:() => !!document.querySelector('.archive-dialog[open]')};
})();
