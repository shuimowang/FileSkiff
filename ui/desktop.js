(() => {
'use strict';
const {setLanguage,t,quantity}=window.FileSkiffI18n;
const make=(tag,cls,text)=>{
  const n=document.createElement(tag);
  if(cls)n.className=cls;
  if(text)n.textContent=text;
  return n;
};
const icon=(glyph)=>make('span','glyph',String.fromCharCode(glyph));
const btn=(label,code,fn,plain=false)=>{
  const n=make('button',plain?'bare':'command');
  n.type='button';n.title=label;n.setAttribute('aria-label',label);
  if(code)n.append(icon(code));
  if(!plain)n.append(make('span','',label));
  n.addEventListener('click',fn);
  return n;
};
let seq=0, model, screens, syncing=false, dirty=false, dragging, selected=new Set(), focused, anchor;
const art={
  mark:'M4 2h4a2 2 0 0 1 2 2v6H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2Zm12 0h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2h-6V4a2 2 0 0 1 2-2ZM4 14h6v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2Zm10 0h6a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2h-4a2 2 0 0 1-2-2Z',
  group:'M3 3v13q0 2 2 2h6M3 7h8M12 4h3l1 1h5v5h-9ZM12 15h3l1 1h5v5h-9Z',
  search:'M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0Zm-2.2 5.3L21 21',
  plus:'M12 3v18M3 12h18',
  sliders:'M3 5h5m4 0h9M3 12h11m4 0h3M3 19h3m4 0h11M12 5a2 2 0 1 1-4 0 2 2 0 0 1 4 0m6 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0m-8 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0',
  more:'M5 12h.01M12 12h.01M19 12h.01',
  close:'M5 5l14 14M5 19 19 5',
  up:'M12 21V4m-7 7 7-7 7 7',
  open:'M13 4h7v7M20 4 10 14M10 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5'
};
function vector(name){
  const ns='http://www.w3.org/2000/svg',svg=document.createElementNS(ns,'svg'),p=document.createElementNS(ns,'path');
  svg.setAttribute('viewBox','0 0 24 24');
  svg.setAttribute('aria-hidden','true');
  p.setAttribute('d',art[name]);
  p.setAttribute('stroke',name==='mark'?'none':'currentColor');
  p.setAttribute('stroke-linecap','round');p.setAttribute('stroke-linejoin','round');
  p.setAttribute('stroke-width',name==='more'?3.4:name==='plus'?2.6:2);
  p.setAttribute('fill',name==='mark'?'currentColor':'none');
  svg.append(p);return svg;
}
function tool(name,caption,fn,cls){
  const b=btn(caption,0,fn,true);
  b.classList.add(cls);b.append(vector(name));return b;
}
function markDirty(win){
  if(!win)return;
  win.stale=true;win.hotRects=null;
  schedulePaint();
}
const waiters=new Map();
function rpc(op,args={}){
  return new Promise((resolve,reject)=>{
    const id_=++seq;
    waiters.set(id_,{resolve,reject});
    window.ipc.postMessage(JSON.stringify({...args,id_,op}));
  });
}
const wall=make('div','wall'),surface=make('main','canvas');
const panels=new Map();
let board,bar,tabs,body,search,resize;
const pop=make('div','menu'),notice=make('div','toast'),edit=make('dialog','editor');
pop.hidden=notice.hidden=true;
notice.setAttribute('role','status');
document.body.append(wall,surface,pop,notice,edit);
let timeout;
function say(text,error=false){
  clearTimeout(timeout);notice.textContent=text;notice.classList.toggle('bad',error);
  notice.hidden=!text;timeout=setTimeout(()=>notice.hidden=true,error?5400:2300);
}
const fail=error=>say(error?.message||String(error),true);
const base=p=>p?.replace(/[\\/]+$/,'').split(/[\\/]/).at(-1)||p;
const windowList=()=>Array.isArray(model?.layout.windows)?model.layout.windows.filter(w=>w && typeof w.id==='string' && Array.isArray(w.ids)):[];
const layout=()=>!board?.spec?model.layout:{...model.layout,...board.spec};
const home=()=>model.groups.find(g=>g.id==='desktop');
const groups=()=>(board?.spec?.ids||[]).map(groupOf).filter(Boolean);
const current=()=>groups().find(g=>g.id===layout().selectedGroupId)||groups()[0]||home();
const groupOf=id=>model.groups.find(g=>g.id===id);
let writing=Promise.resolve();
const tabChanges=new Map();
const queued=(fn)=>{const job=writing.then(fn);writing=job.catch(()=>{});return job;};
const request=(action,args={})=>rpc('data',{action,...args});
function adopt(result){
  if(model && model.hidden!==result.hidden && document.body.classList.contains('hidden')!==result.hidden)
    clearDesktopInteraction();
  model=result;
  for(const win of windowList()){
    const latest=tabChanges.get(win.id);
    if(latest&&win.ids.includes(latest.id))win.selectedGroupId=latest.id;
  }
  panelHover(null);
  const ids=new Set([binId,...model.groups.flatMap(g=>g.items.map(i=>i.id))]);
  selected=new Set([...selected].filter(id=>ids.has(id)));
  render();
}
function mutate(action,args={}){
  return queued(async()=>{
    const result=await request(action,{...args,revision:model.revision});
    adopt(result);
    return result;
  }).catch(err=>{fail(err);refresh();throw err;});
}
const saveWindows=(windows,hidden=model.hidden)=>mutate('save',{layout:{windows},hidden});
function patch(values) {
  const target=board?.spec;
  if(target){
    const local={};
    for (const key of ['board','opacity','title','view','windowLocked','itemOrderLocked','density','selectedGroupId','ids']){
      if(Object.hasOwn(values,key)){local[key]=values[key];delete values[key];}
    }
    if(Object.keys(local).length)values.windows=windowList().map(w=>w.id===target.id?{...w,...local}:w);
  }
  return mutate('save',{layout:values}).catch(()=>{});
}
let delayed, reloading=false;
function refresh(){
  dirty=true;clearTimeout(delayed);
  delayed=setTimeout(async()=>{
    if(!model||edit.open||dragging||incomingDrop||!pop.hidden||syncing||reloading)return;
    reloading=true;dirty=false;
    try{await queued(async()=>{
      const fresh=await request('list');
      if(edit.open||dragging||incomingDrop||!pop.hidden){dirty=true;return;}
      if(JSON.stringify(model.groups)!==JSON.stringify(fresh.groups)||fresh.revision!==model.revision)adopt(fresh);
    });}catch(e){fail(e);}finally{reloading=false;if(dirty)refresh();}
  },110);
}
function dismiss(){
  pop.hidden=true;pop.replaceChildren();if(dirty)refresh();
}
function toggleFromBlank(){
  if(model?.layout?.hideOnDoubleClick!==false)toggle();
}
function clearDesktopInteraction(){
  selected.clear();panelHover(null);
  for(const n of panels.values()){
    n.parts.search.value='';n.parts.bar.querySelector('.find')?.classList.remove('showing');n.classList.remove('searching');
    n.partsArt=null;
  }
}
async function toggle(){
  if(!model||edit.open||dragging)return;
  dismiss();
  const hidden=!model.hidden;
  clearDesktopInteraction();
  document.body.classList.toggle('hidden',hidden);
  paintDesktop();
  try{await mutate('save',{hidden});}catch{document.body.classList.toggle('hidden',model.hidden);paintDesktop();}
}
function setRect(n,r){Object.assign(n.style,{left:r.x+'px',top:r.y+'px',width:r.w+'px',height:r.h+'px'});}
function monitors(){
  if(!screens?.monitors?.length)return [{x:0,y:0,w:innerWidth,h:innerHeight,primary:true}];
  const x=innerWidth/screens.width,y=innerHeight/screens.height;
  return screens.monitors.map(m=>({x:m.work.x*x,y:m.work.y*y,w:m.work.width*x,h:m.work.height*y,primary:m.primary}));
}
function primary(){const all=monitors();return all.find(m=>m.primary)||all[0];}
let lastArea='';
function clip(){
  if(!screens)return;
  const rows=[];
  const scale=devicePixelRatio||1;
  const visible=!document.body.classList.contains('hidden');
  const inputs=visible?(glassFallback?[...panels.values()]:document.querySelectorAll('.board .find.showing')):[];
  for (const node of [...inputs,pop,notice,edit,tip,...document.querySelectorAll('.ghost')]){
    if(node.hidden || (node===notice&&!visible) || !node.getClientRects().length)continue;
    const b=node.getBoundingClientRect();
    const radius=parseFloat(getComputedStyle(node).borderTopLeftRadius)||0;
    rows.push([Math.floor(b.left*scale),Math.floor(b.top*scale),Math.ceil(b.right*scale),Math.ceil(b.bottom*scale),Math.round(2*radius*scale)]);
  }
  const area=JSON.stringify(rows);
  if(lastArea===area)return;
  lastArea=area;
  window.ipc.postMessage(JSON.stringify({id_:++seq,op:'clip',rects:rows}));
}
const observe=new MutationObserver(clip);
observe.observe(document.body,{subtree:true,childList:true,attributes:true,attributeFilter:['hidden','open','style','class']});
const cap=(x,a,b)=>Math.min(Math.max(a,b),Math.max(a,x));
const ratio=(n,def)=>Number.isFinite(n)?cap(n,0,1):def;
function frame(){
  if(!board)return;
  const all=monitors(),spec=layout().board||{};
  const m=all[spec.screen]||primary();
  const w=cap(m.w*ratio(spec.w,.5),Math.min(390,m.w-18),m.w-18);
  const h=cap(m.h*ratio(spec.h,.5),Math.min(210,m.h-18),m.h-18);
  const x=cap(m.w*ratio(spec.x,1)-(!Number.isFinite(spec.x)?w+22:0),8,m.w-w-8);
  const y=cap(m.h*ratio(spec.y,.04),8,m.h-h-8);
  setRect(board,{x:m.x+x,y:m.y+y,w,h});
}
// Keep *decoded* Shell images. Reconstructing an <img> from a cached
// URL used to leave an entire frame of paper glyphs on fast tab switches.
const cache=new Map(),requests=new Map(),warming=new Map(),inFlight=new Map();
const MAX_DECODED=20*1024*1024;
let decodedBytes=0,activeLoads=0,preloading=false,warmTimer=0,iconSerial=0;
const stampFor=item=>[+!!item.isDir,item.modified??'',item.size??'',item.attributes??''].join(':');
const visibleIcons=new IntersectionObserver(entries=>{
  for(const {target:face,isIntersecting} of entries){
    if(!face.isConnected||!isIntersecting)continue;
    visibleIcons.unobserve(face);
    ensureIcon(face);
  }
  resolveIcons();
},{rootMargin:'75px'});
function releaseIcons(root){
  // A cached image must not keep a detached tile or an obsolete board alive.
  for(const node of root.querySelectorAll('.face')){
    visibleIcons.unobserve(node);
    node.job?.faces.delete(node);
    if(node.iconImage?.parentNode===node)node.iconImage.remove();
    node.iconImage=null;node.job=null;
  }
}
function attachIcon(face,entry){
  if(face.iconImage===entry.image)return;
  const image=entry.image;
  // Identical paths may occur in more than one mapped window. Native glass
  // always paints from the shared decoded source, even for a second DOM view.
  face.iconImage=image;
  face.iconSerial=entry.serial;
  face.replaceChildren(image.parentNode?image.cloneNode(false):image);
  if(face.isConnected){
    if(face.closest('.free'))schedulePaint();else markDirty(face.closest('.board'));
  }
}
async function decodeIcon(url){
  if(typeof url!=='string'||!url.startsWith('data:image/'))return null;
  const image=make('img');image.draggable=false;image.alt='';
  try{
    image.src=url;
    await image.decode();
    return image.naturalWidth&&image.naturalHeight?image:null;
  }catch{return null;}
}
// Recycle Bin artwork has an independent lifetime and changes on empty/fill.
function imageIcon(face,url){
  const ticket=face.loadingUrl=url;
  decodeIcon(url).then(image=>{
    if(image&&face.isConnected&&ticket===face.loadingUrl)attachIcon(face,{image,serial:++iconSerial});
  });
}
function remember(job,image){
  const bytes=image.naturalWidth*image.naturalHeight*4+image.src.length*2;
  const entry={image,bytes,serial:++iconSerial,stamp:job.stamp,epoch:job.epoch};
  const prev=cache.get(job.path);
  if(prev){decodedBytes-=prev.bytes;cache.delete(job.path);}
  cache.set(job.path,entry);decodedBytes+=bytes;
  while(cache.size>512||decodedBytes>MAX_DECODED){
    const key=cache.keys().next().value;
    decodedBytes-=cache.get(key).bytes;
    cache.delete(key);
  }
  return entry;
}
function useDecoded(face){
  const hit=cache.get(face.path);
  if(!hit||hit.stamp!==face.stamp)return false;
  cache.delete(face.path);cache.set(face.path,hit);
  // F5 revalidates without first blanking a known-good picture.
  attachIcon(face,hit);
  return hit.epoch===generation;
}
function enqueueIcon(item,face=null,retry=0){
  const path=item.path,stamp=face?.stamp??stampFor(item);
  if(!path)return;
  const existing=requests.get(path)||warming.get(path)||inFlight.get(path);
  if(existing&&existing.stamp===stamp&&existing.epoch===generation){
    if(face){
      existing.faces.add(face);face.job=existing;
      if(warming.delete(path))requests.set(path,existing);
      if(existing.background)existing.promoted=true;
    }
    return;
  }
  if(!face&&existing)return;
  // Superseded replies must not paint a retargeted shortcut or undo F5.
  if(existing)existing.obsolete=true;
  requests.delete(path);warming.delete(path);
  const job={path,stamp,isDir:!!item.isDir,epoch:generation,faces:new Set(),retry};
  if(face){job.faces.add(face);face.job=job;requests.set(path,job);}
  else warming.set(path,job);
}
function ensureIcon(face){
  if(!face.path||useDecoded(face))return;
  enqueueIcon(face,face);
}
async function fillIcons(jobs,background){
  let data;
  try{
    const entries=jobs.map(j=>({path:j.path,isDir:j.isDir,exact:true,iconStamp:j.stamp+':'+j.epoch}));
    data=await rpc('icons',{entries,tile:true,preload:background});
  }catch{}
  await Promise.all(jobs.map(async job=>{
    const image=await decodeIcon(data?.[job.path]);
    if(inFlight.get(job.path)!==job)return;
    inFlight.delete(job.path);
    if(job.obsolete||job.epoch!==generation)return;
    const entry=image&&remember(job,image);
    for(const n of job.faces){
      if(!n.isConnected||n.job!==job||n.stamp!==job.stamp)continue;
      n.job=null;
      if(entry)attachIcon(n,entry);
      else if(job.retry===0){
        // A speculative fetch may have skipped a drive. Retry only if the
        // actual tile is now visible; never cache a failed extraction.
        setTimeout(()=>{
          if(n.isConnected&&!n.job&&!useDecoded(n)){enqueueIcon(n,n,1);resolveIcons();}
        },job.promoted?0:450);
      }
    }
  }));
}
function resolveIcons(){
  // Leave one worker available for foreground changes while warming a tab.
  while(activeLoads<2){
    const background=!requests.size;
    if(background&&(preloading||!warming.size||model?.hidden))return;
    const queue=background?warming:requests,batch=[];
    for(const [key,job] of queue){
      queue.delete(key);
      if(job.obsolete||job.epoch!==generation||(!background&&!job.faces.size))continue;
      const hit=cache.get(key);
      if(background&&hit?.stamp===job.stamp&&hit.epoch===generation)continue;
      inFlight.set(key,job);job.background=background;batch.push(job);
      if(batch.length===(background?10:24))break;
    }
    if(!batch.length)continue;
    activeLoads++;if(background)preloading=true;
    fillIcons(batch,background).finally(()=>{
      activeLoads--;if(background)preloading=false;
      resolveIcons();
    });
  }
}
function localCandidate(item){
  return !!item.path&&/^[a-z]:[\\/]/i.test(item.path)&&!(item.attributes&0x441400);
}
// Prime just the first screenful of a board and its neighbours before exposing
// the first interactive frame. Never block on a slow provider beyond budget.
async function primeBoards(state){
  if(state.hidden||!state.layout?.windows?.length)return;
  const groupsById=new Map(state.groups.map(group=>[group.id,group]));
  const seen=new Set(),tabs=[];
  for(const step of [0,1,-1])for(const win of state.layout.windows){
    if(!win?.ids?.length)continue;
    const ids=win.ids,at=Math.max(0,ids.indexOf(win.selectedGroupId));
    const id=ids[(at+step+ids.length)%ids.length];
    if(!seen.has(id)){tabs.push(groupsById.get(id));seen.add(id);}
  }
  let budget=64;
  const packs=[];
  for(const tab of tabs){
    const batch=[];
    for(const item of (tab?.items||[]).slice(0,24)){
      if(!budget)break;
      if(!localCandidate(item)||warming.has(item.path))continue;
      enqueueIcon(item);
      batch.push(warming.get(item.path));budget--;
    }
    if(batch.length)packs.push(batch);
    if(!budget)break;
  }
  if(!warming.size)return;
  warming.clear();
  for(const job of packs.flat()){inFlight.set(job.path,job);job.background=true;}
  async function lane(){
    activeLoads++;
    try{
      while(packs.length){
        const batch=packs.shift().filter(j=>{
          if(j.obsolete&&inFlight.get(j.path)===j)inFlight.delete(j.path);
          return !j.obsolete;
        });
        if(batch.length)await fillIcons(batch,true);
      }
    }finally{activeLoads--;resolveIcons();}
  }
  const work=[lane(),lane()];
  await Promise.race([Promise.allSettled(work),new Promise(done=>setTimeout(done,180))]);
}
function warmTabs(){
  clearTimeout(warmTimer);
  warmTimer=setTimeout(()=>{
    warming.clear();
    if(!model||model.hidden)return;
    let budget=72;
    for(const win of panels.values()){
      const ids=win.spec.ids,at=Math.max(0,ids.indexOf(win.spec.selectedGroupId));
      for(const i of new Set([(at+1)%ids.length,(at+ids.length-1)%ids.length])){
        if(i===at)continue;
        const group=groupOf(ids[i]);
        if(!group?.items)continue;
        for(const item of group.items.slice(0,32)){
          if(!budget)break;
          if(!localCandidate(item))continue;
          const entry=cache.get(item.path);
          if(entry?.stamp===stampFor(item)&&entry.epoch===generation)continue;
          enqueueIcon(item);budget--;
        }
      }
    }
    resolveIcons();
  },45);
}

let desktopGrid,desktopTiles=[],hovered,band,paintTimer,previousFrame=new Set(),paintRetries=0;
let generation=0,desktopPage=0;
let binIcon=null,binCount=null,binGeneration=0,readingBin=false;
async function binStatus(){
  if(readingBin)return;
  readingBin=true;
  try{
    const status=await rpc('binStatus');
    const next=status?.image||null;
    if(binCount===status?.count&&next===binIcon)return;
    binCount=status?.count;binIcon=next;binGeneration++;
    const tile=desktopTiles.find(isBin);
    if(tile){
      tile.title=binTitle();
      if(binIcon)imageIcon(tile.querySelector('.face'),binIcon);
      schedulePaint();
    }
  }catch{}finally{readingBin=false;}
}
const binTitle=()=>t('回收站','Recycle Bin')+(Number.isFinite(binCount)?' · '+quantity(binCount):'');
const openBin=()=>rpc('openBin').catch(fail);
let looking=false;
async function quickLook(){
  if(looking||dragging||edit.open||model.hidden||!pop.hidden)return;
  const choices=selection().filter(n=>n.item.path);
  const src=choices.includes(focused)?focused:choices[0];
  if(!src)return;
  const neighbors=choices.length>1?choices:[...src.parentElement.querySelectorAll(':scope > .tile')].filter(n=>n.item.path);
  const index=neighbors.indexOf(src),start=Math.max(0,Math.min(index-250,neighbors.length-512));
  const items=neighbors.slice(start,start+512).map(n=>{
    const {name,path,isDir,extension,size,modified}=n.item;
    return {name,path,isDir,extension,size,modified};
  });
  looking=true;panelHover(null);
  try{
    await rpc('preview',{index:index-start,items});
    if(!screens&&src.isConnected)src.focus({preventScroll:true});
  }catch(e){fail(e);}finally{looking=false;}
}
function pageDesktop(delta){
  if(model.hidden||!desktopGrid||desktopGrid.pages===1)return;
  selected.clear();focused=anchor=null;
  desktopPage=cap(desktopGrid.page+delta,0,desktopGrid.pages-1);
  drawDesktop();
}
function refreshIcons(){
  generation++;requests.clear();warming.clear();render();refresh();binStatus();
}
function drawDesktop(){
  for(const n of desktopTiles){releaseIcons(n);n.remove();}
  desktopTiles=[];hovered=null;
  const g=home();
  if(!g||model.hidden){paintDesktop();return;}
  const bin={id:binId,kind:'bin',name:t('回收站','Recycle Bin'),title:t('回收站','Recycle Bin')};
  desktopGrid=DesktopIcons.grid(monitors(),[...g.items,bin],model.layout.spots||{},model.layout.desktopSize,desktopPage);
  desktopPage=desktopGrid.page;
  const frag=document.createDocumentFragment();
  surface.style.setProperty('--size',desktopGrid.icon+'px');
  for(const item of desktopGrid.items){
    const p=desktopGrid.placed.get(item.id);
    if(!p)continue;
    const tile=createTile(item,g,true);
    tile.cell=desktopGrid.rect(p);
    setRect(tile,tile.cell);
    desktopTiles.push(tile);frag.append(tile);
    if(focused?.item?.id===item.id)focused=tile;
    if(anchor?.item?.id===item.id)anchor=tile;
  }
  surface.prepend(frag);
  resolveIcons();
  paintDesktop();
}
function schedulePaint(){
  if(screens&&!paintTimer)paintTimer=setTimeout(paintDesktop,16);
}
function paintDesktop(){
  clearTimeout(paintTimer);paintTimer=0;
  if(!screens)return;
  const tiles=[],scale=devicePixelRatio||1;
  const hidden=document.body.classList.contains('hidden');
  for(const n of hidden?[]:desktopTiles){
    const {x:left,y:top,w:width,h:height}=n.cell;
    const rect={left,top,width,height};
    const hot=n===hovered||n.classList.contains('drop-target'),on=selected.has(n.item.id)||n.classList.contains('drop-target');
    const face=n.querySelector('.face');
    const img=face?.iconImage||n.querySelector('img');
    const image=img?.naturalWidth?img:null;
    const id=[n.item.id,isBin(n)?binGeneration:n.item.modified,generation,face?.iconSerial,scale,desktopGrid.icon,+hot,+on,+!!image,+n.classList.contains("drop-target")].join(':');
    const tile={id,x:Math.round(rect.left*scale),y:Math.round(rect.top*scale),icon:!!image};
    if(!previousFrame.has(id))tile.url=DesktopIcons.raster(n,scale,rect,desktopGrid.icon,hot,on,image);
    tiles.push(tile);
  }
  if(!hidden&&!glassFallback){
    const baseCount=tiles.length;
    try{appendBoards(tiles,scale);}catch{tiles.length=baseCount;glassFallback=true;clip();}
  }
  if((hidden||!panels.size)&&buffer.width!==1){buffer.width=slice.width=1;buffer.height=slice.height=1;}
  previousFrame=new Set(tiles.map(t=>t.id));
  const box=band?.map(x=>Math.round(x*scale));
  const boardStats={items:0,resolved:0};
  if(!hidden&&!glassFallback)for(const panel of panels.values()){
    boardStats.items+=panel.artCount||0;boardStats.resolved+=panel.artLoaded||0;
  }
  window.ipc.postMessage(JSON.stringify({id_:++seq,op:'paint',tiles,band:box,boardStats}));
}
function hover(n){
  if(n===hovered)return;
  hovered=n;schedulePaint();
}
// Use the transparent Windows layer for the window art. Keep live inputs,
// dialogs and menus in WebView2. During moves send only the new coordinates.
let glassSeq=0,glassHover=null,glassFallback=false;
const buffer=document.createElement('canvas'),slice=document.createElement('canvas');
function appendBoards(tiles,scale){
  for(const host of [...panels.values()].sort((a,b)=>Number(a.style.zIndex)-Number(b.style.zIndex))){
    const r=host.getBoundingClientRect();
    const x=Math.round(r.x*scale),y=Math.round(r.y*scale);
    const size=[r.width,r.height,scale].join(':');
    if(host.stale||host.glassSize!==size||!host.partsArt||host.hotRects){
      const page=DesktopGlass.render(host,{scale,hover:glassHover,focus:focused,canvas:buffer});
      if(host.stale){
        host.artCount=host.parts.body.querySelectorAll('.tile').length;
        host.artLoaded=[...host.parts.body.querySelectorAll('.face')].filter(n=>n.iconImage?.naturalWidth).length;
      }
      const next=[];
      const step=512;
      for(let top=0;top<page.height;top+=step)for(let left=0;left<page.width;left+=step){
        const width=Math.min(step,page.width-left),height=Math.min(step,page.height-top);
        const prev=host.partsArt?.[next.length];
        if(prev&&host.glassSize===size&&!host.stale&&host.hotRects&&
          !host.hotRects.some(b=>b.l<left+width&&b.t<top+height&&b.r>left&&b.b>top)){
          next.push(prev);continue;
        }
        if(slice.width!==width)slice.width=width;
        if(slice.height!==height)slice.height=height;
        const ctx=slice.getContext('2d');
        ctx.clearRect(0,0,width,height);
        ctx.drawImage(page,left,top,width,height,0,0,width,height);
        const url=slice.toDataURL('image/png');
        if(url==='data:,')throw Error('Invalid canvas');
        next.push({id:prev?.url===url?prev.id:'glass:'+(++glassSeq),url,left,top});
      }
      host.partsArt=next;host.glassSize=size;host.stale=false;host.hotRects=null;
    }
    for(const part of host.partsArt){
      const item={id:part.id,x:x+part.left,y:y+part.top};
      if(!previousFrame.has(item.id))item.url=part.url;
      tiles.push(item);
    }
  }
}
function redrawHover(element){
  const host=element?.closest('.board');
  if(!host?.isConnected||host.stale||!screens)return;
  const rect=element.getBoundingClientRect(),base=host.getBoundingClientRect(),scale=devicePixelRatio;
  const list=host.hotRects??=[];
  list.push({l:(rect.x-base.x-3)*scale,t:(rect.y-base.y-3)*scale,
    r:(rect.right-base.x+3)*scale,b:(rect.bottom-base.y+3)*scale});
  schedulePaint();
}
function panelHover(node){
  const next=(dragging||incomingDrop)?null:node?.closest('.bare,.tile,[data-tab],.resize')||null;
  if(next===glassHover)return;
  clearTimeout(tipTimer);tip.hidden=true;
  redrawHover(glassHover);
  glassHover=next;
  redrawHover(next);
  if(next?.title&&!dragging&&pop.hidden&&!edit.open)tipTimer=setTimeout(()=>{
    if(next!==glassHover||!next.isConnected||dragging||!pop.hidden||edit.open)return;
    const r=next.getBoundingClientRect();
    tip.textContent=next.title;tip.hidden=false;
    tip.style.left=cap(r.x,4,innerWidth-tip.offsetWidth-6)+'px';
    tip.style.top=(r.bottom+tip.offsetHeight+12<innerHeight?r.bottom+6:r.top-tip.offsetHeight-6)+'px';
  },650);
}
const tip=make('div','board-tip');
let tipTimer;
tip.hidden=true;document.body.append(tip);
let nativePress=null;
function nativeInput(data){
  if(!model||edit.open)return;
  const {msg,flags}=data;
  if(msg===31){if(dragging?.native)end(null);nativePress=null;hover(null);panelHover(null);return;}
  if(msg===675){hover(null);panelHover(null);return;}
  const mods={ctrlKey:!!(flags&1),shiftKey:!!(flags&2),altKey:!!(flags&4),repeat:!!(flags&16)};
  if(msg===256){
    const key=({8:'Backspace',9:'Tab',13:'Enter',27:'Escape',32:' ',33:'PageUp',34:'PageDown',35:'End',36:'Home',37:'ArrowLeft',38:'ArrowUp',
      39:'ArrowRight',40:'ArrowDown',46:'Delete',93:'ContextMenu',113:'F2',116:'F5'})[data.key]||String.fromCharCode(data.key);
    keyDown({...mods,key,preventDefault(){},target:focused?.isConnected?focused:surface});
    return;
  }
  const x=data.x/devicePixelRatio,y=data.y/devicePixelRatio;
  const hit=!model.hidden?document.elementFromPoint(x,y):null;
  const host=hit?.closest('.board');
  const tile=host?hit.closest('.tile'):!model.hidden&&desktopTiles.find(n=>{
    const r=n.cell;
    return x>=r.x&&x<r.x+r.w&&y>=r.y&&y<r.y+r.h;
  });
  const target=host?hit:tile||surface;
  const event={...mods,native:true,target,clientX:x,clientY:y,pointerId:-1,button:0,isPrimary:true};
  if(msg===520){
    const tab=hit?.closest('[data-tab]');
    if(host&&tab){activate(host,true);closeTab(tab.dataset.tab);}
    return;
  }
  if(msg===522||msg===526){
    if(!host)return;
    const horizontal=msg===526||mods.shiftKey;
    const step=(msg===526?1:-1)*(data.delta||0)/120;
    if(hit.closest('.tabs'))host.parts.tabs.scrollLeft+=step*120;
    else if(horizontal)host.parts.body.scrollLeft+=step*90;
    else host.parts.body.scrollTop+=step*99;
    panelHover(null);markDirty(host);return;
  }
  if(msg===512){
    hover(host?null:tile||null);panelHover(host?hit:null);
    if(dragging?.native)move(event);
  }else if(msg===513){
    if(host){activate(host,true);if(!tile)focused=host;}
    panelHover(null);
    nativePress=host?target.closest('button'):null;
    begin(event);
  }else if(msg===514){
    const click=nativePress;nativePress=null;
    const moved=dragging?.active;
    if(dragging?.native&&!moved&&tile&&dragging.tile===tile)pick(tile,event);
    end(event);
    if(!moved&&click&&click.isConnected&&!click.disabled&&!tile&&click===hit?.closest('button'))
      click.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true,clientX:x,clientY:y,...mods}));
  }else if(msg===515){
    if(dragging)end(null);
    nativePress=null;dismiss();
    if(tile)launch(tile,event.shiftKey);else if(!host)toggleFromBlank();
  }else if(msg===517){
    panelHover(null);
    if(host){activate(host,true);focused=tile||host;}
    const tab=hit?.closest('[data-tab]');
    if(tile)itemMenu(tile,event);
    else if(tab)tabMenu(groupOf(tab.dataset.tab),event);
    else if(host)groupMenu(droppedGroup(hit),event);
    else{selected.clear();paintSelection();desktopMenu(event);}
  }
}

