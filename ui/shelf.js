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
  let busy = false, destination = '', pinned = false, confirm = null, anchorId = null;
  const selected = () => state.items.filter(item => checked.has(item.id));
  const pathNames = ids => {
    const keys = new Set(ids);
    return state.items.filter(item => keys.has(item.id)).map(item => item.path);
  };
  const panel = document.getElementById('shelfDialog');
  const grip = document.getElementById('shelfWidth');
  const visible = () => !panel.hidden;
  let drag, savedScroll = 0, syncEpoch = 0;
  const shortcuts = window.FileSkiffShortcuts;
  function expanded(b) {
    b.setAttribute('aria-controls', panel.id);
    b.setAttribute('aria-expanded', String(visible() && !q.pageFor()));
  }
  const entry = button('shelfButton', 'shelf', '', show);
  const searchEntry = button('shelfSearchButton', 'shelf', '', show);
  const searchAdd = button('shelfSearchAdd', 'add', '', () => add(q.selection().map(i => i.path)), true);
  document.getElementById('operationsButton').before(entry);
  document.getElementById('searchLocate').before(searchAdd, searchEntry);
  function updateQuickButton(b) {
    if (!b) return;
    expanded(b);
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
      expanded(b);
    }
    searchAdd.title = window.FileSkiffShortcuts.title('shelfAdd', t('加入暂存清单','Add to file shelf'));
    searchAdd.setAttribute('aria-label',searchAdd.title);
  }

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
  const addSelected=button('shelfAddSelected','add','',()=>add(q.selection().map(i=>i.path)));
  function syncSelection() {
    if(!addSelected.isConnected) return;
    const count=q.activePane()?.selected.size || 0;
    addSelected.hidden=!count;
    if(count) addSelected.replaceChildren(icon('add'),el('span','',t('加入选中的 {items}','Add {items}',{items:quantity(count)})));
  }
  const path = el('span','shelf-path');
  const notice = el('div','shelf-notice');
  const footer = el('div','shelf-actions');
  const prompt = el('div','shelf-prompt');
  const itemsBar = el('div','shelf-tools');
  const targetBar = el('div','shelf-destination');
  const area = el('div', 'shelf-body');
  const info = el('div','shelf-info');
  const header = el('header','shelf-header');
  const exit = button('shelfClose','close','',close,true);
  panel.append(header, area);
  area.append(footer,itemsBar,list,notice,targetBar,info,message,prompt);
  list.tabIndex = 0;

  function say(text, failure = false) {
    if (!visible()) { if (text) q.toast(text, failure); return; }
    message.textContent = text;
    info.hidden = !!text || !state.items.length;
    clearTimeout(message.timer);
    if (text && !failure) message.timer = setTimeout(() => say(''), 4500);
    message.classList.toggle('error',failure);
  }
  function confirmAction(text, caption, action) {
    if (confirm || busy) return;
    confirm = action;
    prompt.setAttribute('role','alertdialog');
    prompt.setAttribute('aria-label',text);
    const no = button('shelfCancel','',t('取消','Cancel'),cancelConfirm);
    const yes = button('shelfConfirm','',caption,() => {
      const task = confirm;
      cancelConfirm();
      task?.();
    });
    yes.classList.add('primary');
    prompt.replaceChildren(el('span','',text), no, yes);
    prompt.hidden = false;
    controls.clear.disabled = true;
    footer.inert = list.inert = targetBar.inert = itemsBar.inert = true;
    controls.refresh.disabled = true;
    no.focus();
  }
  function cancelConfirm() {
    const restore = prompt.contains(document.activeElement);
    confirm = null;
    prompt.hidden = true;
    controls.refresh.disabled = false;
    controls.clear.disabled = !state.items.length;
    footer.hidden = !state.items.length;
    footer.inert = list.inert = targetBar.inert = itemsBar.inert = false;
    if (restore) focusList();
    if (dirty) queueMicrotask(() => sync());
  }
  function update(next) {
    if (!next.items) return;
    const previous = new Set(state.items.map(i=>i.id));
    const present = new Set(next.items.map(i=>i.id));
    for (const id of checked) if (!present.has(id)) checked.delete(id);
    for (const item of next.items) if (!previous.has(item.id)) checked.add(item.id);
    state = next;
    badges();
    if (visible()) {
      const focused = panel.contains(document.activeElement);
      renderList();
      if (focused && (!panel.contains(document.activeElement) || document.activeElement.disabled)) focusList();
    }
  }

  // Only a shelf action can lock the shelf. Navigation and tab changes on
  // the left stay live. A delayed response never takes their focus back.
  async function run(task) {
    if (busy || confirm) return;
    ++syncEpoch;
    busy = true;
    panel.setAttribute('aria-busy','true');
    try {
      await task();
    } catch(err) {
      try { update(await rpc('check')); } catch (_) {}
      say(err.message || String(err),true);
    } finally {
      busy = false;
      panel.setAttribute('aria-busy','false');
      if (dirty) sync();
    }
  }

  let dirty=false;
  function changed() {
    dirty=true;
    if (!busy && !confirm && !drag) sync();
  }
  async function sync(check = false) {
    if (busy || confirm || drag) return;
    dirty=false;
    const turn = ++syncEpoch;
    try {
      const result = check ? await rpc('check') : await rpc('status', {revision:state.revision});
      if (turn !== syncEpoch || busy || drag || confirm || result.unchanged) return;
      if (check && JSON.stringify(result.items) === JSON.stringify(state.items) && result.revision === state.revision) return;
      update(result);
    } catch (err) {
      if (turn === syncEpoch && visible()) say(err.message,true);
    }
  }
  function init() {
    sync();
    window.addEventListener('focus', () => sync(visible()));
    document.addEventListener('visibilitychange', () => sync(visible()));
    // Native folder notifications keep even a collapsed badge in sync.
    // No interval that polls the disk while the shelf is idle.
  }

  async function add(paths) {
    if (!paths?.length) return say(t('请先选择文件或文件夹。','Select files or folders first.'),true);
    if (busy || confirm) return say(t('请先完成当前操作。','Finish the current action first.'),true);
    return run(async () => {
      const next = await rpc('add', {paths});
      update(next);
      if (next.added && visible()) list.lastElementChild?.scrollIntoView({block:'nearest'});
      const parts = [];
      if (next.added) parts.push(t('已暂存 {items}', 'Added {items} to the shelf', {items:quantity(next.added)}));
      if (next.duplicates) parts.push(t('{items} 已收录或已包含在文件夹中', '{items} already included', {items:quantity(next.duplicates)}));
      if (next.merged) parts.push(t('合并了 {items} 子项', 'Merged {items} into folders', {items:quantity(next.merged)}));
      say(parts.join(' · '));
    });
  }

  function folderLabel(node, value) {
    if (node.title===value && node.childElementCount) return;
    const leaf=q.basename(value);
    const start=value.endsWith(leaf)?value.length-leaf.length:0;
    node.replaceChildren(el('bdi','shelf-prefix',value.slice(0,start)),el('bdi','shelf-leaf',value.slice(start)));
    node.title=value;
  }
  function syncFolder() {
    if (!visible() || !controls.copy) return;
    if (!pinned) destination = q.activePane()?.path || '';
    folderLabel(path,destination);
    controls.here.hidden = !pinned;
    controls.copy.title = t('复制到 ', 'Copy to ') + destination;
    controls.move.title = t('移动到 ', 'Move to ') + destination;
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
    controls.copyPath.disabled = !n;
    for (const row of list.querySelectorAll('[data-shelf-id]')) {
      const active=checked.has(+row.dataset.shelfId);
      row.querySelector('input').checked=active;
      row.classList.toggle('chosen',active);
    }
    controls.remove.disabled = !n;
    controls.move.disabled = controls.copy.disabled = controls.archive.disabled = !n || problems>0;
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
      say(t('暂存清单已变化，请重新选择。', 'The shelf changed. Select the files again.'),true);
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
      if(!fresh || !visible()) return;
      const quick=document.getElementById('quickLook');
      const shown = window.QingyuPreview.show(fresh[0],{nested:true,edit:false});
      if(quick.open)quick.addEventListener('close',()=>{if(visible())check();},{once:true});
      await shown;
    });
  }

  function locate(item, newTab=false) {
    if (busy || confirm) return;
    q.locateSearchItem(item,newTab).catch(error=>say(error.message,true));
  }
  function open(item) {
    if (!item || item.issue) return;
    run(async()=>{
      const fresh=await validate([item.id]);
      if (fresh && visible()) await q.open(fresh[0]);
    });
  }
  const ids = () => selected().map(i=>i.id);
  const idOf = row => +row.dataset.shelfId;
  function pick(item, extend, toggle) {
    const start=state.items.findIndex(i=>i.id===anchorId);
    const end=state.items.indexOf(item);
    if (end < 0) return;
    if (!toggle) checked.clear();
    if (extend && start >= 0) {
      for (const it of state.items.slice(Math.min(start,end),Math.max(start,end)+1)) checked.add(it.id);
    } else {
      if (checked.has(item.id)) checked.delete(item.id); else checked.add(item.id);
      anchorId=item.id;
    }
    updateSelection();
  }
  function menu(event, row, item) {
    event.preventDefault();
    if (busy || confirm) return;
    if (!checked.has(item.id)) pick(item,false,false);
    const disabled=selected().some(i=>i.issue);
    const batch=ids();
    q.shelfMenu(event,row,[
      [t('打开','Open'),'folder',shortcuts.first('open'),()=>open(item),!!item.issue],
      [t('定位到来源','Show in folder'),'folder',shortcuts.first('locate'),()=>locate(item)],
      [t('预览','Preview'),'preview',shortcuts.first('quickLook'),()=>preview(item),!!item.issue||!window.QingyuPreview.supports(item)],
      null,
      [t('复制','Copy'),'copy',shortcuts.first('copy'),()=>process('clipboard',batch),disabled],
      [t('复制路径','Copy path'),'copy',shortcuts.first('copyPath'),()=>process('paths',batch)],
      [t('压缩…','Archive…'),'archive','',()=>process('archive',batch),disabled],
      null,
      [t('移出清单','Remove from shelf'),'close','Del',()=>remove(batch)],
    ]);
  }
  function renderList() {
    if (!visible()) return;
    const offset = list.scrollTop;
    const focused = document.activeElement?.closest('[data-shelf-id]');
    const index = focused ? [...list.children].indexOf(focused) : -1;
    const hasItems=state.items.length>0;
    list.replaceChildren();
    footer.hidden=itemsBar.hidden=targetBar.hidden=!hasItems;
    info.hidden=!hasItems || !!message.textContent;
    controls.clear.disabled=!hasItems;
    if (!hasItems) {
      const empty=el('div','shelf-empty');
      empty.append(icon('shelf'),el('strong','',t('拖动文件或文件夹到这里','Drop files or folders here')),
        el('p','',shortcuts.title('shelfAdd',t('在左侧选择文件后加入暂存','Add selected files from the left'))),
        el('span','',t('仅保存位置，原文件留在原处。','Only references are saved. Originals stay in place.')));
      empty.append(addSelected);
      list.append(empty);
      syncSelection();
    }
    const rows = document.createDocumentFragment();
    for (const item of state.items) {
      const row=el('div','shelf-row');
      row.tabIndex=-1;
      row.dataset.shelfId=item.id;
      row.classList.toggle('invalid',!!item.issue);
      const label=el('div','shelf-pick');
      const box=el('input');
      box.type='checkbox';
      box.setAttribute('aria-label',item.name);
      box.addEventListener('click',event=>{
        const previous=state.items.findIndex(i=>i.id===anchorId);
        const current=state.items.indexOf(item);
        if(event.shiftKey && previous>=0){
          for (const between of state.items.slice(Math.min(previous,current),Math.max(previous,current)+1)){
            if(box.checked) checked.add(between.id); else checked.delete(between.id);
          }
        }else anchorId=item.id;
        if (box.checked) checked.add(item.id); else checked.delete(item.id);
        updateSelection();
      });
      row.addEventListener('contextmenu', e=>menu(e,row,item));
      row.addEventListener('pointerdown', e=>startDrag(e,row,item));
      row.addEventListener('click',e=>{
        if (!e.target.closest('button,input') && !confirm && !busy && e.detail<2) pick(item,e.shiftKey,e.ctrlKey || e.metaKey);
      });
      row.addEventListener('dblclick',e=>{
        if (!e.target.closest('button,input')) open(item);
      });
      const copy=el('span','shelf-source');
      const display=el('bdi','shelf-name',item.name);
      display.title=item.path;
      const folder=q.parentOf(item.path) || '';
      const source=el('span','shelf-parent');
      folderLabel(source,folder);
      copy.append(display,source);
      label.append(box,q.fileIcon(item),copy);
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
    if (focused) (list.querySelector('[data-shelf-id="'+idOf(focused)+'"]') ||
      list.children[Math.min(index,list.children.length-1)]?.closest('[data-shelf-id]') || list).focus({preventScroll:true});
    if(hasItems)q.scheduleIcons();
    updateSelection();
  }

  function process(action, targets=ids(), dest=destination) {
    if (!targets.length || busy || confirm) return;
    const revision=state.revision;
    const execute = () => run(async()=>{
      if (revision!==state.revision) throw Error(t('暂存清单已变化，请重新选择。','The shelf changed. Select the files again.'));
      if (action==='paths') {
        const paths=pathNames(targets);
        await q.rpc('copy_text',{text:paths.join('\r\n')});
        return say(t('已复制 {n} 个路径',paths.length===1?'Copied 1 path':'Copied {n} paths',{n:paths.length}));
      }
      const items=await validate(targets);
      if(!items || !visible()) return;
      const shelf={revision, ids:targets};
      if (action==='clipboard') {
        await rpc('clipboard',shelf);
        return say(t('已复制 ','Copied ')+quantity(targets.length));
      }
      if(action==='copy' || action==='move'){
        const moving=action==='move';
        say(moving?t('正在移动…','Moving…'):t('正在复制…','Copying…'));
        const result=await rpc(action,{...shelf,path:dest});
        update(result);
        q.refresh(true).catch(()=>{});
        const n=moving?result.moved:result.outputs?.length||0;
        const args={n,total:targets.length,path:dest};
        const text=moving?t('已移动 {n} / {total} 项到 {path}','Moved {n} of {total} to {path}',args):
          t('已复制 {n} / {total} 项到 {path}', 'Copied {n} of {total} to {path}',args);
        say([text,result.warning].filter(Boolean).join(' · '),!!result.warning || n!==targets.length);
        return;
      }
      if(action==='archive') return window.QingyuArchive.create(items,dest,{shelf});
      if(action==='phone' && !window.FileSkiffLan.canSendToPhone()) return;
      await window.FileSkiffLan.show(items,action==='phone'?'phone':'send',{shelf});
    });
    if (action==='move') return confirmAction(
      t('将 {items} 的原件移动到 {path}？','Move the originals of {items} to {path}?',{items:quantity(targets.length),path:dest}),
      t('移动','Move'),execute);
    return execute();
  }

  // Stay inside the WebView while crossing the divider. Hand the pointer
  // to Windows exactly once when it leaves the window with the button down.
  function startDrag(event,row,item) {
    if (event.button!==0 || !event.isPrimary || event.target.closest('button,input') || item.issue || busy || confirm) return;
    drag={id:event.pointerId,x:event.clientX,y:event.clientY,row,item};
  }
  function finishDrag() {
    const g=drag;
    drag=null;
    if(!g) return;
    if (dirty) queueMicrotask(() => sync());
    g.overlay?.remove();
    g.target?.classList.remove('qingyu-drop-target');
    if(panel.hasPointerCapture(g.id)) panel.releasePointerCapture(g.id);
    return g;
  }
  function dragTarget(e) {
    const drop=q.dropTarget(document.elementFromPoint(e.clientX,e.clientY));
    if(!drop || drop.shelf) return;
    const dest=drop.item?.isDir ? drop.item.path : drop.pane?.path;
    if(!dest || drag.paths.some(path=>q.same(path,dest))) return;
    const move=e.shiftKey && !e.ctrlKey;
    const targets=drag.ids.filter((id,i)=>e.ctrlKey || !q.same(q.parentOf(drag.paths[i]),dest));
    if(targets.length) return {node:drop.node,dest,targets,move};
  }
  function dragOver(event) {
    const g=drag;
    if(!g || event.pointerId!==g.id) return;
    if(!(event.buttons&1)) return finishDrag();
    if(!g.overlay) {
      if(Math.hypot(event.clientX-g.x,event.clientY-g.y)<5) return;
      if(!checked.has(g.item.id)) pick(g.item,false,false);
      if(selected().some(i=>i.issue)) return finishDrag();
      g.ids=ids();
      g.paths=pathNames(g.ids);
      g.overlay=el('div','qingyu-drag-label');
      document.body.append(g.overlay);
      panel.setPointerCapture(g.id);
    }
    const {clientX:x,clientY:y}=event;
    if(x<0||y<0||x>=innerWidth||y>=innerHeight) {
      finishDrag();
      const shelf={revision:state.revision,ids:g.ids};
      run(()=>q.rpc('shelf_drag',{paths:g.paths,shelf}));
      return;
    }
    const hit=dragTarget(event);
    if(g.target!==hit?.node) {
      g.target?.classList.remove('qingyu-drop-target');
      g.target=hit?.node;
      g.target?.classList.add('qingyu-drop-target');
    }
    g.overlay.textContent=hit?(hit.move?t('移动到 ','Move to '):t('复制到 ','Copy to '))+q.basename(hit.dest)+' · '+quantity(hit.targets.length):quantity(g.ids.length);
    g.overlay.style.left=Math.max(6,Math.min(x+13,innerWidth-g.overlay.offsetWidth-8))+'px';
    g.overlay.style.top=Math.max(6,Math.min(y+12,innerHeight-36))+'px';
  }
  document.addEventListener('pointermove',dragOver,true);
  document.addEventListener('pointerup',event=>{
    if(drag?.id!==event.pointerId) return;
    const hit=drag.overlay && dragTarget(event);
    const g=finishDrag();
    if(!g.overlay) return;
    event.preventDefault();
    if(hit) process(hit.move?'move':'copy',hit.targets,hit.dest);
  },true);
  document.addEventListener('pointercancel',finishDrag,true);
  window.addEventListener('blur',finishDrag);
  function check() {
    return run(async()=>{
      update(await rpc('check'));
      const n=state.items.filter(i=>i.issue).length;
      if(n)list.querySelector('.invalid')?.scrollIntoView({block:'nearest'});
      say(n && !selected().some(item=>item.issue) ? t('清单中有 {n} 项异常。','Unavailable items on the shelf: {n}', {n}):'',n>0);
    });
  }

  function labelPanel() {
    grip.setAttribute('aria-label',t('调整暂存栏宽度','Resize shelf'));
    header.replaceChildren(icon('shelf'), el('h2','',name()),titleCount);
    header.querySelector('h2').id='shelfTitle';
    controls.clear=button('shelfClear','',t('清空','Clear'),clear);
    controls.refresh=button('shelfRefresh','refresh',t('核对来源','Check sources'),check,true);
    header.append(controls.refresh,controls.clear,exit);
    exit.title=t('收起暂存栏','Hide shelf');
    exit.setAttribute('aria-label',exit.title);
    info.textContent=t('移出或清空只影响清单，原文件保留。','Removing or clearing items keeps the originals.');
    list.setAttribute('aria-label',name());
    const selectAll=el('label','shelf-select-all');
    all.setAttribute('aria-label',t('全选','Select all'));
    selectAll.append(all,summary);
    controls.remove=button('shelfRemove','',t('移出所选','Remove selected'),()=>remove(ids()));
    itemsBar.replaceChildren(selectAll,controls.remove);
    controls.here=button('shelfHere','',t('当前目录','Here'),()=>{pinned=false;syncFolder();});
    controls.choose=button('shelfChoose','folder',t('浏览…','Browse…'),()=>run(async()=>{
      const picked=await q.rpc('pick_folder',{path:destination});
      if(picked){pinned=true;destination=picked;syncFolder();}
    }));
    targetBar.replaceChildren(el('span','',t('输出到','Save to')),path,controls.here,controls.choose);
    controls.copy=button('shelfCopy','copy',t('复制到','Copy to'),()=>process('copy'));
    controls.move=button('shelfMove','shelf-move',t('移动到','Move to'),()=>process('move'));
    controls.copyPath=button('shelfCopyPath','shelf-path',t('复制路径','Copy path'),()=>process('paths'),true);
    controls.archive=button('shelfArchive','archive',t('压缩','Archive'),()=>process('archive'));
    controls.send=button('shelfSend','lan',t('发到电脑','Send to PC'),()=>process('send'));
    controls.phone=button('shelfPhone','lan-phone',t('发到手机','Send to phone'),()=>process('phone'));
    footer.replaceChildren(controls.copy,controls.move,controls.archive,controls.send,controls.phone,controls.copyPath);
    cancelConfirm();
  }

  function focusList() {
    (list.querySelector('.chosen') || list.querySelector('.shelf-row') || list).focus({preventScroll:true});
  }
  function close() {
    if (!visible()) return;
    savedScroll=list.scrollTop;
    finishDrag();
    cancelConfirm();
    message.textContent='';
    clearTimeout(message.timer);
    q.layoutShelf(false);
    list.replaceChildren();
    badges();
  }
  function show() {
    if (document.querySelector('dialog:modal')) return;
    const fromSearch=q.searchOpen(), fromPage=!!q.pageFor();
    if (!q.leavePage(false)) return;
    if (fromSearch) q.closeSearch();
    if (visible()) {
      if (fromSearch || fromPage) return focusList();
      return close();
    }
    pinned=false;
    if (message.classList.contains('error')) say('');
    labelPanel();
    q.layoutShelf(true);
    syncFolder();
    badges();
    renderList();
    list.scrollTop=savedScroll;
    focusList();
    sync(true);
  }

  all.addEventListener('change',()=>{
    checked.clear();
    if(all.checked) for (const item of state.items) checked.add(item.id);
    updateSelection();
  });

  function routeKey(event,cmd) {
    if (!visible()) return false;
    const {target,key}=event;
    const inside=panel.contains(target);
    if(cmd==='otherPane' || (key==='Tab' && !event.shiftKey && !event.ctrlKey &&
        (target.matches('.viewport') || target.matches('.shelf-row, .shelf-list')))) {
      event.preventDefault();
      if (inside) q.activePane()?.viewport?.focus({preventScroll:true}); else focusList();
      return true;
    }
    if (!inside) return false;
    // Whitelist global navigation only. A focused shelf must never forward
    // Delete, Cut or other item commands to the underlying folder selection.
    if (['shelf','settings','shortcuts','address','filter','newWindow','newTab','closeTab','nextTab',
      'previousTab','duplicateTab','reopenTab','preview','search','sidebar','split'].includes(cmd) ||
      (event.ctrlKey && /^[1-9]$/.test(key))) return false;
    if(key==='Escape') {
      event.preventDefault();
      if (!event.repeat) {
        if(drag) finishDrag();
        else if(confirm) { cancelConfirm(); focusList(); }
        else close();
      }
      return true;
    }
    if (key==='Tab' || ((key==='Enter' || key===' ') && target.closest('button'))) return true;
    if (cmd==='copy' && target.closest('.shelf-destination') && !window.getSelection()?.isCollapsed) return true;
    if (key===' ' && target===all) return true;
    event.preventDefault();
    if (confirm || busy || drag || event.isComposing) return true;
    const row=target.closest('[data-shelf-id]');
    const item=row && state.items.find(i=>i.id===idOf(row));
    if(['ArrowDown','ArrowUp','Home','End'].includes(key) && state.items.length){
      const index=state.items.indexOf(item);
      const pos=key==='Home'?0:key==='End'?state.items.length-1:
        Math.max(0,Math.min(state.items.length-1,index+(key==='ArrowDown'?1:-1)));
      list.children[pos].focus();
      if(!event.ctrlKey) pick(state.items[pos],event.shiftKey,false);
      return true;
    }
    if(event.repeat) return true;
    if(cmd==='selectAll') {all.checked=true;all.dispatchEvent(new Event('change'));}
    else if(cmd==='refresh') check();
    else if(cmd==='recycle' || key==='Delete') remove(ids());
    else if(cmd==='copy') process('clipboard');
    else if(cmd==='copyPath') process('paths');
    else if(cmd==='archive') process('archive');
    else if(item) {
      if(cmd==='contextMenu') {
        const box=row.getBoundingClientRect();
        menu({preventDefault(){},clientX:box.left+24,clientY:box.bottom},row,item);
      } else if(cmd==='locate'||cmd==='locateNew') locate(item,cmd==='locateNew');
      else if(cmd==='open') open(item);
      else if(cmd==='quickLook' && !item.issue) preview(item);
      else if(event.ctrlKey && key===' ') pick(item,false,true);
    }
    return true;
  }
  onChange(()=>{
    badges();
    if (visible()) {labelPanel();syncFolder();renderList();say('');}
  });
  window.FileSkiffShelf={init,changed,add,show,close,pathNames,updateQuickButton,syncFolder,syncSelection,routeKey};
})();
