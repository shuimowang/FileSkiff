// Shared presentation for the selection, file properties and inline reader.
// A properties-only item never schedules a content decoder.
(() => {
  'use strict';
  const q = window.Qingyu;
  const {t,locale} = window.FileSkiffI18n;
  const shapes = {
    close:'M6 6l12 12M6 18 18 6', expand:'M4 10V4h6M14 4h6v6M4 14v6h6M20 14v6h-6',
    open:'M13 4h7v7M20 4 10 14M10 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5',
    link:'M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7.1-7.1L11.7 5M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7.1 7.1l1.7-1.6',
    info:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM12 11v5M12 7.5v.4',
    file:'M6 3H14l5 5v13H5V3ZM14 3v6h5M9 13h6M9 16h4',
    size:'M3 6h18v12H3ZM7 14h.2m3.8 0h6',
    calendar:'M4 5h16v15H4ZM8 3v4m8-4v4M4 10h16M8 14h3v2H8Z',
    clock:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM12 7v5l3 2',
    folder:'M3 7V5a1 1 0 0 1 1-1h6l2 3h8a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1ZM3 9h18',
    down:'m6 9 6 6 6-6', check:'m4 12 5 5L20 6',
    focus:'M3 10V5a2 2 0 0 1 2-2h5m4 0h5a2 2 0 0 1 2 2v5m0 4v5a2 2 0 0 1-2 2h-5m-4 0H5a2 2 0 0 1-2-2v-5M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0Z',
    layers:'m12 3 10 5-10 5L2 8Zm-10 9 10 5 10-5M2 16l10 5 10-5'
  };
  const node=(tag,cls,text)=>{
    const n=document.createElement(tag);
    if(cls)n.className=cls;
    if(text!=null)n.textContent=text;
    return n;
  };
  function icon(id) {
    const ns='http://www.w3.org/2000/svg';
    const svg=document.createElementNS(ns,'svg'),path=document.createElementNS(ns,'path');
    svg.setAttribute('viewBox','0 0 24 24');svg.setAttribute('aria-hidden','true');
    path.setAttribute('d',shapes[id]);svg.append(path);
    return svg;
  }
  function button(id,label,symbol,fn) {
    const b=node('button','inspect-button');
    b.type='button';b.dataset.inspect=id;b.title=label;b.setAttribute('aria-label',label);
    b.append(icon(symbol));
    b.addEventListener('click',()=>Promise.resolve().then(()=>fn(b)).catch(e=>q.toast(e.message,true)));
    return b;
  }
  const extOf=item=>String(item.extension||item.name.match(/\.([^.]+)$/)?.[1]||'').toLowerCase();
  function friendlyType(item,meta) {
    if(item.isDir)return t('文件夹','Folder');
    if(meta?.typeName)return meta.typeName;
    switch(extOf(item)){
      case 'doc': return t('Microsoft Word 97–2003 文档','Microsoft Word 97–2003 Document');
      case 'xls': return t('Microsoft Excel 97–2003 工作表','Microsoft Excel 97–2003 Worksheet');
      case 'ppt': return t('Microsoft PowerPoint 97–2003 演示文稿','Microsoft PowerPoint 97–2003 Presentation');
      case 'docx': case 'docm':return t('Microsoft Word 文档','Microsoft Word Document');
      case 'xlsx': case 'xlsm':return t('Microsoft Excel 工作表','Microsoft Excel Worksheet');
      case 'pptx': case 'pptm':return t('Microsoft PowerPoint 演示文稿','Microsoft PowerPoint Presentation');
      case 'lnk':return t('快捷方式','Shortcut');
      default:return q.typeOf(item);
    }
  }
  function art(item,large=false){
    const wrap=node('span','inspect-art'+(large?' inspect-art-large':''));
    wrap.setAttribute('aria-hidden','true');
    wrap.append(q.fileIcon(item,'inspect-shell',true,large));
    return wrap;
  }
  function stamp(n,value){
    if(!value||!Number.isFinite(value)){n.textContent='—';n.removeAttribute('title');return;}
    const date=new Date(value);
    n.textContent=new Intl.DateTimeFormat(locale(),{year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hourCycle:'h23'}).format(date);
    n.title=date.toLocaleString(locale());
  }
  function size(n,value) {
    n.textContent=q.formatSize(value);
    if(Number.isFinite(value))n.title=new Intl.NumberFormat(locale()).format(value)+' B';
  }
  function copy(paths) {
    return button('copy',t('复制路径','Copy path'),'link',async b=>{
      await q.rpc('copy_text',{text:paths.join('\r\n')});
      if(!b.isConnected)return;
      b.firstElementChild.replaceWith(icon('check'));b.classList.add('done');
      q.toast(t('已复制路径','Path copied'));
      setTimeout(()=>{b.firstElementChild.replaceWith(icon('link'));b.classList.remove('done');},1300);
    });
  }
  let showReaderInfo=false;
  function details(panel,item,hasContent){
    const info=node('details','inspect-info');
    const summary=node('summary','',t('信息','Information'));
    summary.append(icon('down'));
    const grid=node('dl','inspect-grid');
    info.append(summary,grid);
    if(hasContent)info.addEventListener('toggle',()=>{
      if(info.isConnected&&panel.dataset.layout==='reader')showReaderInfo=info.open;
    });
    info.open=!hasContent||showReaderInfo;
    function field(key,label,symbol) {
      const row=node('div','inspect-field');
      row.dataset.field=key;
      const dt=node('dt');dt.append(icon(symbol),node('span','',label));
      const dd=node('dd');
      row.append(dt,dd);grid.append(row);
      return dd;
    }
    const type=field('type',t('类型','Type'),'file');
    const bytes=item.isDir?null:field('size',t('大小','Size'),'size');
    const created=field('created',t('创建日期','Created'),'calendar');
    const modified=field('modified',t('修改日期','Modified'),'clock');
    const folder=q.parentOf(item.path);
    if(folder){
      const location=field('location',t('所在位置','Location'),'folder');
      const path=node('span','inspect-path',folder);
      path.title=folder;path.dir='ltr';
      const reveal=button('locate',t('打开所在位置','Open file location'),'focus',()=>q.locateSearchItem({...item,reveal:true},true));
      location.append(path,reveal);
      location.className='inspect-location';
    }
    function fill(data){
      type.textContent=friendlyType(item,data);
      if(bytes)size(bytes,data?.size??item.size);
      stamp(created,data?.created);stamp(modified,data?.modified??item.modified??item.modifiedUnixMs);
    }
    fill();
    // Only fetch properties for a settled, visible selection. The item's
    // list entry already has the essential fields, even on unavailable drives.
    let pending=false,loaded=false;
    function refresh(){
      if(pending||loaded||!info.open)return;
      pending=true;
      setTimeout(async()=>{
        try{
          if(!info.isConnected||panel.hidden||!info.open)return;
          const data=await q.rpc('preview_meta',{path:item.path,isDir:!!item.isDir,slot:'preview-properties'});
          if(!info.isConnected||!data||data.isDir!==!!item.isDir)return;
          loaded=true;fill(data);
        }catch{/* Keep the directory entry if the file is now offline. */}
        finally{pending=false;}
      },85);
    }
    info.addEventListener('toggle',refresh);
    refresh();
    return info;
  }
  function mount(panel,items,key,canRead,close){
    const item=items.length===1?items[0]:null;
    const closeBtn=button('close',t('关闭预览','Close preview'),'close',close);
    closeBtn.classList.add('close-inline');
    closeBtn.title=window.FileSkiffShortcuts.title('preview',closeBtn.title);
    panel.scrollTop=0;
    panel.replaceChildren();
    const body=node('div','preview-content');
    body.dataset.entry=key;
    const layout=item?(canRead?'reader':'file'):items.length?'multi':'empty';
    panel.dataset.layout=layout;
    if(!item){
      const blank=node('div','inspect-blank');
      if(!items.length){
        blank.append(icon('file'),node('p','',t('选择一个项目以预览。','Select an item to preview.')));
      }else{
        const stack=node('div','inspect-stack');
        for(const v of items.slice(0,3))stack.append(art(v,true));
        const title=node('strong','',t('已选 {n} 项','{n} selected',{n:items.length}));
        const files=items.filter(x=>!x.isDir);
        const folders=items.length-files.length;
        const counts=[files.length===1?t('1 个文件','1 file'):files.length?t('{n} 个文件','{n} files',{n:files.length}):'',
          folders===1?t('1 个文件夹','1 folder'):folders?t('{n} 个文件夹','{n} folders',{n:folders}):''].filter(Boolean);
        if(files.length&&files.every(v=>Number.isFinite(v.size)))counts.push(q.formatSize(files.reduce((sum,v)=>sum+v.size,0)));
        const action=copy(items.map(x=>x.path));action.append(node('span','',action.title));
        blank.append(stack,title,node('p','',counts.join(' · ')),action);
        q.scheduleIcons();
      }
      panel.append(closeBtn,blank);
      return {};
    }
    const open=button('open',t('打开','Open'),'open',()=>q.open(item));
    const tools=node('div','inspect-tools');
    tools.append(open);
    if(canRead)tools.append(button('expand',t('完整预览','Quick Look'),'expand',()=>window.QingyuPreview.show(item)));
    tools.append(copy([item.path]),button('properties',t('属性','Properties'),'info',()=>q.rpc('properties',{path:item.path})));
    const headline=node('div','inspect-name');
    const name=node('h2','',item.name);name.title=item.name;name.dir='auto';
    headline.append(art(item),name,tools);
    const info=details(panel,item,canRead);
    function showIcon(message){
      panel.dataset.layout='file';info.open=true;
      tools.querySelector('[data-inspect="expand"]')?.remove();
      panel.insertBefore(closeBtn,headline);
      const cover=node('div','inspect-cover');
      cover.append(art(item,true));
      body.replaceChildren(cover);
      if(message)body.append(node('p','inspect-note',message));
      body.classList.add('property-only');
      panel.insertBefore(body,headline);
      q.scheduleIcons();
    }
    if(canRead){
      tools.append(closeBtn);
      panel.append(headline,body,info);
      q.scheduleIcons();
    }else{
      panel.append(headline,info);
      showIcon();
    }
    return {body,showIcon};
  }
  window.FileSkiffInspector={mount};
})();
