(() => {
  'use strict';
  const q = window.Qingyu;
  const { t, isEnglish } = window.FileSkiffI18n;
  const ui = document.querySelector('#menu');
  const dialog = document.querySelector('#dialog');
  let menuEpoch = 0;
  let openMenu = false;
  let menuAnchor = null;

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
    openMenu = false;
    menuAnchor?.setAttribute('aria-expanded', 'false');
    menuAnchor = null;
    const revision = ++menuEpoch;
    ui.style.pointerEvents = 'none';
    const reduced = document.documentElement.classList.contains('reduce-motion')
      || matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (!reduced) ui.animate([{opacity: 1}, {opacity: 0}], {duration: 85, easing: 'ease-out'});
    setTimeout(() => {
      if (revision === menuEpoch) { ui.hidden = true; ui.replaceChildren(); }
    }, reduced ? 0 : 90);
  }
  function beginMenu(event) {
    if (event) event.preventDefault();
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
    return count + t(' 项', count === 1 ? ' item' : ' items');
  }
  const copy = (items, cut = false) => items.length && perform('copy_files',
    {paths:pathsOf(items),cut}, (cut ? t('已剪切 ','Cut ') : t('已复制 ','Copied '))+fileCount(items.length));
  const copyPath = items => items.length && perform('copy_text',{text:pathsOf(items).join('\r\n')},
    t('已复制 '+items.length+' 个路径', 'Copied '+items.length+(items.length === 1 ? ' path' : ' paths')));
  const recycle = items => items.length && perform('recycle',{paths:pathsOf(items)},
    t('已将 '+fileCount(items.length)+'移到回收站', 'Moved '+fileCount(items.length)+' to the Recycle Bin'),true);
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
    const moved = t('已移出 '+result.moved+' 项', 'Items moved: '+result.moved);
    const numbered = result.renamed ? t('，其中 '+result.renamed+' 项同名自动编号', '. Name conflicts resolved: '+result.renamed) : '';
    if (result.sourceRemoved) {
      liveToast(moved+numbered+t('，已删除空文件夹', '. Empty folder removed.'));
    } else {
      liveToast(moved+numbered+t('。','. ')+(result.error || t('源文件夹仍保留。', 'The source folder was kept.')), true);
    }
  }
  function createFolder(path) {
    if (path) editName(null,path);
  }

  function settings() {
    const form=e('form');
    form.append(e('h2','',t('设置', 'Settings')));
    form.className='settings-form';
    const language=e('label','theme-choice',t('语言','Language'));
    const picker=e('select');
    picker.id='language';
    picker.append(new Option('简体中文','zh-CN'),new Option('English','en'));
    picker.value=q.state.prefs.language;
    picker.addEventListener('change',async()=>{
      picker.disabled=true;
      try {
        await q.changeLanguage(picker.value);
        if (form.isConnected && dialog.open) {
          settings();
          dialog.querySelector('#language').focus({preventScroll:true});
        }
      } catch (error) {
        picker.disabled=false;
        picker.value=q.state.prefs.language;
        liveToast(error.message,true);
      }
    });
    language.append(picker);
    form.append(language);
    const theme=e('label','theme-choice',t('外观', 'Appearance'));
    const choice=e('select');
    for (const [key,label] of [['system',t('跟随系统', 'System')],['light',t('浅色', 'Light')],['dark',t('深色', 'Dark')]]) {
      choice.append(new Option(label,key));
    }
    choice.value=q.state.prefs.theme;
    choice.addEventListener('change',()=>q.setTheme(choice.value));
    theme.append(choice);
    form.append(theme);
    const toggles = [
      ['showHidden',t('显示隐藏文件', 'Show hidden files')],
      ['showProtected',t('显示受保护的系统文件', 'Show protected system files')],
      ['showExtensions',t('显示已知文件扩展名', 'Show file extensions')],
      ['restoreTabs',t('下次启动恢复标签页', 'Restore tabs on startup')],
      ['reduceMotion',t('减少界面动效', 'Reduce motion')],
    ];
    for (const [key,label] of toggles) {
      const line=e('label');
      const check=e('input');
      check.type='checkbox';
      check.checked=q.state.prefs[key] === undefined ? key==='showExtensions'||key==='restoreTabs' : Boolean(q.state.prefs[key]);
      check.addEventListener('change',()=>{
        q.state.prefs[key]=check.checked;
        document.documentElement.classList.toggle('reduce-motion',q.state.prefs.reduceMotion===true);
        q.save();
        if (key==='showHidden' || key==='showProtected') q.refresh(true);
        if (key==='showExtensions') q.repaint();
      });
      line.append(document.createTextNode(label),check);
      form.append(line);
    }
    const actions=e('div','dialog-actions');
    const about=e('button','about-button');
    about.id='aboutButton';
    about.type='button';
    about.append(icon('info'),t('关于', 'About'));
    about.addEventListener('click',()=>window.FileSkiffAbout.show(dialog,settings));
    const phone=e('button','phone-settings-button');
    phone.id='phoneSettingsButton';
    phone.type='button';
    phone.append(icon('lan-phone'),t('手机互传', 'Phone transfers'));
    phone.addEventListener('click',()=>window.FileSkiffLan.settings());
    const integration=e('button');
    integration.id='integrationButton';
    integration.type='button';
    integration.append(icon('monitor'),t('系统集成', 'System integration'));
    integration.addEventListener('click',()=>window.FileSkiffIntegration.show(dialog,settings));
    const tools=e('div','settings-tools');
    tools.append(phone,integration);
    const done=e('button','primary',t('完成', 'Done'));
    done.type='button';
    done.addEventListener('click',()=>dialog.close());
    actions.append(about,done);
    form.append(tools,actions);
    dialog.replaceChildren(form);
    if (!dialog.open) dialog.showModal();
  }

  function commands(name) {
    const items=q.selection();
    const first=items[0];
    const current=activePath();
    switch(name) {
      case 'settings': return settings();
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
    if (item) {
      const quick = e('div','menu-quick');
      const quickAction = (label, glyph, key, fn) => {
        const control = add(label,glyph,'',fn);
        control.title = label + (isEnglish() ? ' ('+key+')' : '（'+key+'）');
        control.setAttribute('aria-label',label);
        quick.append(control);
      };
      quickAction(t('剪切', 'Cut'),'cut','Ctrl+X',()=>copy(items,true));
      quickAction(t('复制', 'Copy'),'copy','Ctrl+C',()=>copy(items));
      quickAction(single?t('重命名', 'Rename'):t('批量更名', 'Rename all'),'rename','F2',()=>rename(items));
      quickAction(t('删除', 'Delete'),'recycle','Delete',()=>recycle(items));
      ui.append(quick);
      sep();
      add(t('打开', 'Open'),'forward','Enter',()=>q.open(hit),!single);
      if (hit?.isDir) add(t('在新标签页中打开', 'Open in new tab'),'add','',()=>{ if(q.searchOpen())q.closeSearch(); q.addTab(hit.path); });
      if (q.searchOpen()) {
        add(t('打开所在位置', 'Open file location'),'folder','Ctrl+Enter',()=>locate(hit,false),!single);
        add(t('在新标签页中定位', 'Locate in new tab'),'add','Ctrl+Shift+Enter',()=>locate(hit,true),!single);
      }
      if (hit?.isDir) {
        add(q.isPinned(hit.path)?t('从常用位置移除', 'Remove from favorites'):t('添加到常用位置', 'Add to favorites'),'pin','',()=>pin(hit.path));
        add(t('监控文件夹…', 'Monitor folder…'),'monitor','',()=>monitor(hit.path,true));
      }
      add(t('完整预览', 'Quick Look'),'preview','Space',()=>preview(hit),!single);
      sep();
      add(t('复制路径', 'Copy path'),'copy','Ctrl+Shift+C',()=>copyPath(items));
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
        add(t('压缩为「'+name+'」', 'Compress to “'+name+'”'),'archive','',()=>archive.quick(items,pane.path));
        if(items.length>1) add(t('分别压缩为 ZIP', 'Create separate ZIPs'),'archive','',()=>archive.quick(items,pane.path,true));
        add(t('新建压缩包…', 'Create archive…'),'archive','',()=>archive.create(items,pane.path));
      }
      sep();
      add(t('属性', 'Properties'),'settings','Alt+Enter',()=>perform('properties',{path:hit.path}),!single);
    } else if (pane?.path && !q.searchOpen()) {
      add(t('新建文件夹', 'New folder'),'new-folder','Ctrl+Shift+N',()=>createFolder(pane.path));
      add(t('粘贴', 'Paste'),'paste','Ctrl+V',()=>perform('paste',{path:pane.path},t('已粘贴文件', 'Files pasted'),true));
      add(t('复制当前文件夹路径', 'Copy this folder’s path'),'copy','',()=>copyPath([{path:pane.path}]));
      add(q.isPinned(pane.path)?t('从常用位置移除', 'Remove from favorites'):t('添加到常用位置', 'Add to favorites'),'pin','Ctrl+D',()=>pin(pane.path));
      sep();
      add(t('刷新', 'Refresh'),'refresh','F5',()=>q.refresh(true));
      add(t('局域网接收…', 'Receive over LAN…'),'lan','',()=>window.FileSkiffLan.show([],'receive'));
      add(t('在此打开终端', 'Open terminal here'),'terminal','',()=>perform('terminal',{path:pane.path,kind:'default'}));
      add(t('监控文件夹…', 'Monitor folder…'),'monitor','',()=>monitor(pane.path,true));
    }
    if (!ui.childElementCount) {hideMenu();return;}
    endMenu(event.clientX,event.clientY);
  };

  q.tabContext=(event,tab)=>{
    beginMenu(event);
    const path=tab[tab.active].path;
    add(t('复制标签页', 'Duplicate tab'),'add','',()=>q.addTab(path));
    add(t('复制文件夹路径', 'Copy folder path'),'copy','',()=>copyPath([{path}]));
    add(t('在此打开终端', 'Open terminal here'),'terminal','',()=>perform('terminal',{path,kind:'default'}));
    sep();
    add(t('重新打开关闭的标签页', 'Reopen closed tab'),'refresh','Ctrl+Shift+T',()=>q.reopenTab());
    add(t('关闭其他标签页', 'Close other tabs'),'split','',()=>{
      q.switchTab(tab.id);
      for (const other of [...q.state.tabs]) if (other!==tab) q.closeTab(other.id);
    },q.state.tabs.length===1);
    add(t('关闭标签页', 'Close tab'),'close','Ctrl+W',()=>q.closeTab(tab.id),q.state.tabs.length===1);
    endMenu(event.clientX,event.clientY);
  };

  q.placeContext=(event,place)=>{
    beginMenu(event);
    add(t('打开', 'Open'),'forward','',()=>q.navigate(place.path));
    add(t('在新标签页中打开', 'Open in new tab'),'add','',()=>q.addTab(place.path));
    add(t('复制路径', 'Copy path'),'copy','Ctrl+Shift+C',()=>copyPath([{path:place.path}]));
    if (!/drive/i.test(place.kind)) add(t('监控文件夹…', 'Monitor folder…'),'monitor','',()=>monitor(place.path,true));
    else add(t('磁盘属性', 'Drive properties'),'settings','',()=>perform('properties',{path:place.path}));
    const index=q.state.favorites.indexOf(place);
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
    const destination=item?.isDir ? item.path : pane?.path;
    if (!destination || !paths.length) return;
    const move = event?.shiftKey===true && !event?.ctrlKey;
    perform('transfer',{path:destination,paths,move},move?t('已移动选中的项目', 'Selected items moved'):t('已复制选中的项目', 'Selected items copied'),true).catch(error=>liveToast(error.message || String(error),true));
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
      if(['ArrowDown','ArrowUp','ArrowLeft','ArrowRight'].includes(key)){
        const set=[...ui.querySelectorAll('button:not([disabled])')];
        const index=set.indexOf(document.activeElement);
        set[(index+(['ArrowDown','ArrowRight'].includes(key)?1:-1)+set.length)%set.length]?.focus();
        event.preventDefault();return;
      }
      return;
    }
    const typing=event.target instanceof HTMLElement && ['INPUT','TEXTAREA','SELECT'].includes(event.target.tagName);
    const ctrl=event.ctrlKey,shift=event.shiftKey,alt=event.altKey;
    const lower=key.toLowerCase();
    let run;
    if (ctrl&&!alt&&lower==='f') run=()=>q.showSearch();
    else if (ctrl&&!alt&&lower==='l'&&!q.searchOpen()) run=()=>q.focusAddress();
    else if (ctrl&&!alt&&lower==='t'&&!q.searchOpen()) run=shift ? q.reopenTab : ()=>q.addTab(activePath());
    else if (ctrl&&!alt&&key==='Tab'&&!q.searchOpen()) run=()=>q.cycleTab(shift ? -1 : 1);
    else if (ctrl&&!alt&&lower==='b'&&!q.searchOpen()&&!typing) run=q.toggleSidebar;
    else if (alt&&!ctrl&&lower==='p'&&!q.searchOpen()) run=q.togglePreview;
    else if (ctrl&&!alt&&lower==='k'&&!q.searchOpen()) run=()=>{
      const field=document.getElementById('filter');
      field.focus();field.select();
    };
    else if (ctrl&&!alt&&lower==='w'&&!q.searchOpen()) run=()=>q.closeTab(q.state.activeTab);
    else if (key==='Escape'&&q.searchOpen()) run=()=>q.closeSearch();
    else if (key==='F5') run=()=>q.refresh(true);
    else if (typing || event.target.closest?.(".preview-player")) return;
    else if (event.target.getAttribute?.('role')==='separator') return;
    else if (shift&&key==='F10'&&!q.searchOpen()) run=()=>{
      const pane=q.activePane();
      const row=pane.viewport.querySelector('.cursor');
      const rect=(row || pane.viewport).getBoundingClientRect();
      q.context({preventDefault(){},clientX:rect.left+24,clientY:row ? rect.bottom : rect.top+24},pane,row?.entry);
    };
    else if (!q.searchOpen()&&q.otherPane()&&(key==='F6'||(key==='Tab'&&!ctrl&&!alt&&event.target.matches('.viewport'))))
      run=()=>q.otherPane().viewport.focus({preventScroll:true});
    else if (!q.searchOpen()&&!alt&&!ctrl&&['Home','End','PageUp','PageDown'].includes(key)) run=()=>q.moveSelection(key,shift);
    else if (!q.searchOpen()&&key==='Backspace'&&!alt&&!ctrl) run=()=>q.history(-1);
    else if(alt&&key==='ArrowLeft')run=()=>q.history(-1);
    else if(alt&&key==='ArrowRight')run=()=>q.history(1);
    else if(alt&&key==='ArrowUp')run=()=>q.up();
    else if(ctrl&&shift&&lower==='n'&&!q.searchOpen())run=()=>commands('newFolder');
    else if(ctrl&&shift&&lower==='c')run=()=>commands('copyPath');
    else if(ctrl&&!alt&&lower==='c')run=()=>commands('copy');
    else if(ctrl&&!alt&&lower==='x')run=()=>commands('cut');
    else if(ctrl&&!alt&&lower==='v'&&!q.searchOpen())run=()=>commands('paste');
    else if(ctrl&&!alt&&lower==='d'&&!q.searchOpen())run=()=>commands('pin');
    else if(ctrl&&!alt&&lower==='a')run=()=>q.selectAll();
    else if(key==='Delete'&&!shift&&!event.repeat)run=()=>commands('recycle');
    else if(key==='F2'&&!event.repeat)run=()=>commands('rename');
    else if(key==='Enter'&&alt)run=()=>commands('properties');
    else if(key==='Enter'&&ctrl&&q.searchOpen())run=()=>locate(q.selection()[0],shift);
    else if(key==='Enter'&&!alt&&!ctrl&&!(event.target instanceof HTMLButtonElement))run=()=>commands('open');
    else if(key===' '&&!alt&&!ctrl&&!(event.target instanceof HTMLButtonElement)){
      const item=q.selection()[0];
      if(item&&!event.repeat)run=()=>preview(item);
    }else if(!ctrl&&!alt&&(key==='ArrowDown'||key==='ArrowUp'||
      (!q.searchOpen()&&q.viewMode()!=='details'&&(key==='ArrowLeft'||key==='ArrowRight'))))run=()=>q.moveSelection(key,shift);
    if(run){event.preventDefault();Promise.resolve().then(run).catch(error=>liveToast(error.message || String(error),true));}
  },true);
})();