function createTile(item,g,floating){
  const tile=make('button','tile '+item.kind);
  tile.type='button';tile.dataset.id=item.id;tile.dataset.group=g.id;tile.item=item;tile.group=g;
  tile.setAttribute('aria-pressed',String(selected.has(item.id)));
  tile.title=[item.title,item.path].filter(Boolean).join('\n');
  const face=make('span','face');
  face.append(icon(item.isDir?0xe8b7:0xe7c3));
  if(item.id===binId){
    face.replaceChildren(icon(0xe74d));tile.title=binTitle();
    if(binIcon)imageIcon(face,binIcon);
  }
  const path=item.path;
  if(path){
    face.path=path;face.isDir=item.isDir;face.stamp=stampFor(item);
    if(!useDecoded(face)){
      if(floating)enqueueIcon(face,face);
      else visibleIcons.observe(face);
    }
  }
  const text=make('bdi','label',item.title);
  tile.append(face,text);
  if(floating)tile.classList.add('free');
  return tile;
}
function filtered(g){
  const tokens=search.value.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if(!tokens.length)return g.items;
  return g.items.filter(i=>{
    const match=(g.title+' '+i.title+' '+i.name+' '+(i.path||'')).toLocaleLowerCase();
    return tokens.every(s=>match.includes(s));
  });
}
function drawGroups(){
  const saved=body.scrollTop,term=!!search.value.trim();
  releaseIcons(body);
  const all=groups(),active=current();
  tabs.hidden=term||all.length<=1;
  const nav=document.createDocumentFragment(),sections=document.createDocumentFragment();
  for(const g of all){
    const entries=filtered(g);
    const inside=g.path!==g.root;
    const tab=btn(g.title,0,()=>chooseGroup(g.id),true);
    tab.className='command';
    tab.title=g.title+' · '+g.path;
    tab.dataset.tab=g.id;
    tab.setAttribute('aria-pressed',String(active.id===g.id));
    tab.append(vector('group'),make('span','tab-title',g.title),make('small','',String(g.items.length)));
    nav.append(tab);
    if(!term&&g.id!==active.id)continue;
    if(term&&!entries.length)continue;
    const section=make('section','group');section.dataset.section=g.id;
    if(inside||term){
      const title=make('div','section-title');
      if(inside)title.append(tool('up',t('上一级','Up'),()=>parent(g),'parent'));
      const caption=make('strong','',inside?g.title+'  /  '+base(g.path):g.title);
      caption.title=g.path;
      title.append(caption,make('small','',quantity(entries.length)),
        tool('open',t('用青屿打开此目录','Open in FileSkiff'),()=>invoke({kind:'folder',data:g.path}),'open'),
        tool('more',t('更多','More'),e=>groupMenu(g,e),'more'));
      section.append(title);
    }
    const grid=make('div','items '+(board.spec.view||g.view||'large'));
    for(const item of entries)grid.append(createTile(item,g,false));
    if(!entries.length)grid.append(make('p','empty',g.error||t('此文件夹为空','This folder is empty')));
    section.append(grid);sections.append(section);
  }
  if(!sections.childElementCount)sections.append(make('p','empty',t('没有符合条件的项目','No matching items')));
  const left=tabs.scrollLeft;
  tabs.replaceChildren(nav);body.replaceChildren(sections);
  tabs.scrollLeft=left;
  const key=term?'':active?.id+'|'+active?.path;
  if(body.scrollKey!==key){
    if(body.scrollKey)board.scrolls.set(body.scrollKey,saved);
    body.scrollKey=key;body.scrollTop=board.scrolls.get(key)||0;
    const activeTab=tabs.querySelector('[aria-pressed=true]');
    if(activeTab&&!tabs.hidden){
      if(activeTab.offsetLeft<tabs.scrollLeft)tabs.scrollLeft=activeTab.offsetLeft;
      else if(activeTab.offsetLeft+activeTab.offsetWidth>tabs.scrollLeft+tabs.clientWidth)
        tabs.scrollLeft=activeTab.offsetLeft+activeTab.offsetWidth-tabs.clientWidth+6;
    }
  }else body.scrollTop=term?0:saved;
  queueBoardIcons(board);markDirty(board);warmTabs();
}
function activate(n,raise=false){
  if(!n)return;
  if(board!==n){
    board=n;({bar,tabs,body,resize,search}=n.parts);
  }
  if(raise){
    // Keep native editor regions away from any overlapping front panel.
    if(screens)for(const other of panels.values()){
      if(other===n||!other.classList.contains('searching'))continue;
      const field=other.parts.bar.querySelector('.find');
      const r=field.getBoundingClientRect(),b=n.getBoundingClientRect();
      if(r.left<b.right&&r.right>b.left&&r.top<b.bottom&&r.bottom>b.top){
        activate(other);field.classList.remove('showing');other.classList.remove('searching');
        other.parts.bar.querySelector('.search-board').setAttribute('aria-pressed','false');
        search.value='';drawGroups();activate(n);
      }
    }
    const top=Math.max(0,...[...panels.values()].map(p=>+p.style.zIndex));
    if(!n.style.zIndex || +n.style.zIndex<top)n.style.zIndex=String(top+1);
  }
  if(raise)schedulePaint();
}
function build(id){
  const win=make('section','board');
  win.dataset.window=id;
  const bar=make('div','bar'),tabs=make('nav','tabs'),body=make('div','board-body'),resize=make('div','resize');
  const search=make('input','search');search.type='search';search.spellcheck=false;search.autocomplete='off';
  win.parts={bar,tabs,body,resize,search};win.scrolls=new Map();
  for(const el of [tabs,body])el.addEventListener('scroll',()=>{panelHover(null);markDirty(win);queueBoardIcons(win);},{passive:true});
  win.append(bar,tabs,body,resize);
  win.addEventListener('pointerdown',()=>activate(win,true),true);
  win.addEventListener('focusin',()=>activate(win,true));
  search.addEventListener('input',()=>{activate(win);selected.clear();drawGroups();});
  tabs.addEventListener('wheel',e=>{if(e.deltaY){e.preventDefault();tabs.scrollLeft+=e.deltaY;}},{passive:false});
  tabs.addEventListener('auxclick',e=>{
    const tab=e.target.closest('[data-tab]');
    if(tab&&e.button===1){e.preventDefault();activate(win,true);closeTab(tab.dataset.tab);}
  });
  panels.set(id,win);surface.append(win);activate(win,true);
  return win;
}
// A clipped native WebView may not issue IntersectionObserver events.
// Request only the grid cells within the viewport and one extra row.
function queueBoardIcons(win){
  if(!screens||!win?.isConnected||model.hidden)return;
  const view=win.parts.body.getBoundingClientRect();
  for(const grid of win.parts.body.querySelectorAll('.items')){
    const rect=grid.getBoundingClientRect();
    if(rect.bottom<view.top-100||rect.top>view.bottom+100)continue;
    const items=grid.children;
    let low=0,high=items.length;
    while(low<high){
      const mid=(low+high)>>1;
      if(items[mid].getBoundingClientRect().bottom<view.top-100)low=mid+1;
      else high=mid;
    }
    for(let i=low;i<items.length;i++){
      const node=items[i];
      if(node.getBoundingClientRect().top>view.bottom+100)break;
      const face=node.querySelector('.face');
      if(!face?.path||face.job)continue;
      visibleIcons.unobserve(face);ensureIcon(face);
    }
  }
  resolveIcons();
}
function render(){
  if(!model)return;
  const previous=board;
  const focusHost=focused?.closest('.board'),anchorHost=anchor?.closest('.board');
  function recover(host,node){
    if(!host)return node?.isConnected?node:null;
    if(!host.isConnected)return null;
    if(node?.item)return [...host.querySelectorAll('.tile')].find(t=>t.item.id===node.item.id&&t.group.id===node.group.id)||host;
    return host;
  }
  visibleIcons.disconnect();
  document.body.classList.toggle('hidden',model.hidden);
  const list=windowList();
  for(const [id,win] of panels){
    if(!list.some(s=>s.id===id)){releaseIcons(win);win.remove();panels.delete(id);}
  }
  for(const spec of list){
    const n=panels.get(spec.id)||build(spec.id);
    activate(n);
    n.spec=spec;
    const l=layout();
    n.classList.toggle('locked',!!l.windowLocked);
    n.dataset.density=l.density||'standard';
    n.style.setProperty('--opacity',cap(Number(l.opacity)||.32,.10,1));
    labels();
    frame();
    if(!model.hidden)drawGroups();else{releaseIcons(body);body.replaceChildren();}
  }
  const best=previous?.isConnected?previous:[...panels.values()].at(-1);
  if(best)activate(best);else board=search=body=bar=tabs=resize=null;
  drawDesktop();
  focused=recover(focusHost,focused);
  const prior=recover(anchorHost,anchor);
  anchor=prior?.item?prior:null;
}
function defaultWidgetTitle(spec,members){
  if(spec.kind==='weather')return spec.place?.name||t('天气','Weather');
  if(members.length===1&&members[0].title)return members[0].title;
  return t('文件夹组件','Folder widget');
}
function labels(){
  if(!board)return;
  const host=board,members=groups(),single=members.length===1;
  const custom=host.spec.title;
  const title=typeof custom==='string'&&custom.trim()?custom:defaultWidgetTitle(host.spec,members);
  host.setAttribute('aria-label',title);
  host.classList.toggle('single',single);
  const lang=document.documentElement.lang;
  if(bar.dataset.lang!==lang||!bar.childElementCount){
    bar.dataset.lang=lang;
    search.placeholder=t('搜索当前组件','Search this widget');
    search.setAttribute('aria-label',search.placeholder);
    const mark=make('span','window-mark');mark.append(vector('mark'));
    const field=make('label','find');field.append(vector('search'),search);
    const caption=make('strong','window-name');
    const find=tool('search',t('搜索','Search'),()=>toggleSearch(host),'search-board');
    const add=tool('plus',t('添加文件夹标签页','Add folder tab'),()=>editWindow(null,host.spec,null,true),'add-board');
    const settings=tool('sliders',t('布局与外观','Layout and appearance'),preferences,'settings-board');
    const more=tool('more',t('更多','More'),e=>groupMenu(current(),e),'more-board');
    const close=tool('close',t('关闭组件','Close widget'),closeBoard,'close-board');
    bar.replaceChildren(mark,caption,make('small','window-count'),field,find,add,settings,more,close);
  }
  const caption=bar.querySelector('.window-name');
  caption.textContent=title;caption.title=title;
  const count=bar.querySelector('.window-count');
  count.hidden=!single;count.textContent=single?String(members[0].items.length):'';
  const add=bar.querySelector('.add-board');
  add.disabled=members.length>=24;
  markDirty(host);
}
function toggleSearch(host,show){
  activate(host,true);
  const field=bar.querySelector('.find');
  const open=show??!field.classList.contains('showing');
  field.classList.toggle('showing',open);
  host.classList.toggle('searching',open);
  bar.querySelector('.search-board').setAttribute('aria-pressed',String(open));
  if(open){
    if(screens)clip();
    search.focus({preventScroll:true});search.select();
    if(screens)rpc('focus').catch(fail);
  }else{
    search.blur();search.value='';focused=host;anchor=null;selected.clear();paintSelection();drawGroups();
  }
  markDirty(host);
}
function closeBoard(){
  if(focused?.closest('.board')===board){selected.clear();focused=anchor=null;}
  const id=board.dataset.window;
  return saveWindows(windowList().filter(w=>w.id!==id));
}
function windowId(){
  return 'desk-'+Array.from(crypto.getRandomValues(new Uint32Array(4)),v=>v.toString(16).padStart(8,'0')).join('');
}
function freePlace(origin){
  const screens=monitors();
  let idx=screens.findIndex(m=>origin&&origin.x>=m.x&&origin.x<m.x+m.w&&origin.y>=m.y&&origin.y<m.y+m.h);
  if(idx<0)idx=0;
  const m=screens[idx],w=Math.min(860,m.w*.67),h=Math.min(420,m.h*.55);
  const x=origin?origin.x-m.x:m.w*.12,y=origin?origin.y-m.y:m.h*.14;
  return {screen:idx,x:cap(x-25,18,m.w-w-18)/m.w,y:cap(y-20,18,m.h-h-18)/m.h,w:w/m.w,h:h/m.h};
}
function editWindow(origin,existing=null,original=null,append=false){
  const title=append?t('添加文件夹标签页','Add folder tab'):original?t('编辑映射','Edit mapping'):t('映射文件夹','Map folder');
  const form=dialog(title,t('保存','Save'),async()=>{
    const folder=path.value.trim(),label=name.value.trim();
    if(!folder)throw Error(t('请选择有效的文件夹。','Choose an existing folder.'));
    const result=await mutate(original?'editGroup':'addGroup',{id:original?.id,title:label||(original?base(folder):undefined),path:folder});
    const id=original?.id||result.addedId;
    const win=existing||{id:windowId(),board:freePlace(origin),opacity:.32,view:'large'};
    const ids=append?[...win.ids,id]:original?win.ids:[id];
    const updated={...win,title:win.title===original?.title?'':win.title,ids,selectedGroupId:id};
    const rows=windowList();
    if(existing)await saveWindows(rows.map(w=>w.id===win.id?updated:w),false);
    else await saveWindows([...rows,updated],false);
    activate(panels.get(win.id),true);
    toggleSearch(board,false);
  });
  const path=form.field('path',t('文件夹路径','Folder path'),original?.root);
  form.browse(path);path.required=true;
  const name=form.field('title',t('标签名称','Tab name'),original?.title);
  name.placeholder=t('使用文件夹名称','Use folder name');
  form.note(t('文件夹内容变化时自动刷新。','Refresh automatically when the folder changes.'));
  form.open();
}
function expandChildren(g){
  const win=board;
  selected.clear();
  return mutate('mapChildren',{windowId:win.spec.id,groupId:g.id}).then(()=>{
    activate(win,true);toggleSearch(win,false);
  });
}
function closeTab(id){
  const host=board,prior=host.spec.ids,idx=prior.indexOf(id);
  if(idx<0)return;
  if(prior.length===1)return closeBoard();
  const ids=prior.filter(k=>k!==id);
  const next=current().id===id?ids[Math.min(idx,ids.length-1)]:current().id;
  selected.clear();toggleSearch(host,false);
  return patch({ids,selectedGroupId:next});
}
function reorderTab(id,neighbor,after){
  if(id===neighbor)return;
  const ids=board.spec.ids.filter(k=>k!==id);
  const pos=ids.indexOf(neighbor);
  if(pos<0)return;
  ids.splice(pos+Number(after),0,id);
  if(ids.join()!=board.spec.ids.join())return patch({ids});
}
function tabMenu(g,e){
  const ids=board.spec.ids,idx=ids.indexOf(g.id);
  menu(e,[
    [t('用青屿打开此目录','Open in FileSkiff'),0xe8b7,()=>invoke({kind:'folder',data:g.path})],
    [t('打开原生映射窗口','Open native folder board'),0xe8a9,()=>rpc('mappingTrial',{windowId:board.spec.id})],
    [t('编辑映射','Edit mapping'),0xe70f,()=>editWindow(null,board.spec,g)],
    [t('复制路径','Copy path'),0xe71b,()=>invoke({kind:'text',data:g.path})],
    null,
    idx>0&&[t('向左移动','Move left'),0xe76b,()=>reorderTab(g.id,ids[idx-1],false)],
    idx>=0&&idx<ids.length-1&&[t('向右移动','Move right'),0xe76c,()=>reorderTab(g.id,ids[idx+1],true)],
    [t('关闭标签页','Close tab'),0xe8bb,()=>closeTab(g.id)]
  ]);
}
function menu(event,rows){
  event.preventDefault?.();event.stopPropagation?.();
  pop.replaceChildren();
  for(const def of rows){
    if(def===false)continue;
    if(!def){pop.append(make('hr'));continue;}
    const [title,code,fn,checked]=def;
    const action=btn(title,checked?0xe73e:code,()=>{dismiss();Promise.resolve().then(fn).catch(fail)});
    action.setAttribute('role','menuitem');
    pop.append(action);
  }
  pop.hidden=false;
  pop.style.left=pop.style.top='0';
  const m=monitors().find(m=>event.clientX>=m.x&&event.clientX<m.x+m.w&&event.clientY>=m.y&&event.clientY<m.y+m.h)||primary();
  pop.style.maxHeight=(m.h-18)+'px';
  pop.style.left=cap(event.clientX,m.x+4,m.x+m.w-pop.offsetWidth-6)+'px';
  pop.style.top=cap(event.clientY,m.y+4,m.y+m.h-pop.offsetHeight-8)+'px';
  pop.scrollTop=0;
}
function desktopMenu(e){
  const origin={x:e.clientX,y:e.clientY};
  menu(e,[
    [t('映射文件夹','Map folder'),0xe8b7,()=>editWindow(origin)],
    [model.hidden?t('显示桌面图标','Show desktop icons'):t('隐藏桌面图标','Hide desktop icons'),model.hidden?0xe890:0xed1a,toggle],
    !model.hidden&&desktopGrid?.page>0&&[t('上一页','Previous page')+'    PgUp',0xe72b,()=>pageDesktop(-1)],
    !model.hidden&&desktopGrid?.page<desktopGrid?.pages-1&&[t('下一页','Next page')+'    PgDn',0xe72a,()=>pageDesktop(1)],
    [t('新建文件夹','New folder'),0xe8f4,()=>nameFile(null,home())],
    [t('粘贴','Paste'),0xe77f,()=>paste(home())],
    [t('打开桌面文件夹','Open Desktop folder'),0xe8b7,()=>invoke({kind:'folder',data:home().path})],
    [t('刷新','Refresh'),0xe72c,refreshIcons],
    null,
    ...[['large',t('大图标','Large icons')],['medium',t('中图标','Medium icons')],['small',t('小图标','Small icons')]]
      .map(([key,label])=>[label,0xe8a9,()=>patch({desktopSize:key}),key===(model.layout.desktopSize||'medium')]),
    [t('重置排列','Reset layout'),0xe777,()=>patch({spots:{}})],
    null,
    [t('恢复 Windows 桌面','Restore Windows desktop'),0xe7f4,()=>rpc('stop')]
  ]);
}
function groupMenu(g,e){
  if(!g)return;
  const single=groups().length===1;
  menu(e,[
    single&&g.items.some(i=>i.isDir)&&[t('子文件夹分标签显示','Show subfolders as tabs'),0xe8f1,()=>expandChildren(g)],
    [t('用青屿打开此目录','Open in FileSkiff'),0xe8b7,()=>invoke({kind:'folder',data:g.path})],
    [t('打开原生映射窗口','Open native folder board'),0xe8a9,()=>rpc('mappingTrial',{windowId:board.spec.id})],
    [t('编辑映射','Edit mapping'),0xe70f,()=>editWindow(null,board.spec,g)],
    [t('复制路径','Copy path'),0xe71b,()=>invoke({kind:'text',data:g.path})],
    [t('刷新','Refresh'),0xe72c,refreshIcons],
    null,
    [t('新建文件夹','New folder'),0xe8f4,()=>nameFile(null,g)],
    [t('粘贴','Paste'),0xe77f,()=>paste(g)],
    null,
    ...views().map(([k,label,code])=>[label,code,()=>patch({view:k}),(board.spec.view||g.view)===k]),
    null,
    [t('布局与外观','Layout and appearance'),0xe713,preferences],
    !single&&[t('关闭标签页','Close tab'),0xe8bb,()=>closeTab(g.id)],
    [t('关闭组件','Close widget'),0xe8bb,closeBoard]
  ]);
}
function itemMenu(tile,e){
  const i=tile.item;
  if(i.id===binId){
    pick(tile,{});
    menu(e,[
      [t('打开回收站','Open Recycle Bin'),0xe74d,openBin],
      [t('清空回收站','Empty Recycle Bin'),0xe74d,emptyBin],
      null,[t('刷新','Refresh'),0xe72c,binStatus]
    ]);
    return;
  }
  if(!selected.has(i.id))pick(tile,{});
  else focused=tile;
  menu(e,[
    [t('打开','Open'),0xe8a7,()=>launch(tile)],
    [t('快速预览','Quick Look'),0xe890,quickLook],
    [t('打开所在位置','Open file location'),0xe8b7,()=>invoke({kind:'locate',data:i.path})],
    null,
    [t('剪切','Cut'),0xe8c6,()=>copy(true)],
    [t('复制','Copy'),0xe8c8,()=>copy()],
    [t('复制路径','Copy path'),0xe71b,()=>invoke({kind:'text',data:selectedPaths().join('\r\n')})],
    selected.size===1&&[t('重命名','Rename'),0xe8ac,()=>nameFile(i,tile.group)],
    [t('移到回收站','Move to Recycle Bin'),0xe74d,recycle],
    null,
    [t('属性','Properties'),0xe946,()=>invoke({kind:'properties',data:i.path})]
  ]);
}
const views=()=>[['icons',t('图标','Icons'),0xe71d],['large',t('大图标','Large icons'),0xe8b9],['list',t('列表','List'),0xea37]];
function dialog(title,submit,fn){
  const form=make('form');
  const head=make('header');head.append(make('h2','',title),btn(t('关闭','Close'),0xe8bb,()=>edit.close(),true));
  const fields=make('div','fields');
  const error=make('p','form-error');
  const footer=make('footer'),no=btn(t('取消','Cancel'),0,()=>edit.close()),yes=make('button','primary',submit);
  yes.type='submit';
  footer.append(no,yes);form.append(head,fields,error,footer);
  edit.replaceChildren(form);
  function field(key,label,value='',options=null){
    const section=make('label','line');
    const control=make(Array.isArray(options)?'select':options==='area'?'textarea':'input');
    control.name=key;
    if(options==='check')control.type='checkbox';
    if(Array.isArray(options))for(const [val,caption] of options){
      const opt=make('option','',caption);opt.value=val;control.append(opt);
    }
    if(options==='check'){section.classList.add('check');control.checked=!!value;}
    else control.value=value??'';
    section.append(make('span','',label),control);
    fields.append(section);
    return control;
  }
  function browse(control){
    control.parentElement.classList.add('choose');
    control.parentElement.append(btn(t('浏览…','Browse…'),0xe8b7,async()=>{
      try{const path=await rpc('folder');if(path){control.value=path;control.dispatchEvent(new Event('input'));}}catch(e){fail(e);}
    },true));
  }
  const note=msg=>fields.append(make('p','hint',msg));
  form.addEventListener('submit',async e=>{
    e.preventDefault();if(yes.disabled)return;
    yes.disabled=true;
    try{await fn();edit.close();}
    catch(ex){error.textContent=ex.message||String(ex);yes.disabled=false;}
  });
  const open=()=>{
    edit.showModal();
    const rect=primary();
    edit.style.maxHeight=(rect.h-30)+'px';
    if(screens){clip();rpc('focus').catch(fail);}
    edit.style.left=rect.x+(rect.w-edit.offsetWidth)/2+'px';
    edit.style.top=rect.y+(rect.h-edit.offsetHeight)/2+'px';
    const first=fields.querySelector('input,select,textarea')||no;first.focus();
    if(first.type==='text')first.select();
  };
  return {field,browse,note,open};
}
edit.addEventListener('close',()=>{if(dirty)refresh();});
function nameFile(item,g){
  const title=item?t('重命名','Rename'):t('新建文件夹','New folder');
  const form=dialog(title,t('保存','Save'),async()=>{
    const name=field.value.trim();
    if(!name||name===item?.name)return;
    await rpc(item?'rename':'newFolder',{path:item?.path||g.path,name});
    refresh();
  });
  const field=form.field('name',t('名称','Name'),item?.name||title);field.required=true;
  form.open();
  if(item&&!item.isDir&&field.value.lastIndexOf('.')>0)field.setSelectionRange(0,field.value.lastIndexOf('.'));
}
let emptyJob=null;
function binProgress([job,phase,done,total]){
  const state=emptyJob;
  if(!state||state.job!==job||total!==state.count||!edit.open)return;
  if(phase==='processing'){
    state.progress.value=done;
    state.detail.textContent=t('已处理 {done} / {total} 项','Processed {done} of {total}',{done,total});
  }else{
    state.progress.removeAttribute('value');
    state.detail.textContent=phase==='checking'?t('正在核对 {n} 个项目…','Checking {n} items…',{n:total})
      :t('正在核实操作结果…','Verifying the result…');
  }
}
async function emptyBin(){
  if(edit.open||emptyJob||dragging||incomingDrop)return;
  const job=++seq;
  const head=make('header'),badge=icon(0xe74d);
  const title=make('h2','',t('清空回收站','Empty Recycle Bin'));
  title.id='bin-question';
  head.append(badge,title);
  const detail=make('p','bin-detail',t('正在读取回收站…','Reading the Recycle Bin…'));
  const progress=make('progress'),footer=make('footer');
  progress.setAttribute('aria-label',title.textContent);
  const cancel=btn(t('取消','Cancel'),0,()=>{if(!state.busy)edit.close();});
  cancel.dataset.binAction='cancel';cancel.autofocus=true;
  footer.append(cancel);
  const state=emptyJob={job,progress,detail,count:0,busy:false,token:null};
  const center=()=>{
    const m=primary();
    edit.style.left=m.x+(m.w-edit.offsetWidth)/2+'px';
    edit.style.top=m.y+(m.h-edit.offsetHeight)/2+'px';
    clip();
  };
  function result(message,error){
    state.busy=false;
    progress.hidden=true;detail.textContent=message;
    detail.classList.toggle('form-error',!!error);
    const ok=btn(t('关闭','Close'),0,()=>edit.close());
    footer.replaceChildren(ok);center();ok.focus();
  }
  const guard=e=>{if(state.busy)e.preventDefault();};
  edit.addEventListener('cancel',guard);
  edit.addEventListener('close',()=>{
    edit.removeEventListener('cancel',guard);
    edit.removeAttribute('aria-labelledby');edit.removeAttribute('role');
    edit.classList.remove('empty-bin');
    emptyJob=null;
    if(state.token)rpc('binDiscard',{token:state.token}).catch(()=>{});
  },{once:true});
  edit.classList.add('empty-bin');
  edit.setAttribute('role','alertdialog');edit.setAttribute('aria-labelledby',title.id);
  edit.replaceChildren(head,detail,progress,footer);
  edit.showModal();center();cancel.focus();
  if(screens)rpc('focus').catch(fail);
  try{
    const plan=await rpc('binPrepare');
    if(state!==emptyJob||!edit.open){
      if(plan.token)rpc('binDiscard',{token:plan.token}).catch(()=>{});
      return;
    }
    const count=plan.count;
    if(!count){result(t('回收站是空的','The Recycle Bin is empty'));binStatus();return;}
    if(!plan.token||!Number.isSafeInteger(count)||count<1)throw Error(t('无法确认操作结果','Could not verify the result'));
    state.count=count;state.token=plan.token;
    progress.hidden=true;progress.max=count;
    title.textContent=t('永久删除回收站中的全部 {n} 项？','Permanently delete all {n} items in the Recycle Bin?',{n:count});
    detail.textContent=t('此操作无法撤销。','This cannot be undone.');
    const confirm=btn(t('永久删除','Delete permanently'),0,async()=>{
      if(!edit.open||state!==emptyJob||state.busy||!state.token)return;
      const token=state.token;
      state.token=null;state.busy=true;
      footer.replaceChildren();progress.hidden=false;
      title.textContent=t('正在清空回收站…','Emptying the Recycle Bin…');
      binProgress([job,'checking',0,count]);center();
      try{
        const reply=await rpc('binCommit',{token,job,acknowledged:true});
        const n=reply.succeeded;
        title.textContent=t('清空回收站','Empty Recycle Bin');
        if(reply.failed||n!==count){
          result(t('已删除 {n} 项。请打开回收站核对剩余项目。','Deleted {n} items. Open the Recycle Bin to check the remaining items.',{n}),true);
        }else{
          state.busy=false;
          edit.close();
          say(t('已永久删除 {n} 项','Permanently deleted {n} items',{n}));
        }
      }catch(ex){
        title.textContent=t('清空回收站','Empty Recycle Bin');
        result(ex.message,true);
      }finally{binStatus();}
    });
    confirm.dataset.binAction='confirm';
    footer.append(confirm);center();cancel.focus();
  }catch(ex){if(state===emptyJob&&edit.open)result(ex.message,true);}
}
function recycle(){return confirmRecycle(selectedPaths());}
function confirmRecycle(paths){
  if(!paths.length||edit.open)return;
  const title=t('移到回收站','Move to Recycle Bin');
  const form=dialog(title,title,()=>sendToBin(paths));
  form.note(paths.length===1?paths[0]:quantity(paths.length));
  form.open();
}
function paste(g){rpc('paste',{path:g.path}).then(refresh).catch(fail);}
function preferences(){
  const host=board,l=layout(),saved=host.style.getPropertyValue('--opacity');
  const form=dialog(t('布局与外观','Layout and appearance'),t('保存','Save'),async()=>{
    await patch({title:name.value.trim(),density:space.value,opacity:Number(opacity.value)/100,
      windowLocked:locked.checked,itemOrderLocked:order.checked,view:style.value,
      ...(reset.checked?{board:null}:{} )});
  });
  const name=form.field('title',t('组件名称','Widget name'),host.spec.title);
  name.placeholder=defaultWidgetTitle(host.spec,groups());
  const style=form.field('view',t('视图','View'),host.spec.view||current().view||'large',views());
  const space=form.field('density',t('间距','Spacing'),l.density||'standard',[['compact',t('紧凑','Compact')],['standard',t('标准','Standard')],['comfortable',t('宽松','Comfortable')]]);
  const opacity=form.field('opacity',t('背景不透明度','Background opacity'));
  opacity.type='range';opacity.min=10;opacity.max=100;opacity.value=Math.round(Number(saved)*100);
  const percent=make('output','percent',opacity.value+'%');
  opacity.parentElement.classList.add('slider');
  opacity.after(percent);
  opacity.oninput=()=>{
    percent.value=opacity.value+'%';
    host.style.setProperty('--opacity',Number(opacity.value)/100);
    markDirty(host);
  };
  edit.addEventListener('close',()=>{
    host.style.setProperty('--opacity',String(cap(Number(host.spec.opacity)||.32,.1,1)));
    markDirty(host);
  },{once:true});
  const locked=form.field('locked',t('锁定位置和大小','Lock position and size'),l.windowLocked,'check');
  const order=form.field('order',t('锁定图标顺序','Lock icon order'),l.itemOrderLocked,'check');
  const reset=form.field('reset',t('重置排列','Reset layout'),false,'check');
  form.open();
}
function chooseGroup(id){
  if(search.value)toggleSearch(board,false);
  if(current().id===id)return;
  selected.clear();focused=board;anchor=null;
  // Groups are already in memory, so switch immediately even if directory
  // metadata or the settings lock takes a while to refresh.
  board.spec.selectedGroupId=id;
  drawGroups();
  // A late reply must never repaint the previously selected tab. Saving
  // just the ID also avoids rescanning every mapping after every click.
  const windowId=board.spec.id,change={id};
  tabChanges.set(windowId,change);
  return queued(async()=>{
    if(tabChanges.get(windowId)!==change)return;
    try{
      const saved=await request('selectTab',{revision:model.revision,windowId,groupId:id});
      model.revision=saved.revision;
    }catch(e){fail(e);refresh();}
    finally{if(tabChanges.get(windowId)===change)tabChanges.delete(windowId);}
  });
}
function parent(g){
  if(g.kind!=='mapped'||g.path===g.root)return;
  const path=g.path.slice(0,g.path.lastIndexOf('\\'));
  return browse(g,path.length<=g.root.length?g.root:path);
}
function browse(g,path){
  if(search.value)toggleSearch(board,false);
  return patch({directories:{...layout().directories,[g.id]:path},selectedGroupId:g.id});
}
async function invoke(item){
  try{
    await rpc('run',{kind:item.kind,data:item.data});
  }catch(e){fail(e);}
}
function launch(n,external=false){
  if(isBin(n))return openBin();
  if(n.item.isDir&&n.group.kind==='mapped'&&!external)return browse(n.group,n.item.path);
  return invoke(n.item);
}
function selection(){
  return [...document.querySelectorAll('.tile[aria-pressed=true]')].filter(n=>n.isConnected);
}
const selectedPaths=()=>[...new Set(selection().map(n=>n.item.path).filter(Boolean))];
function copy(cut=false){
  const paths=selectedPaths();
  if(paths.length)rpc('copy',{paths,cut}).then(()=>say(quantity(paths.length))).catch(fail);
}
function paintSelection(){
  for(const n of document.querySelectorAll('.tile')){
    const value=String(selected.has(n.dataset.id));
    if(n.getAttribute('aria-pressed')!==value){n.setAttribute('aria-pressed',value);markDirty(n.closest('.board'));}
  }
  paintDesktop();
}
function pick(n,e){
  const choices=n.parentElement.querySelectorAll(':scope > .tile');
  if((!e.ctrlKey&&!e.metaKey)||focused?.group?.id!==n.group.id)selected.clear();
  if(e.shiftKey&&anchor?.parentElement===n.parentElement){
    const all=[...choices],a=all.indexOf(anchor),b=all.indexOf(n);
    for(const v of all.slice(Math.min(a,b),Math.max(a,b)+1))selected.add(v.item.id);
  }else{
    if(selected.has(n.item.id))selected.delete(n.item.id);else selected.add(n.item.id);
    anchor=n;
  }
  focused=n;if(!screens)n.focus({preventScroll:true});paintSelection();
}

