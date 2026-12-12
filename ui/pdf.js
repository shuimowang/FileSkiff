// Keep only reading coordinates between visits. Rendered pages belong to one
// mounted reader and are released when they move outside its small viewport.
(() => {
  "use strict";
  const q=window.Qingyu, {t}=window.FileSkiffI18n;
  const places=new Map(), inline=new Set();
  let covered=false;
  const clamp=(n,a,b)=>Math.max(a,Math.min(b,n));
  const keyOf=entry=>JSON.stringify([entry.path,entry.size,entry.modified ?? entry.modifiedUnixMs]);
  const pageFor=entry=>!entry.isDir && /\.pdf$/i.test(entry.path) ? places.get(keyOf(entry))?.page || 0 : 0;
  const pageName=n=>t("第 {n} 页","Page {n}",{n});
  const paths={
    text:"M4 5h16M4 10h12M4 15h16M4 20h10",
    copy:"M9 9h11v12H9zM5 15H3V3h11v2",
    mirror:"M12 3v3m0 4v4m0 4v3M8 5v14H2zM16 5v14h6z",
    prev:"M6 15l6-6 6 6", next:"M6 9l6 6 6-6",
    minus:"M5 12h14",plus:"M5 12h14M12 5v14",
    width:"M3 5v14M21 5v14M6 12h12M9 9l-3 3 3 3M15 9l3 3-3 3",
    fit:"M7 3h10v18H7z M3 8V3h2M19 3h2v5M21 16v5h-2M5 21H3v-5",
    left:"M3.5 10A8.5 8.5 0 1 1 4 16M3.5 4.5V10H9",
    rotate:"M20.5 10A8.5 8.5 0 1 0 20 16M20.5 4.5V10H15",
    reset:"M3 4v6h6M3.5 9.5A8.5 8.5 0 1 1 5 17M12 7v5l3 2",
    expand:"M4 9V4h5M15 4h5v5M4 15v5h5M15 20h5v-5M4 4l5 5m11-5-5 5M4 20l5-5m11 5-5-5",
    find:"M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0ZM15 15l6 6",
    close:"M6 6l12 12M18 6 6 18", submit:"M4 12h16m-6-6 6 6-6 6",
  };
  function node(parent,tag,cls,text){
    const el=document.createElement(tag);
    if (cls) el.className=cls;
    if (text!=null) el.textContent=text;
    parent.append(el);
    return el;
  }
  function control(parent,id,label,action,shortcut){
    const b=node(parent,"button","pdf-button");
    b.type="button";
    b.dataset.pdf=id;
    b.title=label+(shortcut?" ("+shortcut+")":"");
    b.setAttribute("aria-label",label);
    if(paths[id]){
      const ns="http://www.w3.org/2000/svg";
      const svg=document.createElementNS(ns,"svg"), path=document.createElementNS(ns,"path");
      svg.setAttribute("viewBox","0 0 24 24");
      svg.setAttribute("aria-hidden","true");
      path.setAttribute("d",paths[id]);svg.append(path);b.append(svg);
    }
    b.addEventListener("click",action);
    return b;
  }

  function mount(host,first,entry,large){
    const key=keyOf(entry), stamp=first.pdfStamp, count=first.pageCount;
    const scope=large?"look":"pane", slot="pdf-"+scope, querySlot=slot+"-find";
    const dialog=host.closest("#quickLook");
    let memory=places.get(key);
    if(!memory || memory.stamp!==stamp || memory.count!==count){
      memory={stamp,count,page:0,offset:0,turns:0};
    }
    places.delete(key);places.set(key,memory);
    if(places.size>32)places.delete(places.keys().next().value);
    let flipped=!!memory.flipped;
    let current=memory.page, turns=memory.turns, mode=memory[scope]?.mode || (large?"page":"width");
    let zoom=memory[scope]?.zoom || 1, dead=false, paused=!large && covered;
    let layout=[], base=0, limit=0, trackWidth=0, queued=0, timer=0, inFlight=null;
    let frozenY=0, pendingFind=0, finding=false, matches=[], matchIndex=-1, term="";
    const initialPage=first.page, initialEdge=large?1750:760;
    const sizes=new Map([[initialPage,[first.pageWidth,first.pageHeight]]]);
    // Windows may scale requested DIPs again when producing the PNG. Use
    // its actual raster size to avoid re-rendering an already crisp page.
    const density=clamp(Math.max(first.width,first.height)/initialEdge,0.75,4);
    const edges=[760,1200,1750,2400].filter(edge=>edge*density<=3300);
    const sheets=new Map(), failures=new Map();
    const root=node(host,"section","pdf-reader"+(large?" pdf-large":" pdf-mini"));
    root.setAttribute("aria-label",t("PDF 阅读器","PDF reader"));
    const toolbar=node(root,"div","pdf-toolbar");
    const group=()=>node(toolbar,"div","pdf-group");
    const pages=group();
    const prev=control(pages,"prev",t("上一页","Previous page"),()=>jump(current-1),"PageUp");
    const number=node(pages,"input","pdf-number");
    number.type="text";number.inputMode="numeric";number.autocomplete="off";
    number.maxLength=10;
    number.style.width=(Math.max(2,String(count).length)+2.4)+"ch";
    number.setAttribute("aria-label",t("跳转到页码","Go to page"));
    number.title=t("输入页码，按 Enter 跳转","Enter a page number and press Enter");
    node(pages,"span","pdf-count","/ "+count);
    const next=control(pages,"next",t("下一页","Next page"),()=>jump(current+1),"PageDown");

    const magnify=group();
    const minus=control(magnify,"minus",t("缩小","Zoom out"),()=>scaleBy(1/1.2),"−");
    const gauge=control(magnify,"zoom",t("实际大小","Actual size"),()=>scaleTo(1),"1");
    const plus=control(magnify,"plus",t("放大","Zoom in"),()=>scaleBy(1.2),"+");
    const fit=control(magnify,"fit",t("适合整页","Fit page"),()=>fitTo("page"),"0");
    const width=control(magnify,"width",t("适合页宽","Fit width"),()=>fitTo("width"));
    const orientation=group();
    control(orientation,"left",t("向左旋转 90°","Rotate left 90°"),()=>rotate(-1),"Shift+R");
    control(orientation,"rotate",t("向右旋转 90°","Rotate right 90°"),()=>rotate(1),"R");
    const mirror=control(orientation,"mirror",t("水平翻转","Flip horizontally"),()=>{
      flipped=!flipped;arrange(memory.offset);
    },"H");
    control(orientation,"reset",t("重置视图和方向","Reset view and orientation"),()=>{turns=0;flipped=false;fitTo("page");});
    const actions=group();
    const textButton=control(actions,"text",t("本页文字","Page text"),()=>toggleText(txtPane.hidden));
    const find=control(actions,"find",t("在 PDF 中查找","Find in PDF"),()=>toggleFind(bar.hidden),"Ctrl+F");
    const expand=dialog && control(actions,"expand",t("放大预览窗口","Expand preview window"),()=>{
      expand.setAttribute("aria-pressed",String(dialog.classList.toggle("picture-wide")));
    },"F");
    const bar=node(root,"div","pdf-findbar");
    bar.hidden=true;
    const query=node(bar,"input","pdf-query");
    query.type="text";query.autocomplete="off";query.spellcheck=false;
    query.placeholder=t("输入文字，按 Enter 查找","Type text and press Enter");
    query.setAttribute("aria-label",find.getAttribute("aria-label"));
    control(bar,"submit",t("查找","Find"),()=>search(1),"Enter");
    control(bar,"close",t("关闭","Close"),()=>toggleFind(false),"Esc");
    const workspace=node(root,"div","pdf-workspace");
    const scroll=node(workspace,"div","pdf-scroller");
    scroll.tabIndex=0;
    scroll.setAttribute("role","region");
    scroll.setAttribute("aria-label",entry.name||"PDF");
    const track=node(scroll,"div","pdf-track");
    const aside=node(workspace,"div","pdf-hits");aside.hidden=true;
    const status=node(aside,"div","pdf-status");
    status.setAttribute("role","status");
    const results=node(aside,"div","pdf-results");
    const txtPane=node(workspace,"div","pdf-hits pdf-text-panel");
    txtPane.hidden=true;
    const textHeader=node(txtPane,"div","pdf-text-header");
    const textTitle=node(textHeader,"strong");
    const copy=control(textHeader,"copy",t("复制本页文字","Copy page text"),copyPage);
    control(textHeader,"close",t("关闭","Close"),()=>toggleText(false));
    const textState=node(txtPane,"div","pdf-status");
    textState.setAttribute("role","status");
    const textArea=node(txtPane,"textarea","pdf-page-text");
    textArea.readOnly=true;textArea.spellcheck=false;
    const textSlot=slot+"-text";
    let textTimer=0,textId=0,textPage=-1,textActive=false;
    function cancelText(){
      clearTimeout(textTimer);
      textId++;
      if(textActive)q.rpc("preview_cancel",{slot:textSlot}).catch(()=>{});
      textActive=false;textPage=-1;
      textArea.value="";copy.disabled=true;
    }
    function toggleText(visible){
      if(visible)toggleFind(false);
      txtPane.hidden=!visible;
      textButton.setAttribute("aria-pressed",String(visible));
      if(!visible){cancelText();focus();}
      else readText(0);
    }
    function readText(delay){
      if(paused || dead || txtPane.hidden || current===textPage)return;
      cancelText();
      const id=textId, page=textPage=current;
      textTitle.textContent=pageName(page+1);
      textArea.setAttribute("aria-label",textTitle.textContent);
      textState.textContent=t("正在读取…","Loading…");
      textTimer=setTimeout(async()=>{
        textActive=true;
        try{
          const response=await q.rpc("pdf_text",{path:entry.path,stamp,page,slot:textSlot});
          if(!alive() || id!==textId || current!==page || response.page!==page)return;
          textArea.value=response.text;
          textArea.scrollTop=0;
          copy.disabled=!response.text.trim();
          textState.textContent=copy.disabled?noText():"";
        }catch(e){
          if(id===textId && alive())textState.textContent=e.message||String(e);
        }finally{
          if(id===textId)textActive=false;
        }
      },delay);
    }
    function noText(){
      return t("未找到可搜索的文字。扫描件需要先做文字识别。","No searchable text. Scanned pages may need OCR.");
    }
    async function copyPage(){
      if(current!==textPage || !textArea.value || copy.disabled)return;
      const id=textId;
      try{
        await q.rpc("copy_text",{text:textArea.value});
        if(id===textId)textState.textContent=t("已复制本页文字","Page text copied");
      }catch(e){
        if(id===textId)textState.textContent=e.message||String(e);
      }
    }
    const alive=()=>!dead && root.isConnected;
    function focus(){scroll.focus({preventScroll:true});}
    function update(){
      root.dataset.page=String(current+1);
      if(document.activeElement!==number)number.value=String(current+1);
      if(document.activeElement===prev && current===0 || document.activeElement===next && current===count-1)focus();
      prev.disabled=current===0;next.disabled=current===count-1;
      const scale=layout[current-base]?.scale || 1;
      gauge.textContent=Math.round(scale*100)+"%";
      plus.disabled=scale>=4;minus.disabled=scale<=0.1;
      fit.setAttribute("aria-pressed",String(mode==="page"));
      width.setAttribute("aria-pressed",String(mode==="width"));
      find.setAttribute("aria-pressed",String(!bar.hidden));
      mirror.setAttribute("aria-pressed",String(flipped));
      readText(160);
      if(expand)expand.setAttribute("aria-pressed",String(dialog.classList.contains("picture-wide")));
      if(!paused){
        memory.page=current;
        memory.turns=turns;
        memory.flipped=flipped;
        memory[scope]={mode,zoom};
        const sheet=layout[current-base];
        if(sheet) memory.offset=clamp((scroll.scrollTop-sheet.top+gap)/sheet.height,0,1);
      }
    }

    const gap=large?16:10;
    const metrics=(w,h)=>turns%2?[h,w]:[w,h];
    // Keep the scroll surface below WebView's maximum CSS dimensions. For
    // extremely long documents the coordinate window moves with the reader.
    function arrange(offset=0,anchor=null){
      if(!alive() || paused || !scroll.clientWidth || !scroll.clientHeight)return;
      const vw=scroll.clientWidth, vh=scroll.clientHeight;
      const innerW=Math.max(1,vw-2*gap), innerH=Math.max(1,vh-2*gap);
      const span=Math.min(count,2048);
      base=clamp(current-Math.floor(span/2),0,count-span);
      limit=base+span;
      layout=[];
      let y=gap;
      trackWidth=vw;
      for(let page=base;page<limit;page++){
        const [w,h]=metrics(...(sizes.get(page)||sizes.get(initialPage)));
        let scale=mode==="page"?Math.min(innerW/w,innerH/h):mode==="width"?innerW/w:zoom;
        scale=Math.min(scale,8000/Math.max(w,h));
        const width=Math.max(1,Math.round(w*scale)),height=Math.max(1,Math.round(h*scale));
        layout.push({top:y,width,height,scale});
        trackWidth=Math.max(trackWidth,width+2*gap);
        y+=Math.max(height,Math.floor(innerH/5))+gap;
      }
      const last=layout.at(-1);
      track.style.height=Math.max(y,last.top+vh-gap)+"px";
      track.style.width=trackWidth+"px";
      const where=layout[current-base];
      let top=where.top-gap+offset*where.height, left=(trackWidth-vw)/2;
      if(anchor && layout[anchor.page-base]){
        const box=layout[anchor.page-base];
        top=box.top+box.height*anchor.y-anchor.v;
        left=trackWidth/2+box.width*(anchor.x-.5)-anchor.u;
      }
      scroll.scrollTop=Math.max(0,top);
      scroll.scrollLeft=Math.max(0,left);
      frozenY=scroll.scrollTop;
      if(anchor)current=visiblePage();
      paint();
    }
    function indexAt(y){
      let a=0,b=layout.length;
      while(a+1<b){
        const mid=(a+b)>>>1;
        if(layout[mid].top<=y)a=mid;else b=mid;
      }
      return base+a;
    }
    function anchorAt(u,v){
      const page=indexAt(scroll.scrollTop+v), p=layout[page-base];
      return {u,v,page,x:.5+(scroll.scrollLeft+u-trackWidth/2)/p.width,y:(scroll.scrollTop+v-p.top)/p.height};
    }
    function jump(page){
      if(dead || paused)return;
      current=clamp(page,0,count-1);
      number.value=String(current+1);
      if(!layout[current-base] || count>2048 && Math.min(current-base,limit-current)<3)arrange();
      else {
        scroll.scrollTop=layout[current-base].top-gap;
        frozenY=scroll.scrollTop;
        paint();
      }
    }
    function fitTo(setting){mode=setting;arrange();}
    function rotate(dir){turns=(turns+(flipped?-dir:dir)+4)%4;arrange();}
    function scaleBy(factor,point){
      const p=layout[current-base];
      if(p)scaleTo(p.scale*factor,point);
    }
    function scaleTo(value,point){
      if(!layout.length)return;
      const bounds=scroll.getBoundingClientRect();
      const anchor=point?anchorAt(point.clientX-bounds.left,point.clientY-bounds.top):null;
      mode="manual";
      zoom=clamp(value,0.1,4);
      arrange(memory.offset,anchor);
    }

    function sheetAt(page){
      const sheet=node(track,"div","pdf-sheet");
      sheet.dataset.page=String(page+1);
      sheet.setAttribute("aria-label",pageName(page+1));
      const placeholder=node(sheet,"span","pdf-placeholder",pageName(page+1));
      const img=node(sheet,"img");
      img.alt=pageName(page+1);img.draggable=false;img.decoding="async";
      const view={sheet,img,placeholder,edge:0};
      sheets.set(page,view);
      img.onload=()=>{
        if(!alive() || sheets.get(page)!==view)return;
        sheet.classList.add("ready");
        placeholder.hidden=true;
      };
      img.onerror=()=>{
        if(!alive() || sheets.get(page)!==view)return;
        unavailable(page,t("无法载入图片。","Could not load this image."));
      };
      return view;
    }
    function unavailable(page,reason){
      failures.set(page,reason);
      const view=sheets.get(page);
      if(!view)return;
      const {sheet,placeholder}=view;
      sheet.classList.remove("waiting");
      sheet.classList.add("failed");
      placeholder.hidden=false;
      placeholder.textContent=reason;
      const retry=node(placeholder,"button","tool-button",t("重试","Retry"));
      retry.type="button";
      retry.onclick=()=>{
        failures.delete(page);view.edge=0;sheet.classList.remove("failed");
        placeholder.textContent=pageName(page+1);
        focus();schedule(0);
      };
    }
    function attach(view,data,edge){
      view.sheet.classList.remove("waiting","failed");
      view.edge=edge;
      view.pixels=Math.max(data.width,data.height);
      view.img.src=data.uri;
    }
    function release(page,view){
      sheets.delete(page);
      view.img.onload=view.img.onerror=null;
      view.img.removeAttribute("src");
      view.sheet.remove();
    }
    // The host also holds this response for metadata and navigation. Hand
    // off the potentially large raster, so it goes away with its sheet.
    let firstImage={page:first.page,width:first.width,height:first.height,uri:first.uri};
    delete first.uri;
    first=null;
    function paint(){
      if(!layout.length || paused || !alive())return;
      const top=scroll.scrollTop;
      const low=Math.max(base,indexAt(top+gap)-1);
      const high=Math.min(limit-1,indexAt(top+scroll.clientHeight)+1);
      for(const [p,view] of sheets)if(p<low || p>high)release(p,view);
      for(let p=low;p<=high;p++){
        const prior=sheets.get(p);
        const view=prior||sheetAt(p);
        const row=layout[p-base];
        Object.assign(view.sheet.style,{top:row.top+"px",width:row.width+"px",height:row.height+"px"});
        const [w,h]=turns%2?[row.height,row.width]:[row.width,row.height];
        Object.assign(view.img.style,{width:w+"px",height:h+"px",transform:"translate(-50%,-50%) scaleX("+(flipped?-1:1)+") rotate("+turns*90+"deg)"});
        if(!prior && firstImage && p===firstImage.page){
          attach(view,firstImage,initialEdge);
          firstImage=null;
        }
        if(!prior && failures.has(p))unavailable(p,failures.get(p));
      }
      if(inFlight && (!sheets.has(inFlight.page) || inFlight.page!==current && !sheets.get(current)?.edge))cancelPage();
      update();
      schedule(54);
    }

    // One cancellable lane per reader. Load the active sheet, then visible
    // neighbors. Speculative loading never decodes the entire document.
    function schedule(delay){
      clearTimeout(timer);
      if(!paused && !dead && !inFlight)timer=setTimeout(fetchPage,delay);
    }
    function cancelPage(){
      clearTimeout(timer);
      if(!inFlight)return;
      sheets.get(inFlight.page)?.sheet.classList.remove("waiting");
      inFlight=null;
      q.rpc("preview_cancel",{slot}).catch(()=>{});
    }
    async function fetchPage(){
      if(!alive() || paused || inFlight || !layout.length)return;
      const bottom=scroll.scrollTop+scroll.clientHeight;
      const priority=p=>{
        const pos=layout[p-base];
        if(p===current)return 0;
        if(pos.top<bottom && pos.top+pos.height>scroll.scrollTop)return 1;
        return p>current?2:3;
      };
      const candidates=Array.from(sheets.keys()).sort((a,b)=>priority(a)-priority(b)||Math.abs(a-current)-Math.abs(b-current));
      for(const p of candidates){
        if(failures.has(p))continue;
        const view=sheets.get(p), rect=layout[p-base];
        const needed=Math.max(rect.width,rect.height)*(window.devicePixelRatio||1);
        const required=priority(p)>1?Math.min(needed,1200*density):needed;
        const edge=edges.find(n=>n*density*1.1>=required) || edges.at(-1);
        if(view.edge>=edge || view.edge && view.pixels*1.1>=required)continue;
        const job=inFlight={page:p,view};
        view.sheet.classList.add("waiting");
        try{
          const data=await q.rpc("pdf_page",{path:entry.path,stamp,page:p,edge,slot});
          if(dead || job!==inFlight || paused || !alive() || sheets.get(p)!==view)return;
          if(data.kind!=="pdf" || data.pdfStamp!==stamp || data.page!==p ||
             data.pageCount!==count || !data.uri?.startsWith("data:image/png;base64,") ||
             !Number.isFinite(data.pageWidth) || !Number.isFinite(data.pageHeight) ||
             data.pageWidth<=0 || data.pageHeight<=0){
            throw Error(data.note || t("PDF 已变化，请重新预览。","The PDF changed. Reopen the preview."));
          }
          const previous=sizes.get(p)||sizes.get(initialPage);
          sizes.set(p,[data.pageWidth,data.pageHeight]);
          attach(view,data,edge);
          // Preserve the scroll anchor when a landscape or oversized sheet
          // replaces an estimated page above the viewport.
          if(previous[0]!==data.pageWidth || previous[1]!==data.pageHeight){
            const anchor=anchorAt(scroll.clientWidth/2,gap);
            arrange(memory.offset,anchor);
          }
        }catch(error){
          if(job===inFlight && !dead)unavailable(p,error.message||String(error));
        }finally{
          if(job===inFlight){
            inFlight=null;
            schedule(12);
          }
        }
        return;
      }
    }

    function visiblePage(){
      const page=indexAt(scroll.scrollTop+gap+1);
      const pos=layout[page-base];
      const focusLine=scroll.scrollTop+Math.min(scroll.clientHeight*.32,pos.height*.55);
      return focusLine>pos.top+pos.height && page+1<limit?page+1:page;
    }
    function onScroll(){
      queued=0;
      if(!alive() || !layout.length || paused || Math.abs(scroll.scrollTop-frozenY)<.5)return;
      frozenY=scroll.scrollTop;
      current=visiblePage();
      if(count>2048 && ((base>0 && current<base+4) || (limit<count && current>limit-5))){
        arrange(0,anchorAt(scroll.clientWidth/2,gap));
      }else paint();
    }
    scroll.addEventListener("scroll",()=>{
      if(!queued)queued=requestAnimationFrame(onScroll);
    });
    scroll.addEventListener("wheel",event=>{
      if(!event.ctrlKey || !event.deltaY)return;
      event.preventDefault();
      scaleBy(event.deltaY<0?1.15:1/1.15,event);
    },{passive:false});
    scroll.addEventListener("dblclick",event=>{
      if(event.target.closest("button"))return;
      if(mode==="manual")fitTo("page");
      else scaleTo(1,event);
    });
    let pan;
    scroll.addEventListener("pointerdown",e=>{
      if(e.button!==0 || !e.isPrimary || e.pointerType==="touch" || e.target.closest("button"))return;
      focus();
      if(scroll.scrollWidth<=scroll.clientWidth || e.offsetX>=scroll.clientWidth && e.target===scroll)return;
      pan={id:e.pointerId,x:e.clientX+scroll.scrollLeft,y:e.clientY+scroll.scrollTop};
      scroll.setPointerCapture(e.pointerId);scroll.classList.add("panning");
    });
    scroll.addEventListener("pointermove",e=>{
      if(pan?.id!==e.pointerId)return;
      scroll.scrollLeft=pan.x-e.clientX;scroll.scrollTop=pan.y-e.clientY;
    });
    scroll.addEventListener("lostpointercapture",()=>{pan=null;scroll.classList.remove("panning");});
    number.addEventListener("focus",()=>number.select());
    number.addEventListener("blur",()=>{number.value=String(current+1);number.removeAttribute("aria-invalid");});
    number.addEventListener("input",()=>number.removeAttribute("aria-invalid"));
    number.addEventListener("keydown",e=>{
      if(e.isComposing)return;
      if(e.key==="Escape"){e.preventDefault();focus();}
      if(e.key!=="Enter")return;
      e.preventDefault();
      const n=Number(number.value);
      if(!/^\d+$/.test(number.value) || n<1 || n>count){
        number.setAttribute("aria-invalid","true");
        number.select();return;
      }
      jump(n-1);focus();
    });

    function cancelFind(){
      ++pendingFind;
      if(finding)q.rpc("preview_cancel",{slot:querySlot}).catch(()=>{});
      finding=false;
    }
    function clearMatches(){
      cancelFind();
      term="";matches=[];matchIndex=-1;
      results.replaceChildren();status.textContent="";
      aside.hidden=true;
    }
    function toggleFind(open){
      bar.hidden=!open;
      if(open){
        if(!txtPane.hidden)toggleText(false);
        aside.hidden=!term;
        query.focus({preventScroll:true});query.select();
      }else {
        if(finding)clearMatches();
        aside.hidden=true;focus();
      }
      update();
    }
    function selectMatch(i){
      if(!matches.length)return;
      if(matchIndex>=0)results.children[matchIndex]?.removeAttribute("aria-current");
      matchIndex=(i+matches.length)%matches.length;
      const match=matches[matchIndex];
      const item=results.children[matchIndex];
      item.setAttribute("aria-current","true");
      item.scrollIntoView({block:"nearest"});
      jump(match.page);
    }
    async function search(direction){
      const text=query.value.trim();
      if(!text){clearMatches();query.focus();return;}
      if(text===term && matches.length){selectMatch(matchIndex+direction);return;}
      if(finding && text===term)return;
      clearMatches();
      term=text;
      const id=++pendingFind;
      finding=true;aside.hidden=false;
      status.textContent=t("正在查找…","Searching…");
      try{
        const data=await q.rpc("pdf_find",{path:entry.path,stamp,query:text,slot:querySlot});
        if(!alive() || paused || id!==pendingFind)return;
        matches=data.entries.filter(m=>Number.isInteger(m.page) && m.page>=0 && m.page<count);
        if(!matches.length){
          status.textContent=data.hasText?t("没有匹配的文字","No matching text"):noText();
          return;
        }
        const summary=data.matchedPages>1
          ? t("{pages} 页 · {n} 处匹配","{pages} pages · {n} matches",{pages:data.matchedPages,n:data.total})
          : data.total===1?t("1 页 · 1 处匹配","1 page · 1 match")
          : t("1 页 · {n} 处匹配","1 page · {n} matches",{n:data.total});
        status.textContent=summary+(data.limited?" "+t("（仅显示前 500 页）","(first 500 matching pages)"):"");
        status.title=t("Enter 下一页，Shift+Enter 上一页","Enter for next matching page, Shift+Enter for previous");
        for(const [i,row] of matches.entries()){
          const hit=node(results,"button","pdf-hit");
          hit.type="button";hit.dataset.page=String(row.page+1);
          const head=node(hit,"strong","",pageName(row.page+1));
          if(row.count>1)node(head,"span","","× "+row.count);
          const snippet=node(hit,"span");
          const {matchStart:a,matchEnd:b}=row;
          if(a>=0 && b>a && b<=row.snippet.length){
            snippet.append(row.snippet.slice(0,a));
            node(snippet,"mark","",row.snippet.slice(a,b));
            snippet.append(row.snippet.slice(b));
          }else snippet.textContent=row.snippet;
          hit.onclick=()=>{selectMatch(i);if(root.clientWidth<620)toggleFind(false);};
        }
        selectMatch(0);
      }catch(e){
        if(id===pendingFind && alive())status.textContent=e.message||String(e);
      }finally{
        if(id===pendingFind)finding=false;
      }
    }
    query.addEventListener("input",clearMatches);
    query.addEventListener("keydown",e=>{
      if(!e.isComposing && e.key==="Enter"){e.preventDefault();search(e.shiftKey?-1:1);}
    });

    function handle(event){
      if(dead || paused || event.defaultPrevented || event.altKey || event.isComposing)return false;
      const key=event.key.toLowerCase(), ctrl=event.ctrlKey || event.metaKey;
      const writing=event.target.matches?.("input,textarea,select,[contenteditable=true]");
      let action;
      if(ctrl && key==="f")action=()=>toggleFind(true);
      else if(key==="escape" && !txtPane.hidden)action=()=>toggleText(false);
      else if(key==="escape" && !bar.hidden)action=()=>toggleFind(false);
      else if(key==="f3" && !bar.hidden)action=()=>search(event.shiftKey?-1:1);
      else if(writing)return false;
      else if(key==="+" || key==="=")action=()=>scaleBy(1.2);
      else if(key==="-")action=()=>scaleBy(1/1.2);
      else if(key==="0")action=()=>fitTo("page");
      else if(!ctrl || ["home","end"].includes(key)){
        const actions={
          home:()=>jump(0), end:()=>jump(count-1),
          pagedown:()=>jump(current+1), pageup:()=>jump(current-1),
          arrowup:()=>{scroll.scrollTop-=64;},arrowdown:()=>{scroll.scrollTop+=64;},
          r:()=>rotate(event.shiftKey?-1:1), "1":()=>scaleTo(1),
          h:()=>mirror.click(),
          b:()=>{scroll.dataset.paper=scroll.dataset.paper==="dark"?"light":scroll.dataset.paper==="light"?"":"dark";},
          f:dialog?()=>expand.click():null,
        };
        action=Object.hasOwn(actions,key)?actions[key]:null;
        if(!large && key===" " && !event.target.closest("button")){
          action=()=>{if(!event.repeat)window.QingyuPreview.show(entry);};
        }
        if(!large && key==="escape")action=()=>q.activePane()?.viewport?.focus({preventScroll:true});
      }
      if(!action)return false;
      event.preventDefault();
      if(!event.repeat || !["f","r","escape"].includes(key))action();
      return true;
    }
    root.addEventListener("keydown",e=>{
      if(handle(e) || !large)e.stopPropagation();
    });
    toolbar.addEventListener("mousedown",e=>{
      if(e.target.closest("button")){e.preventDefault();focus();}
    });
    const observer=new ResizeObserver(()=>{
      // A late resize must not reset a jump that is still decoding.
      arrange(memory.offset);
    });
    const session={
      pdf:true,handle,
      overlay(suspend){
        paused=suspend;
        if(suspend){
          cancelPage();
          for(const [p,view] of sheets)release(p,view);
          firstImage=null;
          if(finding)clearMatches();
          cancelText();
        }else if(alive()){
          current=memory.page;
          turns=memory.turns;
          flipped=!!memory.flipped;
          arrange(memory.offset);
        }
      },
      dispose(){
        dead=true;
        inline.delete(session);
        observer.disconnect();
        cancelPage();cancelFind();cancelText();
        cancelAnimationFrame(queued);
        for(const [page,view] of sheets)release(page,view);
      }
    };
    if(!large)inline.add(session);
    observer.observe(scroll);
    arrange(memory.offset);
    return session;
  }
  window.FileSkiffPDF={
    mount,pageFor,
    overlay(active){
      covered=active;
      for(const session of inline)session.overlay(active);
    }
  };
})();
