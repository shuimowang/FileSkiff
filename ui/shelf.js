(() => {
  'use strict';
  const q = window.Qingyu;
  const {t, onChange, quantity} = window.FileSkiffI18n;
  const rpc = (action, data = {}) => q.rpc('shelf', {action, ...data});
  const el = (tag, cls = '', text = '') => {
    const item = document.createElement(tag);
    if (cls) item.className = cls;
    if (text) item.textContent = text;
    return item;
  };
  function icon(name) {
    const glyph = el('span', 'icon icon-' + name);
    glyph.setAttribute('aria-hidden', 'true');
    return glyph;
  }
  function button(id, glyph, label, click, plain = false) {
    const b = el('button', plain ? 'icon-button' : 'tool-button');
    b.type = 'button';
    if (id) b.id = id;
    if (label) {
      b.title = label;
      b.setAttribute('aria-label', label);
    }
    if (glyph) b.append(icon(glyph));
    if (!plain && label) b.append(el('span', '', label));
    b.addEventListener('click', click);
    return b;
  }
  const name = () => t('暂存清单', 'File shelf');
  const checked = new Set();
  let state = {revision: 0, items: []};
  let busy = false, destination = '', confirm = null, anchorId = null;
  const selected = () => state.items.filter(item => checked.has(item.id));
  const pathNames = ids => {
    const keys = new Set(ids);
    return state.items.filter(item => keys.has(item.id)).map(item => item.path);
  };
  const dialog = el('dialog', 'dialog shelf');
  dialog.id = 'shelfDialog';
  dialog.setAttribute('aria-labelledby', 'shelfTitle');
  document.body.append(dialog);
  const entry = button('shelfButton', 'shelf', '', show);
  const searchEntry = button('shelfSearchButton', 'shelf', '', show);
  const searchAdd = button('shelfSearchAdd', 'add', '', () => add(q.selection().map(i => i.path)), true);
  document.getElementById('operationsButton').before(entry);
  document.getElementById('searchLocate').before(searchAdd, searchEntry);
  function updateQuickButton(b) {
    if (!b) return;
    const count = state.items.length;
    let badge = b.querySelector('.quick-count');
    if (!count) badge?.remove();
    else {
      if (!badge) {
        badge = el('span','quick-count');
        badge.setAttribute('aria-hidden','true');
        b.append(badge);
      }
      badge.textContent = count > 99 ? '99+' : String(count);
    }
    b.title = window.FileSkiffShortcuts.title('shelf', count ? name() + ' · ' + quantity(count) : name());
    b.setAttribute('aria-label', b.title);
  }
  function badges() {
    updateQuickButton(document.querySelector('.quick-place[data-kind=shelf]'));
    const n = state.items.length;
    const plain = state.items.filter(item => !item.isDir && !item.issue);
    const size = plain.length ? q.formatSize(plain.reduce((sum,item)=>sum+(item.size||0),0)) : '';
    const sizeLabel = size ? (plain.length < n ? t('文件合计 ', 'Files: ') : '') + size : '';
    for (const b of [entry,searchEntry]) {
      b.replaceChildren(icon('shelf'), el('span','shelf-label',t('暂存','Shelf')));
      if (n) b.append(el('span','shelf-count',String(n)));
      b.classList.toggle('loaded', n > 0);
      if (b === entry && sizeLabel) b.append(el('span','shelf-bytes',sizeLabel));
      b.title = window.FileSkiffShortcuts.title('shelf', [name(),quantity(n),sizeLabel].filter(Boolean).join(' · '));
      b.setAttribute('aria-label', b.title);
      b.setAttribute('aria-haspopup','dialog');
    }
    searchAdd.title = window.FileSkiffShortcuts.title('shelfAdd', t('加入暂存清单','Add to file shelf'));
    searchAdd.setAttribute('aria-label',searchAdd.title);
  }
  onChange(badges);
  window.FileSkiffShortcuts.onChange(badges);
  badges();

  const message = el('div','shelf-message');
  message.setAttribute('role','status');
  const list = el('div','shelf-list');
  list.id = 'shelfItems';
  list.setAttribute('role', 'group');
  const summary = el('span','shelf-summary');
  const titleCount = el('span','shelf-tally');
  const all = el('input');
  all.type = 'checkbox';
  all.id = 'shelfAll';
  const controls = {};
  const path = el('span','shelf-path');
  const notice = el('div','shelf-notice');
  const footer = el('div','shelf-actions');
  const prompt = el('div','shelf-prompt');
  const itemsBar = el('div','shelf-tools');
  const targetBar = el('div','shelf-destination');
  const area = el('div', 'shelf-body');
  const info = el('p','shelf-info');
  const header = el('header','shelf-header');
  const exit = button('shelfClose','close','',()=>dialog.close(),true);
  dialog.append(header, area, exit);
  area.append(info,itemsBar,list,notice,targetBar,footer,prompt,message);

  function say(text, failure = false) {
    if (!dialog.open) { if (text) q.toast(text, failure); return; }
    message.textContent = text;
    message.classList.toggle('error',failure);
  }
  function confirmAction(text, caption, action) {
    confirm = action;
    const no = button('shelfCancel','',t('取消','Cancel'),cancelConfirm);
    const yes = button('shelfConfirm','',caption,() => {
      const task = confirm;
      cancelConfirm();
      task?.();
    });
    yes.classList.add('primary');
    prompt.replaceChildren(el('span','',text), no, yes);
    prompt.hidden = false;
    footer.hidden = true;
    list.inert = targetBar.inert = itemsBar.inert = true;
    no.focus();
  }
  function cancelConfirm() {
    confirm = null;
    prompt.hidden = true;
    footer.hidden = !state.items.length;
    list.inert = targetBar.inert = itemsBar.inert = false;
  }
  function update(next) {
    const previous = new Set(state.items.map(i=>i.id));
    const present = new Set(next.items.map(i=>i.id));
    for (const id of checked) if (!present.has(id)) checked.delete(id);
    for (const item of next.items) if (!previous.has(item.id)) checked.add(item.id);
    state = next;
    badges();
    if (dialog.open) renderList();
  }

  async function run(task) {
    if (busy || confirm) return;
    busy = true;
    area.inert = true;
    dialog.setAttribute('aria-busy','true');
    const focus = dialog.open ? document.activeElement : null;
    const focusedRow = focus?.closest('[data-shelf-id]');
    const index = focusedRow ? [...list.children].indexOf(focusedRow) : -1;
    try {
      await task();
    } catch(err) {
      if (dialog.open) {
        try { update(await rpc('check')); } catch (_) {}
      }
      say(err.message || String(err),true);
    } finally {
      busy = false;
      area.inert = false;
      dialog.setAttribute('aria-busy','false');
      if (dialog.open && !document.querySelector('dialog[open]:not(#shelfDialog)')) {
        const target = index >= 0 ? list.children[Math.min(index, list.children.length-1)]?.querySelector('input') : null;
        if (target) target.focus({preventScroll:true});
        else if (focus?.isConnected && !focus.disabled) focus.focus({preventScroll:true});
      }
    }
  }

  async function add(paths) {
    if (!paths?.length) return say(t('请先选择文件或文件夹。','Select files or folders first.'),true);
    if (busy || confirm) return say(t('请先完成当前操作。','Finish the current action first.'),true);
    return run(async () => {
      const next = await rpc('add', {paths,revision:state.revision});
      update(next);
      const parts = [];
      if (next.added) parts.push(t('已暂存 {items}', 'Added {items} to the shelf', {items:quantity(next.added)}));
      if (next.duplicates) parts.push(t('{items} 已收录或已包含在文件夹中', '{items} already included', {items:quantity(next.duplicates)}));
      if (next.merged) parts.push(t('合并了 {items} 子项', 'Merged {items} into folders', {items:quantity(next.merged)}));
      say(parts.join(' · '));
    });
  }

  function setDestination(value) {
    if (!value) return;
    destination=value;
    path.textContent = path.title = value;
    for (const key of ['here','other']) {
      const data = key==='here'?q.activePane():q.otherPane();
      controls[key].setAttribute('aria-pressed',String(!!data && q.same(data.path,value)));
    }
    controls.copy.title = t('复制到 ','Copy to ') + destination;
  }

  function updateSelection() {
    const items = selected();
    const n=items.length, total=state.items.length;
    const problems=items.filter(entry=>entry.issue).length;
    const duplicates = new Set(items.map(item=>item.name.toLowerCase())).size < n;
    const folders=items.filter(entry=>entry.isDir).length;
    const bytes=items.reduce((sum,item)=>sum+(item.size || 0),0);
    titleCount.textContent = quantity(total);
    all.indeterminate = n>0 && n<total;
    all.checked = n>0 && n===total;
    summary.textContent = t('已选 {n} / {total}', '{n} of {total} selected', {n,total})
      + (n>folders?'  ·  '+q.formatSize(bytes):'')
      + (folders?'  ·  '+quantity(folders,'folder'):'');
    for (const row of list.querySelectorAll('[data-shelf-id]')) {
      const active=checked.has(+row.dataset.shelfId);
      row.querySelector('input').checked=active;
      row.classList.toggle('chosen',active);
    }
    controls.remove.disabled = !n;
    controls.copy.disabled = controls.archive.disabled = !n || problems>0;
    controls.send.disabled = !n || !!folders || problems>0;
    controls.phone.hidden = !window.FileSkiffLan.canSendToPhone();
    controls.phone.disabled = controls.phone.hidden || !n || !!folders || problems>0;
    notice.classList.toggle('invalid',problems>0);
    const hint = problems
      ? t('有 {n} 项已变化或无法读取。请核对来源，或取消勾选。','{n} changed or unavailable. Review or uncheck these items.', {n:problems})
      : folders ? t('文件夹按当前内容复制或压缩。发送前请先压缩。','Folders use their current contents. Archive folders before sending.')
      : n>128 ? t('发到电脑每批最多 128 个文件，可在发送前精简清单。','Reduce the list to 128 files in the PC transfer dialog.')
      : duplicates ? t('不同目录有同名文件。复制或合包时自动编号，原件不变。',
        'Duplicate names are numbered in the copy or archive. Original names stay unchanged.') : '';
    notice.replaceChildren(el('span','',hint));
    if(problems && n>problems){
      notice.append(button('shelfExclude','',t('取消勾选异常项','Uncheck unavailable'),()=>{
        for(const item of items) if(item.issue) checked.delete(item.id);
        updateSelection();
        say(t('已取消勾选异常项，清单仍保留这些项目。','Unavailable items remain on the shelf, unchecked.'));
      }));
    }
    notice.hidden = !hint;
  }

  function remove(ids) {
    if (!ids.length) return;
    return run(async()=>{
      update(await rpc('remove',{ids,revision:state.revision}));
      say(t('已移出清单，原文件保留。','Removed from the shelf. Source files kept.'));
    });
  }

  function clear() {
    confirmAction(t('清空暂存清单？原文件会保留。','Clear the shelf? Your files will be kept.'),
      t('确认清空','Clear shelf'),()=>run(async()=>{
        update(await rpc('clear',{revision:state.revision}));
        say(t('已清空清单','Shelf cleared'));
      }));
  }

  function refresh(item) {
    confirmAction(t('使用此路径现在的项目？请先核对内容。','Use the item now at this path? Check it before proceeding.'),
      t('重新收录','Use current item'),()=>run(async()=>{
        const next=await rpc('refresh',{revision:state.revision,ids:[item.id]});
        update(next);
        const problem=next.items.find(i=>i.id===item.id)?.issue;
        say(problem||t('已更新暂存项。','Shelf item updated.'),!!problem);
      }));
  }

  async function validate(ids) {
    const revision=state.revision;
    const fresh=await rpc('check',{revision});
    const desired=new Set(ids);
    const scope=fresh.items.filter(item=>desired.has(item.id));
    if (scope.length!==ids.length || scope.some(i=>i.issue) || revision!==fresh.revision) {
      update(fresh);
      list.querySelector('.invalid')?.scrollIntoView({block:'nearest'});
      say('',true);
      return null;
    }
    return scope;
  }

  function preview(item) {
    if (!window.QingyuPreview.supports(item)) {
      say(t('此文件仅显示基本信息。','Only file details are available.'));
      return;
    }
    return run(async()=>{
      const fresh=await validate([item.id]);
      if(!fresh || !dialog.open) return;
      const quick=document.getElementById('quickLook');
      const shown = window.QingyuPreview.show(fresh[0],{nested:true,edit:false});
      if(quick.open)quick.addEventListener('close',()=>{if(dialog.open)check();},{once:true});
      await shown;
    });
  }

  function locate(item) {
    if (busy) return;
    dialog.close();
    q.locateSearchItem(item, true).catch(error=>q.toast(error.message,true));
  }

  function renderList() {
    if (!dialog.open) return;
    const offset = list.scrollTop;
    const hasItems=state.items.length>0;
    list.replaceChildren();
    footer.hidden=itemsBar.hidden=targetBar.hidden=!hasItems;
    controls.clear.disabled=!hasItems;
    if (!hasItems) {
      const empty = el('div','shelf-empty');
      empty.append(icon('shelf'),el('strong','',t('把散落的文件放到一起','Collect files from different folders')),
        el('p','',t('在文件夹或搜索结果中右键添加，也可以拖到状态栏的「暂存」。',
          'Right-click items in a folder or search results to add them, or drag them to Shelf in the status bar.')));
      const picked=q.selection().map(i=>i.path);
      if(picked.length)empty.append(button('shelfAddSelected','add',t('加入选中的 {items}','Add {items}', {items:quantity(picked.length)}),()=>add(picked)));
      list.append(empty);
    }
    const rows = document.createDocumentFragment();
    for (const item of state.items) {
      const row=el('div','shelf-row');
      row.dataset.shelfId=item.id;
      row.classList.toggle('invalid',!!item.issue);
      const label=el('label','shelf-pick');
      const box=el('input');
      box.type='checkbox';
      box.setAttribute('aria-label',item.name);
      box.addEventListener('click',event=>{
        const items=state.items;
        const previous=items.findIndex(i=>i.id===anchorId);
        const current=items.indexOf(item);
        if(event.shiftKey && previous>=0 && current>=0){
          for (const between of items.slice(Math.min(previous,current),Math.max(previous,current)+1)){
            if(box.checked) checked.add(between.id); else checked.delete(between.id);
          }
        }else anchorId=item.id;
      });
      box.addEventListener('change',()=>{
        if (box.checked) checked.add(item.id); else checked.delete(item.id);
        updateSelection();
      });
      const copy=el('span','shelf-source');
      const display=el('bdi','shelf-name',item.name);
      display.title=item.path;
      const folder=q.parentOf(item.path) || '';
      const source=el('bdi','shelf-parent',folder);
      source.title=folder;
      copy.append(display,source);
      label.append(box,q.fileIcon(item,'file-icon',false,true),copy);
      const size=el('span','shelf-size',item.issue || (item.isDir?t('文件夹','Folder'):q.formatSize(item.size)));
      size.title=size.textContent;
      const tools=el('div','shelf-row-tools');
      if (item.issue) {
        const adopt=button('','refresh',t('重新收录','Update item'),()=>refresh(item),true);
        adopt.classList.add('shelf-adopt');
        tools.append(adopt);
      } else {
        if(window.QingyuPreview.supports(item)) tools.append(button('','preview',t('预览','Preview'),()=>preview(item),true));
      }
      tools.append(button('','folder',t('定位到来源','Show in folder'),()=>locate(item),true),
        button('','close',t('移出清单','Remove from shelf'),()=>remove([item.id]),true));
      row.append(label,size,tools);
      rows.append(row);
    }
    list.append(rows);
    list.scrollTop=offset;
    if(hasItems)q.scheduleIcons();
    updateSelection();
  }

  function process(action) {
    if (action==='phone' && !window.FileSkiffLan.canSendToPhone()) return;
    const ids=selected().map(item=>item.id);
    if(!ids.length)return;
    return run(async()=>{
      const items=await validate(ids);
      if(!items || !dialog.open)return;
      const shelf={ revision:state.revision, ids };
      if(action==='copy'){
        const dest=destination;
        say(t('正在复制…','Copying…'));
        const result=await rpc('copy',{...shelf,path:dest});
        update(result);
        q.refresh(true).catch(()=>{});
        const done=result.outputs?.length||0;
        const partial=done!==ids.length;
        say(t('已复制 {n} / {total} 项到 {path}', 'Copied {n} of {total} to {path}', {n:done,total:ids.length,path:dest}),partial);
        return;
      }
      dialog.close();
      if(action==='archive') return window.QingyuArchive.create(items,destination,{shelf});
      await window.FileSkiffLan.show(items,action==='phone'?'phone':'send',{shelf});
    });
  }

  function check() {
    return run(async()=>{
      update(await rpc('check'));
      const n=state.items.filter(i=>i.issue).length;
      if(n)list.querySelector('.invalid')?.scrollIntoView({block:'nearest'});
      say(n && !selected().some(item=>item.issue) ? t('清单中有 {n} 项异常。','Unavailable items on the shelf: {n}', {n}):'',n>0);
    });
  }

  async function show() {
    if (dialog.open || document.querySelector('dialog:modal')) return;
    anchorId = null;
    header.replaceChildren(icon('shelf'), el('h2','',name()),titleCount);
    header.querySelector('h2').id='shelfTitle';
    controls.clear=button('shelfClear','',t('清空','Clear'),clear);
    header.append(button('shelfRefresh','refresh',t('核对来源','Check sources'),check,true),controls.clear);
    exit.title=t('关闭清单','Close shelf');
    exit.setAttribute('aria-label',exit.title);
    info.textContent=t('仅保留本窗口的路径引用。移出或清空不会删除文件，关窗后清单清空。',
      'This window keeps references only. Removing items leaves files intact. The shelf clears when the window closes.');
    message.textContent='';
    list.setAttribute('aria-label', name());
    const selectAll=el('label','shelf-select-all');
    all.setAttribute('aria-label',t('全选','Select all'));
    selectAll.append(all,summary);
    controls.remove=button('shelfRemove','',t('移出所选','Remove selected'),()=>remove(selected().map(i=>i.id)));
    itemsBar.replaceChildren(selectAll,controls.remove);
    const other=q.otherPane();
    controls.here=button('shelfHere','',t('当前目录','Here'),()=>setDestination(q.activePane()?.path));
    controls.other=button('shelfOther','',t('另一栏','Other pane'),()=>setDestination(other?.path));
    controls.other.hidden=!other;
    controls.choose=button('shelfChoose','',t('浏览…','Browse…'),()=>run(async()=>{
      const picked=await q.rpc('pick_folder',{path:destination});
      if(picked)setDestination(picked);
    }));
    targetBar.replaceChildren(el('span','',t('输出到','Save to')),path,controls.here,controls.other,controls.choose);
    controls.copy=button('shelfCopy','copy',t('复制到目录','Copy to folder'),()=>process('copy'));
    controls.copy.classList.add('primary');
    controls.archive=button('shelfArchive','archive',t('压缩…','Archive…'),()=>process('archive'));
    controls.send=button('shelfSend','lan',t('发到电脑','Send to PC'),()=>process('send'));
    controls.phone=button('shelfPhone','lan-phone',t('发到手机','Send to phone'),()=>process('phone'));
    footer.replaceChildren(controls.archive,controls.send,controls.phone,controls.copy);
    setDestination(other?.path || q.activePane()?.path);
    cancelConfirm();
    dialog.showModal();
    renderList();
    exit.focus({preventScroll:true});
    if (!busy) await check();
  }

  all.addEventListener('change',()=>{
    checked.clear();
    if(all.checked) for (const item of state.items) checked.add(item.id);
    updateSelection();
  });
  dialog.addEventListener('cancel',event=>{
    if(confirm){event.preventDefault();cancelConfirm();}
  });
  dialog.addEventListener('close',()=>{
    cancelConfirm();
    list.replaceChildren();
  });
  dialog.addEventListener('keydown',event=>{
    if (busy || confirm || event.altKey || event.isComposing) return;
    if (event.ctrlKey && event.key.toLowerCase()==='a'){
      event.preventDefault();all.checked=true;all.dispatchEvent(new Event('change'));return;
    }
    if(['ArrowUp','ArrowDown'].includes(event.key) && event.target === exit) {
      event.preventDefault();
      (event.key==='ArrowUp' ? list.lastElementChild : list.firstElementChild)?.querySelector('input')?.focus();
      return;
    }
    if(event.key==='Delete' && !event.repeat){event.preventDefault();remove(selected().map(i=>i.id));return;}
    const row=event.target.closest('[data-shelf-id]');
    if(!row)return;
    const item=state.items.find(i=>i.id===+row.dataset.shelfId);
    if((event.key==='Enter' || event.key===' ') && !event.ctrlKey && event.target.matches('input') && item && !item.issue){
      event.preventDefault();if(!event.repeat) preview(item);return;
    }
    if(!['ArrowDown','ArrowUp'].includes(event.key))return;
    event.preventDefault();
    const rows=[...list.children],index=rows.indexOf(row);
    rows[Math.max(0,Math.min(rows.length-1,index+(event.key==='ArrowDown'?1:-1)))]?.querySelector('input')?.focus();
  });
  window.FileSkiffShelf={add,show,pathNames,updateQuickButton};
})();