function droppedGroup(hit){
  const target=hit?.closest('.board')?.spec;
  return groupOf(hit?.closest('[data-tab]')?.dataset.tab||hit?.closest('[data-section]')?.dataset.section)
    ||(target ? groupOf(target.selectedGroupId)||groupOf(target.ids?.[0])||current():home());
}
// A drag owns a snapshot of its sources. Hovering another tab can replace
// every tile in the source grid without changing what the user picked up.
let incomingDrop=null;
const binId='recycle-bin';
const isBin=n=>n?.item?.id===binId;
const keyPath=p=>(p||'').replaceAll('/','\\').replace(/\\+$/,'').toLowerCase();
const volume=p=>keyPath(p).match(/^(?:[a-z]:|\\\\[^\\]+\\[^\\]+)/)?.[0];
function destination(s,hit,mods){
  if(!hit||!hit.isConnected||edit.open||model.hidden||hit.closest('.menu,.editor,.find,.resize'))return null;
  const tile=hit.closest('.tile');
  const tab=hit.closest('[data-tab]'),host=hit.closest('.board');
  const group=droppedGroup(hit);
  if(!group)return null;
  const same=group.id===s.group?.id;
  if(s.binOnly)return group===home()?{kind:'sort',group,hit}:null;
  if(isBin(tile))return {kind:'bin',group,element:tile};
  const folder=tile?.item.isDir&&!s.ids?.includes(tile.item.id)?tile:null;
  if(same&&!folder&&!mods.ctrlKey&&!s.external)return {kind:'sort',group,hit,element:tile};
  const path=folder?.item.path||group.path;
  if(!path||s.paths.some(source=>keyPath(source)===keyPath(path)||keyPath(path).startsWith(keyPath(source)+'\\')))return null;
  const mode=mods.ctrlKey?'copy':mods.shiftKey?'move':s.external?'copy':'auto';
  const moving=mode==='move'||mode==='auto'&&volume(path)&&s.paths.every(p=>volume(p)===volume(path));
  const name=folder?.item.title||(group===home()?t('桌面','Desktop'):group.path===group.root?group.title:base(group.path));
  return {kind:'folder',group,path,name,mode,moving,element:folder||tab||host};
}
function signalDrop(s,target){
  const element=target?.element;
  if(s.hover===element)return;
  for(const n of [s.hover,element]){
    if(!n)continue;
    n.classList.toggle('drop-target',n===element);
    if(n.matches('.board'))markDirty(n);
    else if(n.closest('.board'))redrawHover(n);
    else schedulePaint();
  }
  s.hover=element;
}
function watchTab(s,tab){
  const host=tab?.closest('.board');
  const id=tab?.dataset.tab;
  if(!host||host.spec.selectedGroupId===id||s.binOnly){
    clearTimeout(s.timer);s.waiting=null;return;
  }
  if(s.waiting===tab)return;
  clearTimeout(s.timer);
  s.waiting=tab;
  s.timer=setTimeout(()=>{
    if((dragging!==s&&incomingDrop!==s)||!tab.isConnected||s.waiting!==tab||edit.open||model.hidden)return;
    const under=document.elementFromPoint(s.xNow,s.yNow)?.closest('[data-tab]');
    if(under!==tab)return;
    s.waiting=null;
    s.switched??=new Map();
    if(!s.switched.has(host))s.switched.set(host,host.spec.selectedGroupId);
    activate(host,true);host.spec.selectedGroupId=id;
    drawGroups();markDirty(host);
    feedback(s,s.xNow,s.yNow,s.modifiers);
  },520);
}
function feedback(s,x,y,mods){
  s.xNow=x;s.yNow=y;s.modifiers={ctrlKey:!!mods.ctrlKey,shiftKey:!!mods.shiftKey};
  const node=document.elementFromPoint(x,y);
  const target=destination(s,node,mods);
  watchTab(s,node?.closest('[data-tab]'));
  signalDrop(s,target);
  if(!s.ghost){s.ghost=make('div','ghost');document.body.append(s.ghost);}
  const caption=!target?t('不能放到这里','Cannot drop here'):
    target.kind==='bin'?t('移到回收站','Move to Recycle Bin'):
    target.kind==='sort'?(s.ids.length>1?quantity(s.ids.length):s.tile.item.title):
    (target.moving?t('移动到 {folder}','Move to {folder}',{folder:target.name}):t('复制到 {folder}','Copy to {folder}',{folder:target.name}));
  if(s.ghost.textContent!==caption)s.ghost.textContent=caption;
  s.ghost.classList.toggle('unavailable',!target);
  s.ghost.classList.toggle('to-bin',target?.kind==='bin');
  s.ghost.style.left=cap(x+16,4,innerWidth-s.ghost.offsetWidth-4)+'px';
  s.ghost.style.top=cap(y+16,4,innerHeight-s.ghost.offsetHeight-4)+'px';
}
function stopFeedback(s,accepted){
  clearTimeout(s.timer);s.waiting=null;
  s.ghost?.remove();signalDrop(s,null);
  if(!s.switched)return;
  let changed=false;
  for(const [host,previous] of s.switched){
    if(!host.isConnected)continue;
    if(accepted&&host.spec.ids.includes(accepted.id)&&host.spec.selectedGroupId===accepted.id){
      if(previous!==accepted.id)changed=true;
      continue;
    }
    host.spec.selectedGroupId=previous;
    const old=board;
    activate(host);drawGroups();activate(old);
  }
  if(changed)saveWindows(windowList()).catch(()=>{});
}
function arrange(s,target,x,y){
  const g=target.group,items=s.ids;
  if(!items.length||g!==home()&&s.locked)return;
  if(g===home()){
    const spots=desktopGrid.move(items,s.tile.item.id,x,y);
    if(spots){
      const alive=new Set([...g.items.map(i=>i.id),binId]);
      const prior=Object.entries(model.layout.spots||{}).filter(([id])=>alive.has(id));
      patch({spots:{...Object.fromEntries(prior),...spots}});
    }
    return;
  }
  const destItem=target.hit?.closest('.tile');
  const order=g.items.map(i=>i.id).filter(id=>!items.includes(id));
  const idx=order.indexOf(destItem?.item.id);
  if(destItem&&idx<0)return;
  order.splice(idx<0?order.length:idx,0,...items);
  if(g.path!==g.root){
    const state=model.layout.directoryOrders||{};
    patch({directoryOrders:{...state,[g.id]:{...state[g.id],[g.path]:order}}});
  }else patch({itemOrders:{...model.layout.itemOrders,[g.id]:order}});
}
async function sendToBin(paths){
  if(!paths.length)return;
  try{
    const result=await rpc('recycle',{paths});
    if(result.failures?.length)throw Error(result.failures[0].reason);
    say(t('已移到回收站','Moved to Recycle Bin')+' · '+quantity(paths.length));
    selected.clear();paintSelection();
  }finally{refresh();binStatus();}
}
async function finishDrop(s,event){
  const x=event?.clientX,y=event?.clientY;
  const target=event&&destination(s,document.elementFromPoint(x,y),event);
  stopFeedback(s,target?.group);
  if(!target)return;
  if(target.kind==='sort'){arrange(s,target,x,y);return;}
  if(!s.paths.length)return;
  if(target.kind==='bin'){
    if(s.external)confirmRecycle(s.paths);
    else await sendToBin(s.paths);
    return;
  }
  const {path,mode}=target;
  say((target.moving?t('正在移动…','Moving…'):t('正在复制…','Copying…'))+' '+quantity(s.paths.length));
  try{
    const result=await rpc('transfer',{paths:s.paths,path,mode});
    if(!result.targets?.length){notice.hidden=true;return;}
    const message=result.moved?t('已移动到 {folder}','Moved to {folder}',{folder:target.name}):t('已复制到 {folder}','Copied to {folder}',{folder:target.name});
    say(message+' · '+quantity(result.targets.length));
    for(const id of s.ids||[])selected.delete(id);
    paintSelection();
  }finally{refresh();}
}
function externalDrop(data){
  if(data.phase==='leave'||model?.hidden||edit.open||!model||dragging){
    if(incomingDrop){stopFeedback(incomingDrop,null);incomingDrop=null;if(dirty)refresh();}
    return;
  }
  const x=data.x/devicePixelRatio,y=data.y/devicePixelRatio;
  const s=incomingDrop??={external:true,paths:[],ids:[]};
  if(data.phase==='over'){
    feedback(s,x,y,data);
    return;
  }
  incomingDrop=null;
  s.paths=[...new Set((data.items||[]).map(i=>i.path).filter(Boolean))];
  if(!s.paths.length||s.paths.length>500){stopFeedback(s,null);return;}
  finishDrop(s,{...data,clientX:x,clientY:y}).catch(fail);
  if(dirty)refresh();
}
function begin(e){
  if(e.button!==0||!e.isPrimary||edit.open)return;
  if(pop.contains(e.target))return;
  dismiss();
  if(e.target.closest('input,select,textarea'))return;
  const tile=e.target.closest('.tile'),handle=e.target.closest('.resize');
  const tab=e.target.closest('[data-tab]');
  if(!tile&&!tab&&e.target.closest('button'))return;
  if(tab){
    dragging={x:e.clientX,y:e.clientY,id:e.pointerId,type:'tab',tab,native:e.native};
    return;
  }
  if(!tile&&(!e.ctrlKey||focused?.group?.id!=='desktop')){selected.clear();paintSelection();}
  if(e.native&&e.target.closest('.board-body')){
    const r=body.getBoundingClientRect();
    if(body.scrollHeight>body.clientHeight&&e.clientX>=r.right-9){
      const ratio=(body.scrollHeight-body.clientHeight)/Math.max(1,r.height-12-Math.max(16,(r.height-12)*r.height/body.scrollHeight));
      dragging={type:'scroll',id:e.pointerId,x:e.clientX,y:e.clientY,ratio,scroll:body.scrollTop,native:true};
      return;
    }
  }
  const onWall=!e.target.closest('.board');
  if(model.hidden||onWall&&!tile&&e.target!==surface&&e.target!==document.body)return;
  if(!tile&&onWall)focused=anchor=null;
  const type=tile?'items':onWall?'band':handle?'resize':'board';
  if((type==='resize'||type==='board')&&layout().windowLocked)return;
  dragging={x:e.clientX,y:e.clientY,id:e.pointerId,type,tile,ctrl:e.ctrlKey,native:e.native,
    rect:board?.getBoundingClientRect(),original:new Set(selected)};
}
let suppress=false,probing=false;
function move(e){
  const s=dragging;
  if(!s||s.id!==e.pointerId)return;
  const x=e.clientX,y=e.clientY,dx=x-s.x,dy=y-s.y;
  if(!s.active){
    if(Math.hypot(dx,dy)<5)return;
    s.active=true;
    if(!s.native)document.body.setPointerCapture(s.id);
    if(s.type==='band'&&!s.native){s.box=make('div','marquee');document.body.append(s.box);}
    if(s.type==='items'){
      if(!selected.has(s.tile.item.id))pick(s.tile,{ctrlKey:s.ctrl});
      s.group=s.tile.group;
      s.locked=!!s.tile.closest('.board')?.spec.itemOrderLocked;
      const picked=s.group.items.filter(i=>selected.has(i.id)&&i.path);
      s.paths=picked.map(i=>i.path);
      s.binOnly=isBin(s.tile);
      s.ids=s.binOnly?[binId]:picked.map(i=>i.id);
      panelHover(null);
    }
  }
  if(s.type==='scroll'){body.scrollTop=s.scroll+dy*s.ratio;markDirty(board);return;}
  if(s.type==='tab'){
    const dest=document.elementFromPoint(x,y)?.closest('[data-tab]');
    if(s.dest&&s.dest===dest){
      const b=dest.getBoundingClientRect();
      if(s.after===(x>b.left+b.width/2))return;
    }
    s.dest?.classList.remove('drop-before','drop-after');s.dest=null;
    if(dest&&dest!==s.tab&&tabs.contains(dest)){
      const r=dest.getBoundingClientRect();
      s.after=x>r.left+r.width/2;
      s.dest=dest;dest.classList.add(s.after?'drop-after':'drop-before');
    }
    if(x<tabs.getBoundingClientRect().left+18)tabs.scrollLeft-=10;
    if(x>tabs.getBoundingClientRect().right-18)tabs.scrollLeft+=10;
    markDirty(board);return;
  }
  if(s.type==='band'){
    const l=Math.min(s.x,x),t=Math.min(s.y,y),w=Math.abs(dx),h=Math.abs(dy);
    if(s.native)band=[l,t,w,h];else setRect(s.box,{x:l,y:t,w,h});
    selected=new Set(s.original);
    for(const n of desktopTiles){
      const r=n.cell;
      if(r.x<l+w&&r.y<t+h&&r.x+r.w>l&&r.y+r.h>t){
        if(s.ctrl&&s.original.has(n.item.id))selected.delete(n.item.id);else selected.add(n.item.id);
      }
    }
    paintSelection();
  }else if(s.type==='items'){
    feedback(s,x,y,e);
    if(screens && !s.binOnly && s.paths.length && !probing && performance.now()-(s.last||0)>48){
      probing=true;s.last=performance.now();
      rpc('autoDrag').then(outside=>{
        if(outside && dragging===s){end(null);rpc('drag',{paths:s.paths}).catch(fail);}
      }).catch(fail).finally(()=>probing=false);
    }
  }else{
    const r=s.rect;
    const dim=s.type==='board'?{x:cap(r.left+dx,0,innerWidth-r.width),y:cap(r.top+dy,0,innerHeight-r.height),w:r.width,h:r.height}:
      {x:r.x,y:r.y,w:cap(r.width+dx,390,innerWidth-r.x),h:cap(r.height+dy,210,innerHeight-r.y)};
    setRect(board,dim);schedulePaint();
  }
}
function end(e){
  const s=dragging;
  if(!s||e&&s.id!==e.pointerId)return;
  if(s.active){
    suppress=true;setTimeout(()=>suppress=false,0);
    if(!s.native&&document.body.hasPointerCapture(s.id))document.body.releasePointerCapture(s.id);
    if(s.type==='items'){
      finishDrop(s,e).catch(fail);
    }else if(s.type==='scroll'){
      markDirty(board);
    }else if(s.type==='tab'){
      s.dest?.classList.remove('drop-before','drop-after');
      markDirty(board);
      if(e&&s.dest)reorderTab(s.tab.dataset.tab,s.dest.dataset.tab,s.after);
    }else if(s.type==='band'){
      s.box?.remove();band=null;
      if(!e)selected=s.original;
      focused=desktopTiles.find(n=>selected.has(n.item.id));paintSelection();
    }else if(!e){frame();markDirty(board);}
    else{
      const b=board.getBoundingClientRect(),areas=monitors();
      const screen=Math.max(0,areas.findIndex(m=>b.left+b.width/2>=m.x&&b.left+b.width/2<m.x+m.w&&b.top+b.height/2>=m.y&&b.top+b.height/2<m.y+m.h));
      const m=areas[screen];
      patch({board:{x:(b.x-m.x)/m.w,y:(b.y-m.y)/m.h,w:b.width/m.w,h:b.height/m.h,screen}});
    }
  }
  dragging=null;if(dirty)refresh();
}
document.addEventListener('pointerdown',begin);
document.addEventListener('pointermove',move);
document.addEventListener('pointerup',end);
document.addEventListener('pointercancel',()=>end(null));
document.addEventListener('click',e=>{
  if(suppress){e.preventDefault();e.stopImmediatePropagation();return;}
  const n=e.target.closest('.tile');
  if(n){
    activate(n.closest('.board'),true);
    pick(n,e);
  }
},true);
document.addEventListener('dblclick',e=>{
  if(!model||edit.open||!pop.hidden||suppress||e.button!==0)return;
  const n=e.target.closest('.tile');
  if(n){launch(n,e.shiftKey);return;}
  if(e.target===surface||e.target===document.body)toggleFromBlank();
});
document.addEventListener('contextmenu',e=>{
  if(e.target.closest('input,textarea'))return;
  e.preventDefault();
  if(edit.open||!model)return;
  const n=e.target.closest('.tile');
  activate(e.target.closest('.board'),true);
  const g=e.target.closest('[data-tab],[data-section]');
  if(n)itemMenu(n,e);
  else if(g?.dataset.tab)tabMenu(groupOf(g.dataset.tab),e);
  else if(g)groupMenu(groupOf(g.dataset.section),e);
  else if(e.target.closest('.board'))groupMenu(current(),e);
  else desktopMenu(e);
});
function keyDown(e){
  if(e.isComposing||edit.open||!model)return;
  if(e.key==='Escape'){
    e.preventDefault();
    if(dragging)end(null);
    else if(incomingDrop)externalDrop({phase:'leave'});
    else if(!pop.hidden)dismiss();
    else if(board?.classList.contains('searching'))toggleSearch(board,false);
    else{selected.clear();paintSelection();search?.blur();}
    return;
  }
  const wallKey=!e.target.closest('.board'),g=wallKey?home():droppedGroup(e.target);
  if(e.ctrlKey&&e.key.toLowerCase()==='f'&&!wallKey){
    e.preventDefault();toggleSearch(board,true);return;
  }
  if(e.key==='F5'){e.preventDefault();refreshIcons();return;}
  if(model.hidden)return;
  if(e.target===search){
    if(e.key==='Enter'){const item=body.querySelector('.tile');if(item)launch(item);}
    if(e.key==='ArrowDown'){e.preventDefault();body.querySelector('.tile')?.focus();}
    return;
  }
  if(!pop.hidden||dragging||incomingDrop)return;
  if(e.key===' '&&!e.ctrlKey&&!e.altKey&&!e.shiftKey&&!e.metaKey){
    if(e.target.closest('input,textarea,select,button:not(.tile),[contenteditable]'))return;
    e.preventDefault();if(!e.repeat)quickLook();return;
  }
  if(!wallKey&&e.ctrlKey&&e.key==='Tab'){
    e.preventDefault();const ids=board.spec.ids;
    chooseGroup(ids[(ids.indexOf(current().id)+(e.shiftKey?-1:1)+ids.length)%ids.length]);return;
  }
  if(!wallKey&&e.ctrlKey&&/^[1-9]$/.test(e.key)){
    const g=groups()[+e.key-1];if(g){e.preventDefault();chooseGroup(g.id);}return;
  }
  if(!wallKey&&e.key==='Backspace'){e.preventDefault();parent(g);return;}
  const n=e.target.closest('.tile'),choices=wallKey?desktopTiles:[...(n?.parentElement||body).querySelectorAll('.tile')];
  if(e.ctrlKey&&e.key.toLowerCase()==='a'){
    e.preventDefault();selected=new Set(choices.map(n=>n.item.id));paintSelection();return;
  }
  if(e.ctrlKey&&/^[cx]$/i.test(e.key)){e.preventDefault();copy(e.key.toLowerCase()==='x');return;}
  if(e.ctrlKey&&e.key.toLowerCase()==='v'){e.preventDefault();if(!e.repeat)paste(g);return;}
  if(e.ctrlKey&&e.shiftKey&&e.key.toLowerCase()==='n'){e.preventDefault();nameFile(null,g);return;}
  if(e.key==='Delete'&&!e.repeat&&selected.size){e.preventDefault();recycle();return;}
  if(wallKey&&(e.key==='PageUp'||e.key==='PageDown')){pageDesktop(e.key==='PageUp'?-1:1);return;}
  if(wallKey&&choices.length&&(e.key==='Home'||e.key==='End'||!n&&e.key.startsWith('Arrow'))){
    e.preventDefault();pick(e.key==='End'?choices.at(-1):choices[0],e);return;
  }
  if(!wallKey&&e.key==='PageDown'){body.scrollTop+=body.clientHeight*.88;markDirty(board);return;}
  if(!wallKey&&e.key==='PageUp'){body.scrollTop-=body.clientHeight*.88;markDirty(board);return;}
  if(e.key==='ContextMenu'){
    const rect=(n||(wallKey?surface:board)).getBoundingClientRect();
    const point={clientX:rect.left+12,clientY:rect.top+24};
    if(n)itemMenu(n,point);else if(wallKey)desktopMenu(point);else groupMenu(g,point);
    return;
  }
  if(!n)return;
  if(e.key==='Enter'){e.preventDefault();if(!e.repeat)launch(n,e.shiftKey);}
  if(e.key==='F2'&&!e.repeat&&!isBin(n))nameFile(n.item,n.group);
  if(e.key===' '){e.preventDefault();pick(n,e);return;}
  if(e.key.startsWith('Arrow')){
    e.preventDefault();
    const r=n.getBoundingClientRect(),axis=e.key==='ArrowUp'||e.key==='ArrowDown'?'top':'left';
    const sign=e.key==='ArrowUp'||e.key==='ArrowLeft'?-1:1,other=axis==='top'?'left':'top';
    let next=null,min=Infinity;
    for(const m of choices){
      const rect=m.getBoundingClientRect(),distance=(rect[axis]-r[axis])*sign;
      const score=distance+Math.abs(rect[other]-r[other])*4;
      if(distance>2&&score<min){min=score;next=m;}
    }
    if(next){pick(next,e);next.scrollIntoView({block:'nearest'});markDirty(next.closest('.board'));}
  }
}
window.addEventListener('keydown',keyDown);

