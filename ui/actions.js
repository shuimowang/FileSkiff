(() => {
  'use strict';
  const q = window.Qingyu;
  const shortcuts = window.FileSkiffShortcuts;
  const { t, quantity } = window.FileSkiffI18n;
  const ui = document.querySelector('#menu');
  const dialog = document.querySelector('#dialog');
  let menuEpoch = 0;
  let openMenu = false;
  let menuAnchor = null;
  let crumbMenu;

  const e = (tag, name, content) => {
    const element = document.createElement(tag);
    if (name) element.className = name;
    if (content !== undefined) element.textContent = content;
    return element;
  };
  const icon = kind => {
    const node = e('span', 'icon icon-' + kind);
    node.setAttribute('aria-hidden', 'true');
    return node;
  };
  const sep = () => ui.append(e('hr'));
  const liveToast = (text, error = false) => q.toast(text, error);

  function hideMenu() {
    if (!openMenu) return;
    crumbMenu?.dispose();
    crumbMenu = null;
    openMenu = false;
    menuAnchor?.setAttribute('aria-expanded', 'false');
    menuAnchor = null;
    const revision = ++menuEpoch;
    ui.style.pointerEvents = 'none';
    const reduced = document.documentElement.classList.contains('reduce-motion')
      || matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (!reduced) ui.animate([{opacity: 1}, {opacity: 0}], {duration: 85, easing: 'ease-out'});
    setTimeout(() => {
      if (revision === menuEpoch) { ui.hidden = true; ui.replaceChildren(); ui.classList.remove('crumb-menu'); }
    }, reduced ? 0 : 90);
  }
  function beginMenu(event) {
    if (event) event.preventDefault();
    crumbMenu?.dispose();
    crumbMenu = null;
    ui.classList.remove('crumb-menu');
    ui.removeAttribute('aria-label');
    menuAnchor?.setAttribute('aria-expanded', 'false');
    menuAnchor = null;
    menuEpoch += 1;
    openMenu = true;
    ui.getAnimations().forEach(animation => animation.cancel());
    ui.replaceChildren();
    ui.hidden = false;
    ui.style.pointerEvents = '';
    ui.style.left = '0';
    ui.style.top = '0';
  }
  function endMenu(x, y) {
    ui.scrollTop = 0;
    ui.style.left = Math.max(6, Math.min(x, innerWidth - ui.offsetWidth - 8)) + 'px';
    ui.style.top = Math.max(6, Math.min(y, innerHeight - ui.offsetHeight - 8)) + 'px';
    ui.querySelector('button:not([disabled])')?.focus({preventScroll:true});
  }
  function add(label, glyph, shortcut, fn, disabled = false) {
    const b = e('button');
    b.type = 'button';
    b.setAttribute('role','menuitem');
    b.disabled = disabled;
    b.append(icon(glyph), e('span','',label));
    if (shortcut) b.append(e('kbd','',shortcut));
    b.addEventListener('click', () => {
      hideMenu();
      Promise.resolve().then(fn).catch(error => liveToast(error.message || String(error), true));
    });
    ui.append(b);
    return b;
  }

  // This history is local to the focused pane and never written to disk.
  const back = document.querySelector('[data-action="back"]');
  const forward = document.querySelector('[data-action="forward"]');
  function historyMenu(anchor) {
    const pane = q.activePane();
    if (!pane || q.searchOpen() || pane.history.length < 2) return;
    const at = pane.historyAt;
    const current = pane.path;
    const direction = anchor === forward ? 1 : -1;
    const total = direction > 0 ? pane.history.length - at - 1 : at;
    if (!total) return;
    beginMenu();
    menuAnchor = anchor;
    anchor.setAttribute('aria-expanded','true');
    const heading = direction > 0 ? t('前进','Forward') : t('后退','Back');
    ui.setAttribute('aria-label',heading);
    ui.append(e('div','nav-visits-title',heading));
    for (let step=1; step<=Math.min(total, 32); step++) {
      const offset = direction * step;
      const path = pane.history[at + offset];
      const row = add('', 'folder', '', () => {
        // A late directory load can replace a forward branch while the menu is open.
        if (q.activePane() === pane && pane.historyAt === at && pane.path === current &&
            pane.history[at + offset] === path) return q.history(offset);
      });
      row.className = 'nav-visit';
      row.title = path;
      const text = row.lastElementChild;
      text.append(e('strong','',q.basename(path)));
      const parent = q.parentOf(path);
      if (parent) text.append(e('small','',parent));
      row.addEventListener('auxclick', event => {
        if (event.button !== 1) return;
        event.preventDefault();
        hideMenu();
        q.addTab(path);
      });
    }
    const rect = anchor.getBoundingClientRect();
    endMenu(rect.left, rect.bottom + 4);
  }
  for (const control of [back,forward]) {
    control.setAttribute('aria-haspopup','menu');
    control.addEventListener('contextmenu', event => {
      event.preventDefault();
      if (!control.disabled) historyMenu(control);
    });
    control.addEventListener('click', () => {
      if (menuAnchor === control) hideMenu();
    });
  }
  q.openCrumbMenu = (anchor, parentPath, currentChildPath = '') => {
    if (openMenu && menuAnchor === anchor) return hideMenu();
    const pane = q.activePane();
    if (!pane || !parentPath || !anchor.isConnected) return;
    const originalPath = pane.path;
    beginMenu();
    const epoch = menuEpoch;
    menuAnchor = anchor;
    anchor.setAttribute('aria-expanded','true');
    ui.classList.add('crumb-menu');
    ui.setAttribute('aria-label',parentPath);
    const bar = e('div','crumb-filter');
    const filter = e('input');
    filter.type = 'search';
    filter.placeholder = t('筛选当前目录','Filter this folder');
    filter.setAttribute('aria-label',filter.placeholder);
    filter.autocomplete = 'off';
    filter.spellcheck = false;
    filter.maxLength = 255;
    const count = e('span','crumb-count');
    const list = e('div','crumb-options');
    list.setAttribute('role','group');
    list.setAttribute('aria-label',parentPath);
    const footer = e('div','crumb-pages');
    const prev = pageButton(t('上一页','Previous page'), 'back', -1);
    const next = pageButton(t('下一页','Next page'), 'forward', 1);
    const page = e('span');
    footer.append(prev,page,next);
    bar.append(icon('search'),filter,count);
    ui.append(bar,list,footer);

    let result, timer, pendingOpen = null, revision = 0;
    const current = () => openMenu && epoch === menuEpoch && menuAnchor === anchor &&
      anchor.isConnected && q.activePane() === pane && pane.path === originalPath;
    const observer = new MutationObserver(() => { if (!current()) hideMenu(); });
    observer.observe(anchor.parentNode,{childList:true});
    crumbMenu = { keydown, dispose() { clearTimeout(timer); observer.disconnect(); } };

    function pageButton(label, glyph, delta) {
      const b = e('button');
      b.type = 'button';
      b.title = label;
      b.setAttribute('aria-label',label);
      b.append(icon(glyph));
      b.addEventListener('click', () => {
        if (result) load(result.offset + delta * result.pageSize, delta > 0 ? 'first' : 'last');
      });
      return b;
    }
    function position() {
      const rect = anchor.getBoundingClientRect();
      ui.style.left = Math.max(6,Math.min(rect.left,innerWidth-ui.offsetWidth-8))+'px';
      ui.style.top = Math.max(6,Math.min(rect.bottom+5,innerHeight-ui.offsetHeight-8))+'px';
    }
    function note(text) {
      const row = e('div','crumb-note',text);
      row.setAttribute('role','status');
      list.replaceChildren(row);
      footer.hidden = true;
      count.textContent = '';
      position();
    }
    function choose(entry, newTab) {
      if (!current() || !result || !entry) return;
      hideMenu();
      if (newTab) q.addTab(entry.path);
      else q.navigate(entry.path,pane).then(ok => {
        if (ok && pane === q.activePane() && pane.path === entry.path)
          pane.viewport.focus({preventScroll:true});
      }).catch(error => liveToast(error.message || String(error),true));
    }
    function focus(index) {
      if (!result || result.total === 0) return;
      const {total,offset,folders} = result;
      const target = (index + total) % total;
      if (target < offset || target >= offset + folders.length) {
        load(target,target);
        return;
      }
      const row = list.children[target-offset];
      row.focus({preventScroll:true});
      row.scrollIntoView({block:'nearest'});
    }
    function paint(data,where) {
      result = data;
      const {folders,offset,total,pageSize,current:checked} = data;
      const requested = pendingOpen;
      pendingOpen = null;
      if (!total) {
        note(filter.value.trim() ? t('没有匹配的项目。','No items match the filter.') :
          t('没有可切换的子文件夹。','No subfolders available.'));
        return;
      }
      if (requested && requested.value === filter.value) {
        choose(folders[0],requested.newTab);
        return;
      }
      count.textContent = quantity(total,'folder');
      const rows = document.createDocumentFragment();
      folders.forEach((entry,i) => {
        const row = e('button','crumb-option');
        row.type = 'button';
        row.title = entry.path;
        row.setAttribute('role','menuitemradio');
        row.setAttribute('aria-checked',String(offset+i===checked));
        row.append(icon('folder'), e('span','',entry.name));
        row.addEventListener('click',event => choose(entry,event.ctrlKey));
        row.addEventListener('auxclick',event => {
          if (event.button === 1) { event.preventDefault(); choose(entry,true); }
        });
        rows.append(row);
      });
      list.replaceChildren(rows);
      footer.hidden = total <= pageSize;
      prev.disabled = offset === 0;
      next.disabled = offset + folders.length >= total;
      page.textContent = (Math.floor(offset/pageSize)+1)+' / '+Math.ceil(total/pageSize);
      position();
      list.scrollTop = 0;
      if (where === 'first') focus(offset);
      else if (where === 'last') focus(offset+folders.length-1);
      else if (typeof where === 'number') focus(where);
      else if (!filter.value.trim() && checked !== null)
        list.children[checked-offset]?.scrollIntoView({block:'center'});
    }
    async function load(offset, where, refresh = false) {
      if (!current()) return;
      clearTimeout(timer);
      const id = ++revision;
      result = null;
      filter.focus({preventScroll:true});
      note(t('正在读取…','Loading…'));
      try {
        const data = await q.rpc('browse',{
          foldersOnly:true, path:parentPath, currentChild:currentChildPath,
          showHidden:!!q.state.prefs.showHidden, showProtected:!!q.state.prefs.showProtected,
          filter:filter.value, offset, refresh, slot:'crumb'
        });
        if (id === revision && current()) paint(data,where);
      } catch (error) {
        if (id !== revision || !current()) return;
        pendingOpen = null;
        note(error.message || String(error));
        const retry = e('button','crumb-retry',t('重试','Retry'));
        retry.type = 'button';
        retry.addEventListener('click', () => load(undefined,undefined,true));
        list.append(retry);
        position();
      }
    }
    function keydown(event) {
      const key = event.key;
      if (shortcuts.action(event) === 'address') {
        event.preventDefault();
        hideMenu();
        q.focusAddress();
        return;
      }
      if (shortcuts.action(event) === 'refresh') { event.preventDefault(); load(undefined,undefined,true); return; }
      // Enter may arrive before the filter timer fires. Open only the first
      // result for this exact input and only while this menu is still active.
      if (event.target === filter && key === 'Enter' && !result && !event.altKey &&
          filter.value.trim() && !list.querySelector('.crumb-retry')) {
        event.preventDefault();
        pendingOpen = {value:filter.value,newTab:event.ctrlKey};
        return;
      }
      if (!result?.total || event.altKey) return;
      const {offset,folders,total,pageSize} = result;
      const i = Array.prototype.indexOf.call(list.children,event.target);
      const selected = i >= 0 ? offset+i : (!filter.value.trim() ? result.current : null);
      let target;
      if (key === 'ArrowDown') target = selected === null ? offset : selected+1;
      else if (key === 'ArrowUp') target = selected === null ? offset+folders.length-1 : selected-1;
      else if (key === 'PageDown') target = Math.min(total-1,offset+pageSize);
      else if (key === 'PageUp') target = Math.max(0,offset-pageSize);
      else if (key === 'Home' && i >= 0) target = 0;
      else if (key === 'End' && i >= 0) target = total-1;
      else if (key === 'Enter' && (i >= 0 || event.target === filter)) {
        event.preventDefault();
        choose(folders[(selected ?? offset)-offset],event.ctrlKey);
        return;
      } else {
        if (i >= 0 && !event.ctrlKey && (key === 'Backspace' || (key.length === 1 && key !== ' ')))
          filter.focus({preventScroll:true});
        return;
      }
      event.preventDefault();
      focus(target);
    }
    filter.addEventListener('input',event => {
      clearTimeout(timer);
      ++revision;
      pendingOpen = null;
      result = null;
      note(t('正在读取…','Loading…'));
      if (!event.isComposing) timer = setTimeout(() => load(0),75);
    });
    filter.addEventListener('compositionend', () => {
      clearTimeout(timer);
      timer = setTimeout(() => load(0),75);
    });
    load();
  };

  function sortMenu(control) {
    if (openMenu && menuAnchor === control) return hideMenu();
    const pane = q.activePane();
    if (!pane) return;
    beginMenu();
    menuAnchor = control;
    control.setAttribute('aria-expanded','true');
    for (const [key, label] of q.headerColumns) {
      const selected = pane.sort === key;
      const item = add(label, selected && pane.descending ? 'down' : 'up',
        selected ? (pane.descending ? t('降序', 'Descending') : t('升序', 'Ascending')) : '', () => q.sortBy(pane, key));
      item.setAttribute('role','menuitemradio');
      item.setAttribute('aria-checked',String(selected));
      if (!selected) item.querySelector('.icon').style.visibility = 'hidden';
    }
    const bounds = control.getBoundingClientRect();
    endMenu(bounds.left, bounds.bottom + 4);
  }
  function viewMenu(control) {
    if (!control || !q.activePane()) return;
    if (openMenu && menuAnchor === control) {
      hideMenu();
      return;
    }
    const mode = q.viewMode();
    beginMenu();
    menuAnchor = control;
    control.setAttribute('aria-expanded', 'true');
    for (const [value, label, kind] of [
      ['details', t('详细信息', 'Details'), 'details'],
      ['list', t('列表', 'List'), 'list'],
      ['small', t('小图标', 'Small icons'), 'small-icons'],
      ['medium', t('中图标', 'Medium icons'), 'view'],
      ['large', t('大图标', 'Large icons'), 'large-icons'],
    ]) {
      const item = add(label, kind, '', () => q.setViewMode(value));
      item.setAttribute('role', 'menuitemradio');
      item.setAttribute('aria-checked', String(value === mode));
    }
    const at = control.getBoundingClientRect();
    endMenu(at.left, at.bottom + 3);
  }
  function activePath() {
    return q.activePane()?.path;
  }
  function zipPath(path) {
    return window.QingyuArchive.isArchive(path);
  }

  async function perform(command, args, message, refresh = false) {
    const data = await q.rpc(command,args);
    if (message) liveToast(typeof message === 'function' ? message(data) : message);
    if (refresh) q.refresh(true);
    return data;
  }
  const preview = item => window.QingyuPreview.show(item);
  const monitor = (path, edit = false) => window.QingyuMonitor.show(path, edit);
  const pathsOf = items => items.map(item => item.path);
  function fileCount(count) {
    return quantity(count);
  }
  const copy = (items, cut = false) => items.length && perform('copy_files',
    {paths:pathsOf(items),cut}, (cut ? t('已剪切 ','Cut ') : t('已复制 ','Copied '))+fileCount(items.length));
  const copyPath = items => items.length && perform('copy_text',{text:pathsOf(items).join('\r\n')},
    t('已复制 {n} 个路径', items.length === 1 ? 'Copied 1 path' : 'Copied {n} paths', {n:items.length}));
  const recycle = items => window.FileSkiffRecycle.run(pathsOf(items));
  const locate = (item, newTab) => q.locateSearchItem(item, newTab);
  const pin = path => {
    if (!path) return;
    const existing = q.state.favorites.findIndex(location => q.same(location.path,path));
    if (existing >= 0) {
      q.state.favorites.splice(existing,1);
      liveToast(t('已从常用位置移除', 'Removed from favorites'));
    } else {
      const known = q.state.locations.find(place => !/drive/i.test(place.kind) && q.same(place.path, path));
      q.state.favorites.push(known ?? {name:q.basename(path), path, kind:'folder'});
      liveToast(t('已添加到常用位置', 'Added to favorites'));
    }
    q.renderSidebar();
    return q.saveNow();
  };
  const transfer = (items, destination, move) => {
    if (!destination || !items.length) return;
    return perform('transfer',{paths:pathsOf(items),path:destination,move},move?t('已移动到目标目录', 'Moved to the destination'):t('已复制到目标目录', 'Copied to the destination'),true);
  };

  // Keep the entered name and the original target together until Windows accepts
  // the change. A conflict should not force the user to start again.
  function editName(item, directory) {
    if (dialog.open) return;
    const pane = q.activePane();
    const fromSearch = q.searchOpen();
    const initial = item?.name || t('新建文件夹', 'New folder');
    const field = e('input');
    field.type = 'text';
    field.value = initial;
    field.maxLength = 255;
    field.spellcheck = false;
    field.required = true;
    field.setAttribute('aria-label',t('名称', 'Name'));
    const form = e('form','name-editor');
    const error = e('div','field-error');
    error.setAttribute('role','alert');
    const submit = e('button','primary',item ? t('重命名', 'Rename') : t('创建', 'Create'));
    submit.type = 'submit';
    const cancel = e('button','',t('取消', 'Cancel'));
    cancel.type = 'button';
    cancel.addEventListener('click',()=>dialog.close());
    const controls = e('div','dialog-actions');
    controls.append(cancel,submit);
    const title = e('h2','',item ? t('重命名', 'Rename') : t('新建文件夹', 'New folder'));
    const folder = e('div','name-folder',directory);
    folder.title = directory;
    form.append(title,folder,field,error,controls);
    dialog.replaceChildren(form);
    const preventClose = event => { if (field.readOnly) event.preventDefault(); };
    dialog.addEventListener('cancel',preventClose);
    dialog.addEventListener('close',()=>dialog.removeEventListener('cancel',preventClose),{once:true});
    form.addEventListener('submit',async event=>{
      event.preventDefault();
      if (field.readOnly) return;
      if (item && field.value===initial) return dialog.close();
      submit.disabled = cancel.disabled = field.readOnly = true;
      let target;
      try {
        target = await q.rpc(item ? 'rename' : 'new_folder', {path:item?.path || directory,name:field.value});
      } catch (err) {
        submit.disabled = cancel.disabled = field.readOnly = false;
        error.textContent = err.message || String(err);
        field.focus();
        return;
      }
      dialog.close();
      liveToast(item ? t('已重命名', 'Renamed') : t('已创建文件夹', 'Folder created'));
      try {
        await q.refresh(true);
        if (!fromSearch && pane === q.activePane() && q.same(directory,pane.path)) {
          const found = await q.revealPath(pane,target);
          if (!found && pane.filter) liveToast(t('操作成功，当前筛选条件隐藏了该项目', 'Done. The current filter hides this item.'));
        }
      } catch (err) { liveToast(err.message,true); }
    });
    dialog.showModal();
    field.focus();
    const dot = initial.lastIndexOf('.');
    field.setSelectionRange(0,item && !item.isDir && dot>0 ? dot : initial.length);
  }
  function rename(items) {
    if (items.length>1) return window.QingyuBatchRename.show(items);
    if (items.length) editName(items[0],q.parentOf(items[0].path));
  }
  async function dissolve(item) {
    const result = await q.rpc('dissolve', {path:item.path});
    q.refresh(true);
    const moved = t('已移出 {n} 项', 'Items moved: {n}', {n:result.moved});
    const numbered = result.renamed ? ' · ' + t('{n} 项同名自动编号', 'Name conflicts resolved: {n}', {n:result.renamed}) : '';
    if (result.sourceRemoved) {
      liveToast(moved+numbered+t('，已删除空文件夹', '. Empty folder removed.'));
    } else {
      liveToast(moved+numbered+t('。','. ')+(result.error || t('源文件夹仍保留。', 'The source folder was kept.')), true);
    }
  }
  function createFolder(path) {
    if (path) editName(null,path);
  }

  function commands(name) {
    const items=q.selection();
    const first=items[0];
    const current=activePath();
    switch(name) {
      case 'settings': return window.FileSkiffSettings.show();
      case 'rebuildIndex': return perform('search',{action:'rebuild'},t('正在后台核对本机索引', 'Refreshing the local index'));
      case 'newFolder': return createFolder(current);
      case 'copy': return copy(items);
      case 'cut': return copy(items,true);
      case 'copyPath': return copyPath(items);
      case 'paste': return current && perform('paste',{path:current},t('已粘贴文件', 'Files pasted'),true);
      case 'recycle': return recycle(items);
      case 'rename': return rename(items);
      case 'archive':
        if (first && items.length===1 && !first.isDir && zipPath(first.path)) return q.open(first);
        if (current && items.length) return window.QingyuArchive.create(items,current);
        return liveToast(t('先选择要压缩的文件或文件夹', 'Select files or folders to archive'));
      case 'lan': return window.FileSkiffLan.show(items, items.length ? 'send' : 'receive');
      case 'monitor': return monitor(current);
      case 'terminal': return current && perform('terminal',{path:current,kind:'default'});
      case 'pin': return pin(current);
      case 'open': return first && q.open(first);
      case 'properties': return first && perform('properties',{path:first.path});
      default: return;
    }
  }
  q.action=(name, control) => Promise.resolve().then(()=>{
    if (name === 'view') return viewMenu(control);
    if (name === 'sort') return sortMenu(control);
    return commands(name);
  })
    .catch(error=>liveToast(error.message || String(error),true));

  q.context=(event,pane,item)=>{
    beginMenu(event);
    if (item && !q.selection().some(entry=>entry.path===item.path)) q.select(pane,item,{});
    const items=q.selection();
    const single=items.length===1;
    const hit=single ? items[0] : null;
    if(q.picker){
      if (hit) {
        add(t('打开','Open'),'folder',shortcuts.first('open'),()=>q.open(hit));
        if (window.QingyuPreview.supports(hit))
          add(t('完整预览', 'Quick Look'),'preview',shortcuts.first('quickLook'),()=>preview(hit));
      }
      if (items.length) add(t('复制路径', 'Copy path'),'copy',shortcuts.first('copyPath'),()=>copyPath(items));
      if (!q.searchOpen()) add(t('新建文件夹','New folder'),'new-folder',shortcuts.first('newFolder'),()=>commands('newFolder'));
      endMenu(event.clientX,event.clientY);
      return;
    }
    if (item) {
      const quick = e('div','menu-quick');
      const quickAction = (label, glyph, key, fn) => {
        const control = add(label,glyph,'',fn);
        control.title = shortcuts.title(key,label);
        control.setAttribute('aria-label',label);
        quick.append(control);
      };
      quickAction(t('剪切', 'Cut'),'cut','cut',()=>copy(items,true));
      quickAction(t('复制', 'Copy'),'copy','copy',()=>copy(items));
      quickAction(single?t('重命名', 'Rename'):t('批量更名', 'Rename all'),'rename','rename',()=>rename(items));
      quickAction(t('删除', 'Delete'),'recycle','recycle',()=>recycle(items));
      ui.append(quick);
      sep();
      add(t('打开', 'Open'),'forward',shortcuts.first('open'),()=>q.open(hit),!single);
      if (hit?.isDir) add(t('在新标签页中打开', 'Open in new tab'),'add','',()=>{ if(q.searchOpen())q.closeSearch(); q.addTab(hit.path); });
      if (q.searchOpen()) {
        add(t('打开所在位置', 'Open file location'),'folder',shortcuts.first('locate'),()=>locate(hit,false),!single);
        add(t('在新标签页中定位', 'Locate in new tab'),'add',shortcuts.first('locateNew'),()=>locate(hit,true),!single);
      }
      if (hit?.isDir) {
        add(q.isPinned(hit.path)?t('从常用位置移除', 'Remove from favorites'):t('添加到常用位置', 'Add to favorites'),'pin','',()=>pin(hit.path));
        add(t('监控文件夹…', 'Monitor folder…'),'monitor','',()=>monitor(hit.path,true));
      }
      if (!single || window.QingyuPreview.supports(hit)) add(t('完整预览', 'Quick Look'),'preview',shortcuts.first('quickLook'),()=>preview(hit),!single);
      sep();
      add(t('复制路径', 'Copy path'),'copy',shortcuts.first('copyPath'),()=>copyPath(items));
      add(t('加入暂存清单', 'Add to file shelf'),'shelf',shortcuts.first('shelfAdd'),()=>window.FileSkiffShelf.add(items.map(item=>item.path)));
      if (items.every(entry=>!entry.isDir)) {
        add(t('局域网发送…', 'Send over LAN…'),'lan','',()=>window.FileSkiffLan.show(items,'send'));
      }
      if (q.otherPane()) {
        const destination=q.otherPane().path;
        add(t('复制到另一栏', 'Copy to other pane'),'split','',()=>transfer(items,destination,false));
        add(t('移到另一栏', 'Move to other pane'),'split','',()=>transfer(items,destination,true));
      }
      sep();
      if (hit?.isDir) add(t('解散文件夹', 'Move contents up and remove folder'),'up','',()=>dissolve(hit));
      if (hit && !hit.isDir && zipPath(hit.path)) add(t('查看 / 解压压缩包', 'View or extract archive'),'archive','',()=>q.open(hit));
      if (!q.searchOpen()) {
        const archive = window.QingyuArchive;
        const name = archive.suggestedName(items,pane.path);
        add(t('压缩为「{name}」', 'Compress to “{name}”', {name}),'archive','',()=>archive.quick(items,pane.path));
        if(items.length>1) add(t('分别压缩为 ZIP', 'Create separate ZIPs'),'archive','',()=>archive.quick(items,pane.path,true));
        add(t('新建压缩包…', 'Create archive…'),'archive','',()=>archive.create(items,pane.path));
      }
      sep();
      add(t('属性', 'Properties'),'settings',shortcuts.first('properties'),()=>perform('properties',{path:hit.path}),!single);
    } else if (pane?.path && !q.searchOpen()) {
      add(t('新建文件夹', 'New folder'),'new-folder',shortcuts.first('newFolder'),()=>createFolder(pane.path));
      add(t('粘贴', 'Paste'),'paste',shortcuts.first('paste'),()=>perform('paste',{path:pane.path},t('已粘贴文件', 'Files pasted'),true));
      add(t('复制当前文件夹路径', 'Copy this folder’s path'),'copy',shortcuts.first('copyAddress'),()=>copyPath([{path:pane.path}]));
      add(q.isPinned(pane.path)?t('从常用位置移除', 'Remove from favorites'):t('添加到常用位置', 'Add to favorites'),'pin',shortcuts.first('pin'),()=>pin(pane.path));
      sep();
      add(t('刷新', 'Refresh'),'refresh',shortcuts.first('refresh'),()=>q.refresh(true));
      add(t('局域网接收…', 'Receive over LAN…'),'lan','',()=>window.FileSkiffLan.show([],'receive'));
      add(t('在此打开终端', 'Open terminal here'),'terminal',shortcuts.first('terminal'),()=>perform('terminal',{path:pane.path,kind:'default'}));
      add(t('监控文件夹…', 'Monitor folder…'),'monitor',shortcuts.first('monitor'),()=>monitor(pane.path,true));
    }
    if (!ui.childElementCount) {hideMenu();return;}
    endMenu(event.clientX,event.clientY);
  };

  q.shelfMenu=(event, anchor, entries)=>{
    beginMenu(event);
    menuAnchor = anchor;
    for(const row of entries) {
      if (!row) sep();
      else add(row[0], row[1], row[2], () => {
        anchor.focus({preventScroll:true});
        return row[3]();
      }, row[4]);
    }
    endMenu(event.clientX,event.clientY);
  };
  q.tabContext=(event,tab)=>{
    beginMenu(event);
    const path=tab.path;
    if (!q.pageFor(tab)) {
      add(t('复制标签页', 'Duplicate tab'),'add',shortcuts.first('duplicateTab'),()=>q.addTab(path));
      add(t('复制文件夹路径', 'Copy folder path'),'copy',shortcuts.first('copyAddress'),()=>copyPath([{path}]));
      if (!q.picker) add(t('在此打开终端', 'Open terminal here'),'terminal',shortcuts.first('terminal'),()=>perform('terminal',{path,kind:'default'}));
      sep();
    }
    add(t('重新打开关闭的标签页', 'Reopen closed tab'),'refresh',shortcuts.first('reopenTab'),()=>q.reopenTab());
    add(t('关闭其他标签页', 'Close other tabs'),'split','',()=>{
      q.switchTab(tab.id);
      for (const other of [...q.state.tabs]) if (other!==tab) q.closeTab(other.id);
    },q.state.tabs.length===1);
    add(t('关闭标签页', 'Close tab'),'close',shortcuts.first('closeTab'),()=>q.closeTab(tab.id),q.state.tabs.length===1);
    endMenu(event.clientX,event.clientY);
  };

  q.placeContext=(event,place)=>{
    beginMenu(event);
    add(t('打开', 'Open'),'forward','',()=>q.navigate(place.path));
    add(t('在新标签页中打开', 'Open in new tab'),'add','',()=>q.addTab(place.path));
    add(t('复制路径', 'Copy path'),'copy',shortcuts.first('copyPath'),()=>copyPath([{path:place.path}]));
    if(q.picker){endMenu(event.clientX,event.clientY);return;}
    if (!/drive/i.test(place.kind)) add(t('监控文件夹…', 'Monitor folder…'),'monitor','',()=>monitor(place.path,true));
    else add(t('磁盘属性', 'Drive properties'),'settings','',()=>perform('properties',{path:place.path}));
    const index=event.currentTarget?.dataset.favorite ? q.state.favorites.indexOf(place) : -1;
    if(index>=0) {
      sep();
      add(t('移到最上面', 'Move to top'),'up','',()=>{
        q.state.favorites.splice(index,1);
        q.state.favorites.unshift(place);
        q.renderSidebar();q.save();
      },index===0);
      add(t('从常用位置移除', 'Remove from favorites'),'close','',()=>pin(place.path));
    }
    endMenu(event.clientX,event.clientY);
  };

  q.drop=(paths,event,pane,item)=>{
    if (q.picker) return;
    const destination=item?.isDir ? item.path : pane?.path;
    if (!destination || !paths.length || paths.some(path=>q.same(path,destination))) return;
    // Returning to the same folder after a slight movement is a no-op.
    // Ctrl explicitly requests duplicates. Ordinary paste remains unchanged.
    const copyHere = event?.ctrlKey===true;
    const picked = copyHere ? paths : paths.filter(path=>!q.same(q.parentOf(path),destination));
    if (!picked.length) return;
    const move = event?.shiftKey===true && !copyHere;
    perform('transfer',{path:destination,paths:picked,move},move?t('已移动选中的项目', 'Selected items moved'):t('已复制选中的项目', 'Selected items copied'),true).catch(error=>liveToast(error.message || String(error),true));
  };
  document.addEventListener('pointerdown',event=>{if(openMenu&&!ui.contains(event.target)&&!menuAnchor?.contains(event.target))hideMenu();});
  document.addEventListener('contextmenu',event=>event.preventDefault());
  window.addEventListener('blur',hideMenu);
  window.addEventListener('resize',hideMenu);

  document.addEventListener('keydown',event=>{
    if(event.isComposing || event.defaultPrevented || document.querySelector('dialog:modal') || event.target.closest?.('.monitor-dialog'))return;
    const key=event.key;
    if(openMenu){
      if(key==='Escape'){event.preventDefault();const anchor=menuAnchor;hideMenu();anchor?.focus();return;}
      if(key==='Tab'){event.preventDefault();hideMenu();q.activePane()?.viewport.focus({preventScroll:true});return;}
      if(crumbMenu) return crumbMenu.keydown(event);
      if(['ArrowDown','ArrowUp','ArrowLeft','ArrowRight'].includes(key)){
        const set=[...ui.querySelectorAll('button:not([disabled])')];
        const index=set.indexOf(document.activeElement);
        set[(index+(['ArrowDown','ArrowRight'].includes(key)?1:-1)+set.length)%set.length]?.focus();
        event.preventDefault();return;
      }
      return;
    }
    const cmd = shortcuts.action(event);
    const keyTarget = event.target;
    if (event.keyCode === 229 || event.getModifierState?.('AltGraph')) return;
    // Keep document reader widgets, editors, media controls and search
    // filters in charge of their own keys. A remapping must not allow a
    // destructive file operation to leak through a text selection.
    const typing = keyTarget.isContentEditable || keyTarget.closest?.('input,textarea,select,[role="textbox"]');
    const search = q.searchOpen();
    const page = q.pageFor();
    if (q.picker?.key(event,cmd)) return;
    if (!search && !page && window.FileSkiffShelf?.routeKey(event, cmd)) return;
    if (!search && page) {
      // Never let an action reach a selection in the concealed directory.
      const tabNumber = event.ctrlKey && !event.shiftKey && !event.altKey && /^[1-9]$/.test(key);
      if (key === 'Escape' || (cmd === 'back' && (!typing || event.altKey)) || (event.altKey && key === 'ArrowLeft')) {
        event.preventDefault();
        if (!event.repeat) page.goBack();
        return;
      }
      if (cmd === 'refresh') {
        event.preventDefault();
        if (!event.repeat) page.refresh();
        return;
      }
      if (key.toLowerCase() === 'f' && event.ctrlKey && !event.altKey && !event.shiftKey) {
        event.preventDefault(); page.focus(); return;
      }
      if (cmd === 'address' || cmd === 'shelf') {
        if (!q.leavePage(false)) return;
      } else if (!tabNumber && !['settings','shortcuts','sidebar','newTab','closeTab','nextTab','previousTab','reopenTab'].includes(cmd)) {
        return;
      }
    }
    if (keyTarget.closest?.('.pdf-reader,.office-reader,.text-tools,.text-search,.preview-source,.preview-folder-filter')
        && !['preview','refresh','address','newTab','reopenTab','nextTab','previousTab','settings','shortcuts'].includes(cmd)) return;
    if (search && keyTarget.closest?.('#searchFilterArea, #searchScopes, .search-kinds, #toggleSearchFilters, #searchMatchMode, #matchHint')
        && key !== 'Escape' && cmd !== 'search') return;
    if (keyTarget.id === 'searchInput' && (cmd === 'locate' || cmd === 'locateNew')) return;
    if (typing && event.ctrlKey && !event.altKey && !event.shiftKey && /^[acvxyz]$/i.test(key)) return;
    const plain = !event.metaKey && !event.ctrlKey && !event.altKey;
    if (typing && plain && (key.length === 1 || ['Enter','Backspace','Delete'].includes(key))) return;
    const button = keyTarget instanceof HTMLButtonElement;
    if (button && plain && (key === 'Enter' || key === ' ')) return;

    let run;
    if (key === 'Escape' && search) run = q.closeSearch;
    else if (!search && !typing && !event.metaKey && !event.altKey && event.ctrlKey && !event.shiftKey && /^[1-9]$/.test(key)) {
      const tab = key === '9' ? q.state.tabs.at(-1) : q.state.tabs[Number(key) - 1];
      if (tab) run = () => {
        q.switchTab(tab.id);
        q.activePane()?.viewport?.focus({preventScroll:true});
      };
    } else if (cmd && ['settings','shortcuts','search','refresh','shelf'].includes(cmd)) {
      if (cmd === 'settings') run = () => commands('settings');
      if (cmd === 'shortcuts') run = () => {
        window.FileSkiffSettings.show('shortcuts');
        document.getElementById('shortcutSearch')?.focus({preventScroll:true});
      };
      if (cmd === 'search') run = q.showSearch;
      if (cmd === 'refresh') run = () => q.refresh(true);
      if (cmd === 'shelf') run = () => window.FileSkiffShelf.show();
    } else if (!search && ['address','filter','newWindow','newTab','duplicateTab','closeTab','reopenTab','nextTab','previousTab','preview'].includes(cmd)) {
      switch (cmd) {
        case 'address': run = q.focusAddress; break;
        case 'filter': run = () => { const field = document.getElementById('filter'); field.focus(); field.select(); }; break;
        case 'newWindow': run = () => q.rpc('new_window', {path:activePath()}); break;
        case 'newTab': case 'duplicateTab': run = () => q.addTab(activePath()); break;
        case 'closeTab': run = () => q.closeTab(q.state.activeTab); break;
        case 'reopenTab': run = q.reopenTab; break;
        case 'nextTab': case 'previousTab': run = () => q.cycleTab(cmd === 'nextTab' ? 1 : -1); break;
        case 'preview': run = q.togglePreview; break;
      }
    } else if (cmd === 'shelfAdd' && (!typing || search)) {
      run = () => window.FileSkiffShelf.add(q.selection().map(item=>item.path));
    } else if (typing || keyTarget.closest?.('.preview-player') || keyTarget.getAttribute?.('role') === 'separator') return;
    else if (!search && q.otherPane() && (cmd === 'otherPane' || (plain && key === 'Tab' && keyTarget.matches('.viewport')))) {
      run = () => q.otherPane().viewport.focus({preventScroll:true});
    } else if (plain && (key === 'ArrowDown' || key === 'ArrowUp' ||
        (!search && ['Home','End','PageUp','PageDown'].includes(key)) ||
        (!search && q.viewMode() !== 'details' && (key === 'ArrowLeft' || key === 'ArrowRight')))) {
      run = () => q.moveSelection(key,event.shiftKey);
    } else if (search && (cmd === 'locate' || cmd === 'locateNew')) {
      run = () => locate(q.selection()[0],cmd === 'locateNew');
    } else if (['copy','copyPath','cut','selectAll','recycle','rename','open','properties','quickLook','operations'].includes(cmd)) {
      if (cmd === 'selectAll') run = q.selectAll;
      else if (cmd === 'operations') run = () => window.FileSkiffOperations.show();
      else if (cmd === 'quickLook') {
        const item = q.selection()[0];
        if (item) run = () => preview(item);
      } else run = () => commands(cmd);
    } else if (!search) {
      switch (cmd) {
        case 'back': run = () => q.history(-1); break;
        case 'forward': run = () => q.history(1); break;
        case 'up': run = q.up; break;
        case 'history': run = () => historyMenu(back.disabled ? forward : back); break;
        case 'sidebar': run = q.toggleSidebar; break;
        case 'split': run = q.toggleSplit; break;
        case 'contextMenu': run = () => {
          const pane = q.activePane();
          const row = pane.viewport.querySelector('.cursor');
          const rect = (row || pane.viewport).getBoundingClientRect();
          q.context({preventDefault(){},clientX:rect.left+24,clientY:row ? rect.bottom : rect.top+24},pane,row?.entry);
        }; break;
        case 'copyAddress': run = () => copyPath([{path:activePath()}]); break;
        case 'newFolder': case 'paste': case 'pin': case 'archive':
        case 'terminal': case 'monitor': case 'lan': run = () => commands(cmd); break;
      }
    }
    if (run) {
      event.preventDefault();
      if (event.repeat && cmd && !['back','forward','up','nextTab','previousTab'].includes(cmd)) return;
      Promise.resolve().then(run).catch(error=>liveToast(error.message || String(error),true));
    }
  },true);
})();
