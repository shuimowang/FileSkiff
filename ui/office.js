// Shared, read-only document chrome. Document strings are always plain text.
(() => {
  "use strict";
  const q=window.Qingyu,{t}=window.FileSkiffI18n;
  const memories=new Map(),inline=new Set();
  let covered=false;
  const glyphs={
    prev:"M15 5l-7 7 7 7",next:"M9 5l7 7-7 7",close:"M6 6l12 12M18 6 6 18",
    find:"M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0ZM15 15l6 6",
    copy:"M9 9h11v12H9zM5 15H3V3h11v2",outline:"M4 5h1m4 0h11M4 12h1m4 0h11M4 19h1m4 0h9",
    plus:"M5 12h14M12 5v14",minus:"M5 12h14",submit:"M4 12h16m-6-6 6 6-6 6",
    expand:"M4 9V4h5M15 4h5v5M4 15v5h5M15 20h5v-5M4 4l5 5m11-5-5 5M4 20l5-5m11 5-5-5",
    retry:"M20 10A8 8 0 1 0 19 16M20 4v6h-6",
  };
  function node(parent,tag,cls,text){
    const el=document.createElement(tag);
    if(cls)el.className=cls;
    if(text!=null)el.textContent=text;
    parent.append(el);
    return el;
  }
  function button(parent,id,title,action,key){
    const b=node(parent,"button","office-button");
    b.type="button";b.dataset.office=id;
    b.title=title+(key?" ("+key+")":"");
    b.setAttribute("aria-label",title);
    const shape=glyphs[id]||glyphs[({findPrev:"prev",findNext:"next"})[id]];
    if(shape){
      const ns="http://www.w3.org/2000/svg",svg=document.createElementNS(ns,"svg"),path=document.createElementNS(ns,"path");
      svg.setAttribute("viewBox","0 0 24 24");svg.setAttribute("aria-hidden","true");
      path.setAttribute("d",shape);svg.append(path);b.append(svg);
    }
    b.addEventListener("click",action);
    return b;
  }

  function mount(host,data,entry,options,notify){
    const dialog=host.closest("#quickLook"), archived=!!options.officeRequest;
    const large=!!options.expanded || host.classList.contains("archive-large-preview");
    const key=JSON.stringify([options.officeKey||entry.path,data.officeStamp]);
    const memory=memories.get(key)||{};
    memories.delete(key);memories.set(key,memory);
    if(memories.size>24)memories.delete(memories.keys().next().value);
    const root=node(host,"section","office-reader "+data.kind+"-reader"+(large?" office-large":" office-mini"));
    root.setAttribute("aria-label",entry.name);
    const toolbar=node(root,"div","office-toolbar");
    const leading=node(toolbar,"div","office-leading");
    const actions=node(toolbar,"div","office-actions");
    const search=button(actions,"find",t("查找","Find"),()=>showFind(bar.hidden),"Ctrl+F");
    button(actions,"copy",data.kind==="sheet"?t("复制选中单元格","Copy selected cells"):t("复制正文","Copy document text"),copy);
    function expand(){
      const enabled=dialog.classList.toggle("picture-wide");
      maximize.setAttribute("aria-pressed",String(enabled));
    }
    const maximize=dialog && button(actions,"expand",t("放大预览窗口","Expand preview window"),expand,"F");
    if(maximize)maximize.setAttribute("aria-pressed",String(dialog.classList.contains("picture-wide")));
    const bar=node(root,"div","office-search");
    bar.hidden=true;
    const query=node(bar,"input","office-query");
    query.type="text";query.autocomplete="off";query.spellcheck=false;query.maxLength=128;
    query.placeholder=data.kind==="sheet"?t("查找当前工作表","Find in this sheet"):t("查找文档内容","Find in document");
    query.setAttribute("aria-label",query.placeholder);
    const counter=node(bar,"span","office-counter");
    counter.setAttribute("role","status");
    button(bar,"findPrev",t("上一个匹配项","Previous match"),()=>find(-1),"Shift+Enter");
    button(bar,"findNext",t("下一个匹配项","Next match"),()=>find(1),"Enter");
    button(bar,"close",t("关闭查找","Close find"),()=>showFind(false),"Esc");
    const notice=node(root,"div","office-notice");
    notice.hidden=true;notice.setAttribute("role","status");
    const work=node(root,"div","office-workspace");
    let dead=false, hidden=!large && !archived && covered,timer;
    const active=()=>!dead && !hidden && root.isConnected;
    function say(message,error=false){
      if(!active())return;
      clearTimeout(timer);
      notice.classList.toggle("error",error);
      notice.textContent=message;notice.hidden=!message;
      if(message)timer=setTimeout(()=>{notice.hidden=true;},error?5600:2400);
    }
    function showFind(open){
      bar.hidden=!open;
      search.setAttribute("aria-pressed",String(open));
      if(open){
        view.onFind?.();
        query.focus({preventScroll:true});query.select();
      }else{
        view.clearFind();counter.textContent="";
        view.focus();
      }
    }
    function find(dir){
      const term=query.value.trim();
      if(term)view.find(term,dir);
      else {view.clearFind();query.focus();}
    }
    async function copy(){
      const text=view.copyText();
      if(!text){say(t("没有可复制的内容","Nothing to copy"));return;}
      try{
        await q.rpc("copy_text",{text});
        say(t("已复制","Copied"));
      } catch(e){say(e.message||String(e),true);}
    }
    const env={q,t,node,button,root,work,leading,entry,options,memory,large,archived,
      active,say,copy,showFind,counter,query,bar,notify};
    const view=(data.kind==="sheet"?window.FileSkiffSheet:window.FileSkiffWord)(env,data);
    query.addEventListener("input",()=>{view.clearFind();counter.textContent="";});
    query.addEventListener("keydown",event=>{
      if(event.isComposing || event.key!=="Enter")return;
      event.preventDefault();find(event.shiftKey?-1:1);
    });
    toolbar.addEventListener("mousedown",event=>{
      if(!event.target.closest("button"))return;
      event.preventDefault();view.focus();
    });
    function handle(event){
      if(!active() || event.isComposing || event.defaultPrevented || event.altKey)return false;
      const key=event.key.toLowerCase(),ctrl=event.ctrlKey||event.metaKey;
      const writing=event.target.matches?.("input,textarea,select");
      let action;
      if(ctrl && key==="f")action=()=>showFind(true);
      else if(key==="escape" && !bar.hidden)action=()=>showFind(false);
      else if(key==="f3" && !bar.hidden)action=()=>find(event.shiftKey?-1:1);
      else if(writing)return false;
      else if(view.handle(event))return true;
      else if(key==="f" && !ctrl && dialog)action=expand;
      else if(!ctrl && key===" " && !large && !archived && !event.target.closest("button"))
        action=()=>window.QingyuPreview.show(entry);
      else if(!ctrl && key==="escape" && !large && !archived)
        action=()=>q.activePane()?.viewport?.focus({preventScroll:true});
      if(!action)return false;
      event.preventDefault();
      if(!event.repeat)action();
      return true;
    }
    root.addEventListener("keydown",e=>{
      if(handle(e) || (!large && !archived))e.stopPropagation();
    });
    const session={
      handle,
      overlay(open){
        hidden=open;
        if(open)view.pause();else view.resume();
      },
      dispose(){
        dead=true;clearTimeout(timer);inline.delete(session);view.dispose();
      }
    };
    if(!large && !archived)inline.add(session);
    if(!hidden)view.resume();
    return session;
  }
  window.FileSkiffOffice={mount,overlay(open){
    covered=open;
    for(const session of inline)session.overlay(open);
  }};
})();