window.addEventListener('blur',()=>{if(!dragging?.native)end(null);dismiss();});
let sizeFrame;
window.addEventListener('resize',()=>{
  clearTimeout(sizeFrame);
  sizeFrame=setTimeout(()=>{if(model&&!dragging)render();},48);
});
window.desktopEvent=(kind,data)=>{
  if(kind==='reply'){
    const request=waiters.get(data.id);if(!request)return;
    waiters.delete(data.id);
    if(data.error)request.reject(Error(data.error));else request.resolve(data.data);
  }else if(kind==='screens'){screens=data;if(model)render();clip();}
  else if(kind==='input')nativeInput(data);
  else if(kind==='paintError'){
    if(paintRetries++<2){previousFrame.clear();schedulePaint();}
    else if(!glassFallback){glassFallback=true;clip();schedulePaint();say(data,true);}
    else say(data,true);
  }
  else if(kind==='language'){setLanguage(data);render();refresh();}
  else if(kind==='toggle')toggle();
  else if(kind==='binProgress')binProgress(data);
  else if(kind==='drop'&&model)externalDrop(data);
  else if(kind==='changed')refresh();
  else if(kind==='error')say(data,true);
};
window.addEventListener('unhandledrejection',e=>{fail(e.reason);});
(async()=>{
  const config=await rpc('boot');
  setLanguage(config.language);
  screens=config.environment;
  if(!config.scoped)wall.remove();
  const first=await request('list');
  await primeBoards(first);
  adopt(first);
  if(dirty)refresh();
  binStatus();
  setInterval(()=>{if(!model.hidden&&!dragging&&!incomingDrop)binStatus();},45000);
  clip();
  window.ipc.postMessage(JSON.stringify({id_:++seq,op:'ready'}));
})().catch(fail);
})();
