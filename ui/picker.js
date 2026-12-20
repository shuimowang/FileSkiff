// An invocation owns a single window and one result. It uses the normal
// directory panes and index but does not participate in session restoration.
window.FileSkiffPicker = function(config) {
  'use strict';
  const q=window.Qingyu, {t,quantity}=window.FileSkiffI18n;
  const $=id=>document.getElementById(id);
  const app=document.querySelector('.app');
  const make=(tag,cls,text)=>{
    const node=document.createElement(tag);
    if(cls)node.className=cls;
    if(text)node.textContent=text;
    return node;
  };
  const glyph=name=>make('span','icon icon-'+name);
  const bind=(el,id)=>{el.id=id;return el;};
  const button=(label,id,fn,cls='tool-button')=>{
    const b=bind(make('button',cls,label),id);
    b.type='button';
    b.addEventListener('click',fn);
    return b;
  };
  const {mode,multiple,source,name,filter,returnToDialog}=config;
  const folder=mode==='folder', saving=mode==='save';
  const title=saving?t('另存为','Save as'):folder?t('选择文件夹','Choose folder'):
    multiple?t('选择多个文件','Select files'):t('选择文件','Select a file');
  const acceptLabel=returnToDialog?t('填入原窗口','Fill in dialog'):
    saving?t('保存','Save'):folder?t('选择文件夹','Choose folder'):t('打开','Open');
  const allTypes=filter==='*.*'||!filter;
  const allowed=allTypes?[]:filter.split(';').map(s=>s.slice(1).toLowerCase());
  const acceptsName=value=>allTypes||allowed.some(ext=>value.toLowerCase().endsWith(ext));
  const matches=item=>item.isDir||(!folder&&acceptsName(item.name));
  const extra=bind(make('form','picker-bar'),'pickerBar');
  const entry=bind(make('input','picker-name'),'pickerName');
  const error=bind(make('div','picker-error'),'pickerError');
  const label=make('label','',folder?t('文件夹','Folder'):t('文件名','File name'));
  label.htmlFor=entry.id;
  entry.autocomplete='off';
  entry.spellcheck=false;
  entry.maxLength=32767;
  entry.value=name||'';
  entry.placeholder=folder?t('当前目录','Here'):saving?t('输入文件名','Enter a file name'):
    t('选择文件或粘贴完整路径','Select a file or paste its full path');
  const types=make('span','picker-type',allTypes?t('所有文件','All files'):filter.replaceAll(';',' · '));
  types.title=types.textContent;
  types.hidden=folder;
  error.setAttribute('role','alert');
  const accept=button(acceptLabel,'pickerAccept',()=>choose(),'picker-primary');
  const cancel=button(t('取消','Cancel'),'pickerCancel',()=>q.rpc('picker_cancel'),'picker-button');
  extra.append(error,label,entry,types,accept,cancel);
  const renderReturn=returnToDialog?returnBar():null;
  app.append(extra);
  app.classList.add('picker-mode');
  let edited=false, signature=null, pending=false, sourceKind='', items=[], epoch=0;
  const chosen=new Map();
  let anchor=-1, sideActive=false, shelfRevision=0;
  const right=bind(make('aside','picker-right'),'pickerSources');
  right.hidden=true;
  const heading=make('h2');
  const close=button('','pickerCloseSource',closeSource,'icon-button');
  close.append(glyph('close'));
  close.title=t('关闭','Close');
  close.setAttribute('aria-label',close.title);
  const head=make('header');
  head.append(heading,close);
  const find=bind(make('input'),'pickerFind');
  find.type='search';
  find.placeholder=t('搜索名称或路径','Search names or paths');
  find.setAttribute('aria-label',find.placeholder);
  const list=bind(make('div','picker-list'),'pickerItems');
  const note=make('p','picker-note');
  right.append(head,find,list,note);
  $('workspace').after(right);
  const sourceBar=make('div','picker-shortcuts operation-group');
  const sources={
    shelf:[t('暂存','Shelf'),'shelf'],recent:[t('最近','Recent'),'history'],
    tabs:[t('已打开','Open folders'),'folder'],favorites:[t('常用位置','Favorites'),'pin'],
    downloads:[t('下载','Downloads'),'download']
  };
  for (const [key,[label,img]] of Object.entries(sources)){
    const b=button('','picker-'+key,()=>chooseSource(key));
    b.append(glyph(img),make('span','',label));
    b.title=label;b.setAttribute('aria-label',label);
    sourceBar.append(b);
  }
  document.querySelector('.operation-spacer').before(sourceBar);
  const panel=bind(make('dialog','dialog picker-replace'),'pickerOverwrite');
  const replaceText=make('p');
  const replaceName=make('strong');
  const keep=button(t('取消','Cancel'),'pickerKeep',()=>panel.close(),'picker-button');
  const replace=button(t('替换','Replace'),'pickerReplace',()=>{panel.close();submit({...candidate,overwrite:true});},'picker-primary');
  const decisions=make('footer');
  decisions.append(keep,replace);
  panel.append(replaceName,replaceText,decisions);
  document.body.append(panel);
  let candidate;
  function message(msg=''){
    error.textContent=msg;
    error.hidden=!msg;
  }
  function selection(){
    return sideActive ? [...chosen.values()] : q.selection(q.activePane());
  }
  // Preview the exact path going back to the original dialog. The backend
  // still validates the result and handles missing extensions on Save As.
  function returnBar(){
    extra.dataset.returnToDialog='true';
    types.id='pickerType';
    const info=bind(make('div','picker-return'),'pickerReturn');
    const target=bind(make('span','picker-target'),'pickerTarget');
    const place=make('bdi'),leaf=make('bdi');
    target.append(place,leaf);
    const hint=bind(make('span','picker-hint'),'pickerHint');
    hint.setAttribute('role','status');
    const confirm=saving?t('仅填入路径，回到原窗口确认保存。','Confirm the save in the original dialog.'):
      folder?t('回到原窗口确认文件夹。','Confirm the folder in the original dialog.'):
      t('回到原窗口确认打开。','Confirm opening in the original dialog.');
    info.append(glyph('folder'),target,hint);
    extra.append(info);
    label.title=label.textContent+'  ·  Alt+N';
    entry.setAttribute('aria-keyshortcuts','Alt+N');
    entry.setAttribute('aria-describedby','pickerHint pickerError');
    accept.setAttribute('aria-describedby','pickerTarget pickerHint');
    cancel.title=t('取消并返回原窗口','Cancel and return to the original dialog')+'  ·  Esc';
    cancel.setAttribute('aria-label',cancel.title);
    const key=make('kbd','','Esc');
    key.setAttribute('aria-hidden','true');
    cancel.append(key);
    return (sel,dir)=>{
      const browse=dir&&!edited&&!folder;
      const args=browse?null:selectionArgs(sel);
      let path=browse?sel[0].path:args?.paths?.[0]||
        (args?.name?join(args.directory,args.name):q.activePane().path);
      const check=!folder&&!allTypes&&!!args;
      const filename=q.basename(path);
      if(check&&saving&&filename.lastIndexOf('.')<=0&&!acceptsName(filename))path+=allowed[0];
      const ok=!check||acceptsName(q.basename(path));
      types.dataset.match=check?String(ok):'';
      entry.setAttribute('aria-invalid',String(!ok));
      if(!ok)accept.disabled=true;
      if(target.title!==path){
        const slash=Math.max(path.lastIndexOf('\\'),path.lastIndexOf('/'));
        place.textContent=path.slice(0,slash+1);
        leaf.textContent=path.slice(slash+1);
        target.title=path;
      }
      const text=ok?confirm:t('文件类型不符合当前筛选条件。','The file type does not match the current filter.');
      if(hint.textContent!==text)hint.textContent=text;
      hint.classList.toggle('mismatch',!ok);
    };
  }
  function sync(){
    const pane=q.activePane();
    if (!pane || pending) return;
    const picked=selection();
    const sig=[pane.id,pane.path,sideActive,...picked.map(i=>i.path)].join('\0');
    const dir=picked.length===1&&picked[0].isDir;
    const invalid=picked.length>1&&(!multiple||picked.some(i=>i.isDir));
    if(signature!==sig){
      signature=sig;
      message();
      edited=false;
      entry.readOnly=multiple && picked.length>1;
      if(!saving) entry.value=folder?(picked[0]?.path||pane.path):
        picked.length>1?quantity(picked.length):dir?'':picked[0]?.name||'';
      else if(picked.length===1&&!dir) entry.value=picked[0].name;
    }
    const browse=dir&&!folder&&!edited;
    accept.textContent=browse?t('打开','Open'):acceptLabel;
    accept.disabled=(!sideActive&&(pane.loading||!!pane.error)&&!edited) || (!edited&&invalid) ||
      (!folder&&!browse&&(edited||saving||!picked.length)&&!entryText());
    renderReturn?.(picked,dir);
    if(invalid)message(multiple?t('请选择文件，或单独打开一个文件夹。','Choose files or open one folder.'):t('一次只能选择一项。','Choose one item.'));
  }
  entry.addEventListener('input',()=>{edited=true;message();sync();});
  entry.addEventListener('focus',()=>{ if(!edited && !entry.readOnly)entry.select(); });
  extra.addEventListener('submit',e=>{e.preventDefault();choose();});
  async function submit(args){
    if(pending)return;
    message();
    pending=true;accept.disabled=entry.disabled=true;
    try{
      if (sideActive && sourceKind==='shelf' && !saving && !edited && args.paths) {
        const byPath=new Map(items.map(i=>[i.path,i.id]));
        if (args.paths.every(p=>byPath.has(p))) args.shelf={revision:shelfRevision,ids:args.paths.map(p=>byPath.get(p))};
      }
      const result=await q.rpc('picker_submit',args);
      if(result?.confirmOverwrite){
        candidate=args;
        replaceName.textContent=t('同名文件已存在，是否替换？','Replace the existing file?');
        replaceText.textContent=result.confirmOverwrite;
        panel.showModal();keep.focus();
      }
    } catch(e){message(e.message||String(e));}
    finally{pending=false;entry.disabled=false;sync();}
  }
  function join(dir,text){
    return dir.replace(/[\\/]+$/,'')+'\\'+text;
  }
  function entryText(){
    return entry.value.trim().replace(/^"(.*)"$/,'$1');
  }
  function selectionArgs(sel){
    if(!edited && !saving && sel.length) return {paths:sel.map(i=>i.path)};
    const text=entryText();
    const dir=saving && sideActive && sel.length===1 && !sel[0].isDir?q.parentOf(sel[0].path):q.activePane().path;
    if(!text)return folder?{paths:[dir]}:null;
    if(/^(?:[A-Za-z]:[\\/]|\\\\)/.test(text))return {paths:[text]};
    if(saving)return {directory:dir,name:text};
    return {paths:[join(dir,text)]};
  }
  async function choose(){
    if(pending||accept.disabled)return;
    const sel=selection();
    if(!edited && sel.length===1 && sel[0].isDir && !folder) return go(sel[0]);
    const args=selectionArgs(sel);
    if(args)return submit(args);
  }
  async function go(item){
    if(item.isDir){
      if(q.searchOpen())q.closeSearch();
      closeSource();
      await q.navigate(item.path);
    }else await open(item);
  }
  async function open(item){
    if(!item || pending)return;
    const files=q.selection();
    if(q.searchOpen())q.closeSearch();
    if(saving){
      closeSource();
      const dir=q.parentOf(item.path);
      if(dir && !q.same(dir,q.activePane().path) && !await q.navigate(dir))return;
      entry.value=item.name;edited=true;
      sync();entry.focus();entry.select();
      return;
    }
    return submit({paths:multiple&&files.some(f=>q.same(f.path,item.path))&&!sideActive?files.map(i=>i.path):[item.path]});
  }
  function searchUpdated(){
    const selected=q.selection(q.searchPane);
    $('searchOpen').disabled=!selected.length || (selected.length>1&&(!multiple||selected.some(i=>i.isDir)));
    $('searchOpen').textContent=selected[0]?.isDir&&!folder?t('打开','Open'):saving?t('选择','Select'):acceptLabel;
  }
  function fromSearch(){
    const items=q.selection(q.searchPane);
    if(!items.length)return;
    if(items[0].isDir&&!folder)return go(items[0]);
    if(saving)return open(items[0]);
    q.closeSearch();submit({paths:items.map(i=>i.path)});
  }
  function constrain(filters){
    if(folder)filters.kind='folder';
    else if(!allTypes && filters.kind!=='folder'){
      const types=[...new Set(allowed.map(s=>s.split('.').pop()))];
      filters.extensions=filters.extensions?.length?filters.extensions.filter(ext=>types.includes(ext)):types;
      if(!filters.extensions.length)filters.extensions=types;
    }
  }
  function mark(){
    for(const key of Object.keys(sources))$('picker-'+key).setAttribute('aria-pressed',String(key===sourceKind));

  }
  function left(){
    if(!sideActive)return;
    sideActive=false;
    chosen.clear();
    anchor=-1;
    selectedRows();
  }
  function closeSource(){
    if(right.hidden)return;
    ++epoch;sourceKind='';right.hidden=true;
    app.classList.remove('picker-collection');
    mark();left();list.replaceChildren();
    q.activePane()?.viewport?.focus({preventScroll:true});
    q.repaint();
  }
  function selectedRows(){
    for(const row of list.querySelectorAll('[data-key]')){
      row.setAttribute('aria-selected',String(chosen.has(row.dataset.key)));
    }
    sync();
  }
  function selectRow(row, index, e){
    const item=items[index];
    if(!multiple || !(e.ctrlKey||e.metaKey)) chosen.clear();
    if(multiple && e.shiftKey && anchor>=0){
      const rows=[...list.querySelectorAll('[data-key]')];
      const start=rows.findIndex(r=>r.dataset.key===items[anchor]?.path), end=rows.indexOf(row);
      for(const el of rows.slice(Math.min(start,end),Math.max(start,end)+1))chosen.set(el.dataset.key,el.item);
    }else{
      anchor=index;
      if(chosen.has(item.path))chosen.delete(item.path);else chosen.set(item.path,item);
    }
    sideActive=true;row.focus();selectedRows();
  }
  function renderSource(){
    left();
    const term=find.value.trim().toLowerCase();
    const fragment=document.createDocumentFragment();
    let visible=0;
    items.forEach((item,index)=>{
      if(term&&!item.path.toLowerCase().includes(term))return;
      ++visible;
      const row=make('button','picker-row');
      row.type='button';row.title=row.dataset.key=item.path;row.item=item;
      row.setAttribute('role','option');
      row.append(q.fileIcon(item));
      const text=make('span');
      const parent=q.parentOf(item.path)||item.path;
      const place=make('span','picker-location');
      const tail=parent.endsWith(q.basename(parent))?q.basename(parent):parent;
      place.append(make('bdi','',parent.slice(0,-tail.length)),make('bdi','',tail));
      text.append(make('bdi','',item.name),place);
      row.append(text);
      row.addEventListener('click',e=>selectRow(row,index,e));
      row.addEventListener('dblclick',()=>go(item));
      row.addEventListener('keydown',e=>{
        if(e.isComposing)return;
        if(e.key===' ' && !item.isDir){
          e.preventDefault();
          if(!e.repeat)window.QingyuPreview.show(item,{nested:true,edit:false});
        }else if(e.key==='Enter'){
          e.preventDefault();if(!e.repeat)go(item);
        }else if(['ArrowUp','ArrowDown'].includes(e.key)){
          const next=e.key==='ArrowUp'?row.previousElementSibling:row.nextElementSibling;
          e.preventDefault();
          if(next)next.click();
          else if(e.key==='ArrowUp')find.focus();
        }
      });
      fragment.append(row);
    });
    if(!visible)fragment.append(make('p','picker-none',t('没有符合条件的项目','No matching items')));
    list.replaceChildren(fragment);
    list.setAttribute('role','listbox');list.setAttribute('aria-multiselectable',String(!!multiple));
    note.textContent=quantity(visible)+' · '+(multiple?t('按住 Ctrl 可多选','Hold Ctrl to select several items'):t('双击打开，空格预览','Double-click to open, Space to preview'));
    q.scheduleIcons();
  }
  find.addEventListener('input',renderSource);
  find.addEventListener('keydown',event=>{
    if(event.isComposing||event.key!=='ArrowDown')return;
    const first=list.querySelector('.picker-row');
    if(first){event.preventDefault();first.click();}
  });
  async function chooseSource(kind){
    if(kind==='default')return;
    if(kind==='search'){closeSource();return q.showSearch();}
    if(kind==='downloads'){
      closeSource();
      const path=q.state.locations.find(p=>p.kind==='downloads')?.path;
      if(path && await q.navigate(path)){
        const pane=q.activePane();
        if(pane.sort!=='modified'||!pane.descending) {
          pane.sort='modified';pane.descending=true;await q.refresh(pane);
        }
      }
      return;
    }
    if(sourceKind===kind){closeSource();return;}
    if(!sources[kind])return;
    if(q.searchOpen())q.closeSearch();
    if(q.otherPane()) q.toggleSplit();
    const turn=++epoch;
    sourceKind=kind;left();mark();
    app.classList.add('picker-collection');
    heading.textContent=sources[kind][0];right.hidden=false;
    list.replaceChildren();note.textContent='';find.value='';items=[];
    find.focus();window.QingyuPreview.pausePlayback();
    try {
      const shelf=kind==='shelf'?await q.rpc('shelf',{action:'check'}):null;
      const data=kind==='tabs'?(await q.rpc('picker_tabs')).map(path=>({path,isDir:true})):
        kind==='favorites'?q.state.favorites.map(i=>({...i,isDir:true})):
        kind==='recent'?(await q.rpc('recent',{action:'list'})).items:
        shelf.items.filter(i=>!i.issue);
      if(turn!==epoch)return;
      shelfRevision=shelf?.revision||0;
      items=data.map(i=>({...i,name:q.basename(i.path)})).filter(matches);
      renderSource();
    }catch(e){if(turn===epoch)note.textContent=e.message;}
  }
  function key(event,cmd){
    const target=event.target;
    if(returnToDialog && event.ctrlKey && !event.altKey && event.key.toLowerCase()==='c'){
      const range=window.getSelection();
      if(range&&!range.isCollapsed&&$('pickerTarget').contains(range.anchorNode))return true;
    }
    if(returnToDialog && !q.searchOpen() && event.altKey && !event.ctrlKey && !event.shiftKey &&
       !event.metaKey && event.key.toLowerCase()==='n'){
      event.preventDefault();
      entry.focus();entry.select();
      return true;
    }
    if(event.key==='Escape'&&!q.searchOpen()&&!target.closest('#filter,#address,.preview-panel')){
      event.preventDefault();if(!event.repeat)right.hidden?cancel.click():closeSource();return true;
    }
    if(target.closest('.picker-bar,.picker-right') && cmd!=='search')return true;
    if(cmd==='search')closeSource();
    if(cmd==='shelf'){event.preventDefault();chooseSource('shelf');return true;}
    if(cmd==='open'&&q.searchOpen()&&!target.matches('input,select,button')){event.preventDefault();fromSearch();return true;}
    if(cmd==='open'&&target.closest('.viewport')&&q.selection().length>1){
      event.preventDefault();choose();return true;
    }
    if(['settings','shortcuts','rename','cut','paste','recycle','archive','undo','redo','newWindow','operations','terminal','monitor','lan','shelfAdd','pin'].includes(cmd)){
      if(!target.matches('input,textarea,[contenteditable]'))event.preventDefault();
      return true;
    }
    if(cmd==='split'||cmd==='preview')closeSource();
    return false;
  }
  function start(){
    message();sync();
    document.addEventListener('pointerdown',e=>{
      if(e.target.closest('.workspace,.navigation-bar,.tab-bar,.place-row,.preview-panel,.quick-place[data-path]')) left();
    },true);
    document.addEventListener('click',e=>{
      const quick=e.target.closest('.quick-place')?.dataset.kind;
      if(['shelf','recent'].includes(quick)||e.target.closest('#shelfSearchButton')){
        e.preventDefault();e.stopImmediatePropagation();chooseSource(quick||'shelf');
      }
      if(e.target.closest('[data-action=split],[data-action=preview],[data-action=search]'))closeSource();
    },true);
    document.addEventListener('focusin',e=>{if(e.target.closest('.viewport'))left();});
    q.activePane()?.loadTask?.then(()=>{
      sync();
      if(source!=='default') chooseSource(source);
      else if(saving) {entry.focus();entry.select();}
    });
  }
  return {title,multiple,open,sync,key,start,searchUpdated,fromSearch,constrain,matches};
};
