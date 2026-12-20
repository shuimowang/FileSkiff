(() => {
  "use strict";
  const BATCH=200, LINE=29;
  function column(n){
    let label="";
    for(++n;n;n=Math.floor((n-1)/26))label=String.fromCharCode(65+(n-1)%26)+label;
    return label;
  }
  const address=(r,c)=>column(c)+(r+1);
  const clamp=(v,a,b)=>Math.max(a,Math.min(b,v));

  window.FileSkiffSheet=(env,initial)=>{
    const {q,t,node,button,root,work,leading,entry,options,memory,large,active,say,bar,query,counter,showFind}=env;
    const stamp=initial.officeStamp;
    const slot=large?"sheet-large":"sheet-pane";
    const names=initial.sheets;
    memory.tabs??=new Map();
    let data=initial, rows=[],cols=[], matrix=new Map(),anchors=new Map(),widths=[];
    let sel=null,head=null,rendered=[],renderFrom=-1,renderTo=0,raf=0;
    let requests=new Map(), currentPage=null, started=false, busy=false, pointer;
    let hits=[], index=-1, term="", pending=false;
    const locate=node(leading,"input","sheet-address");
    locate.type="text";locate.spellcheck=false;locate.autocomplete="off";locate.maxLength=12;
    locate.placeholder="A1";
    locate.title=t("输入单元格地址，例如 D6","Enter a cell address, such as D6");
    locate.setAttribute("aria-label",locate.title);
    const fx=node(leading,"span","sheet-fx","fx");
    fx.setAttribute("aria-hidden","true");
    const value=node(leading,"input","sheet-value");
    value.readOnly=true;
    value.setAttribute("aria-label",t("单元格内容或公式","Cell value or formula"));
    const grid=node(work,"div","sheet-scroll");
    grid.tabIndex=0;
    const table=node(grid,"table","sheet-grid");
    const empty=node(grid,"div","office-empty");
    empty.hidden=true;
    const results=node(work,"div","office-results");
    results.hidden=true;
    const bottom=node(root,"div","sheet-bottom");
    const tabs=node(bottom,"div","sheet-tabs");
    tabs.setAttribute("role","tablist");
    const paging=node(bottom,"div","sheet-pages");
    const prev=button(paging,"prev",t("上一页","Previous page"),()=>step(-1),"PageUp");
    const range=node(paging,"span","sheet-range");
    const next=button(paging,"next",t("下一页","Next page"),()=>step(1),"PageDown");
    const partial=node(bottom,"span","sheet-partial",t("部分预览","Partial preview"));
    partial.hidden=true;
    partial.title=t("预览已截断，部分内容未显示。","Preview truncated. Some content is not shown.");
    const missing=t("公式没有缓存值","No cached formula result");
    const invalid=()=>say(t("未找到此单元格，可能已隐藏或超出预览范围。","Cell not found. It may be hidden or outside the preview."),true);
    const tabButtons=names.map((label,i)=>{
      const tab=node(tabs,"button","",label);
      tab.type="button";tab.dataset.sheet=String(i);tab.title=label;tab.setAttribute("role","tab");
      tab.onclick=()=>switchTo(i);
      return tab;
    });
    tabs.addEventListener("wheel",e=>{
      if(!e.deltaY || tabs.scrollWidth<=tabs.clientWidth)return;
      e.preventDefault();tabs.scrollLeft+=e.deltaY;
    },{passive:false});
    const focus=()=>grid.focus({preventScroll:true});
    const valAt=(r,c)=>matrix.get(r)?.get(c);
    const code=(r,c)=>r*128+c;
    const anchor=(r,c)=>anchors.get(code(r,c)) || {row:r,col:c,rows:1,cols:1};
    const labelOf=cell=>cell?.uncalculated?missing:cell?.text||"";
    const bounds=()=>sel&&head?{
      top:Math.min(sel.row,head.row),left:Math.min(sel.col,head.col),
      bottom:Math.max(sel.row+sel.rows,head.row+head.rows)-1,
      right:Math.max(sel.col+sel.cols,head.col+head.cols)-1,
    }:null;
    const selected=(b,r,c)=>b && r>=b.top && r<=b.bottom && c>=b.left && c<=b.right;
    function selection(){
      const b=bounds();
      for(const {node:n,row:r,col:c} of rendered){
        n.classList.toggle("in-selection",!!selected(b,r,c));
        n.classList.toggle("current",!!sel && r===sel.row && c===sel.col);
      }
      for(const th of table.querySelectorAll("thead th[data-col]")){
        const c=Number(th.dataset.col);
        th.classList.toggle("current",!!b && c>=b.left && c<=b.right);
      }
      // A completed asynchronous request must not replace the next
      // address the user has already started typing.
      const editing=document.activeElement===locate;
      if(!sel){
        if(!editing)locate.value="";
        value.value=value.title="";
        fx.classList.remove("has-formula");
        return;
      }
      const cell=valAt(sel.row,sel.col);
      const multiple=sel!==head && (sel.row!==head.row || sel.col!==head.col);
      if(!editing)locate.value=multiple?address(b.top,b.left)+":"+address(b.bottom,b.right):address(sel.row,sel.col);
      value.value=cell?.formula?"="+cell.formula:labelOf(cell);
      value.title=cell?.value!=null && !cell.formula?cell.value:value.value;
      fx.classList.toggle("has-formula",!!cell?.formula);
    }
    function copyText(){
      if(!sel || busy)return "";
      const b=bounds();
      if(sel===head || (sel.row===head.row && sel.col===head.col)){
        const cell=valAt(sel.row,sel.col);
        return cell?.uncalculated?"":cell?.text||"";
      }
      const text=[];
      for(const r of rows){
        if(r<b.top || r>b.bottom)continue;
        const line=[];
        for(const c of cols)if(c>=b.left && c<=b.right){
          const raw=valAt(r,c)?.text||"";
          line.push(/[\n\r\t"]/.test(raw)?'"'+raw.replaceAll('"','""')+'"':raw);
        }
        text.push(line.join("\t"));
      }
      return text.join("\r\n");
    }
    let body;
    function paint(force=false){
      if(!body || !active())return;
      const a=rows.length<48?0:Math.max(0,Math.floor(grid.scrollTop/LINE)-10);
      const z=rows.length<48?rows.length:Math.min(rows.length,Math.ceil((grid.scrollTop+grid.clientHeight)/LINE)+10);
      if(!force && a===renderFrom && z===renderTo)return;
      renderFrom=a;renderTo=z;
      const frag=document.createDocumentFragment();
      rendered=[];
      function pad(n){
        if(!n)return;
        const td=node(node(frag,"tr","sheet-spacer"),"td");
        td.colSpan=cols.length+1;td.style.height=(LINE*n)+"px";
      }
      pad(a);
      const b=bounds();
      for(let i=a;i<z;i++){
        const r=rows[i], tr=node(frag,"tr");
        const th=node(tr,"th","",r+1);
        th.scope="row";
        for(const c of cols){
          const merge=anchors.get(code(r,c));
          // Clip row spans to the rendered slice without changing the address.
          if(merge && (merge.col!==c || r!==Math.max(merge.row,rows[a])))continue;
          const rr=merge?.row??r;
          const cell=valAt(rr,c);
          const td=node(tr,"td");
          td.dataset.cell=address(rr,c);td.dataset.row=rr;td.dataset.col=c;
          if(merge){
            td.colSpan=merge.cols;
            td.rowSpan=Math.min(z-i,merge.rows+rr-r);
            td.classList.add("merged");
          }
          if(cell){
            const text=labelOf(cell);
            td.textContent=text;td.title=text;
            if(cell.numeric)td.classList.add("numeric");
            if(cell.bold)td.classList.add("bold");
            if(cell.formula)td.classList.add("formula");
            if(cell.uncalculated)td.classList.add("uncalculated");
          }
          if(selected(b,rr,c))td.classList.add("in-selection");
          if(sel && rr===sel.row && c===sel.col)td.classList.add("current");
          rendered.push({node:td,row:rr,col:c});
        }
      }
      pad(rows.length-z);
      body.replaceChildren(frag);
    }

    function storeView(){
      if(!started || !active() || busy)return;
      memory.sheet=data.sheet;
      memory.tabs.set(data.sheet,{start:data.start,top:grid.scrollTop,left:grid.scrollLeft,
        row:sel?.row,col:sel?.col});
    }
    function pick(r,c,{extend=false,reveal=true}={}){
      const ri=rows.indexOf(r);
      if(ri<0 || !cols.includes(c)){invalid();return false;}
      const pos=anchor(r,c);
      if(!extend || !sel)sel=pos;
      head=pos;
      if(reveal)revealCell(pos);
      selection();storeView();
      return true;
    }
    function revealCell(pos){
        const ri=rows.indexOf(pos.row);
        if(ri<0)return;
        const top=ri*LINE;
        if(top<grid.scrollTop)grid.scrollTop=top;
        else if(top+2*LINE>grid.scrollTop+grid.clientHeight)grid.scrollTop=top+2*LINE-grid.clientHeight;
        paint();
        const target=body?.querySelector('[data-cell="'+address(pos.row,pos.col)+'"]');
        if(target){
          const rect=target.getBoundingClientRect(), host=grid.getBoundingClientRect();
          const padding=table.querySelector("thead th").offsetWidth;
          if(rect.left<host.left+padding || rect.width>grid.clientWidth-padding)grid.scrollLeft+=rect.left-host.left-padding;
          else if(rect.right>host.left+grid.clientWidth)grid.scrollLeft+=rect.right-host.left-grid.clientWidth;
        }
    }

    const manual=memory.widths??=new Map();
    function applyWidths(){
      const columns=table.querySelectorAll("col");
      const saved=manual.get(data.sheet);
      if(!columns.length)return;
      if(columns.length!==cols.length+1)return;
      const gutter=parseInt(columns[0].style.width,10);
      const natural=cols.reduce((sum,c)=>sum+widths[c],0);
      // Fit automatic columns once, before applying overrides. Letting CSS
      // redistribute a manual width moves the grip away from the pointer.
      const room=Math.max(natural,Math.floor(grid.clientWidth)-gutter-1);
      let total=gutter, offset=0;
      for(const [i,c] of cols.entries()){
        const next=offset+widths[c];
        const fitted=Math.round(room*next/natural)-Math.round(room*offset/natural);
        const w=saved?.get(c)??fitted;
        columns[i+1].style.width=w+"px";
        total+=w;
        offset=next;
      }
      table.style.width=total+"px";
    }
    function columnHandle(th,c){
      const grip=node(th,"span","sheet-grip");
      grip.title=t("拖动调整宽度，双击恢复默认","Drag to resize. Double-click to reset.");
      const id=data.sheet;
      let drag;
      grip.addEventListener("pointerdown",event=>{
        if(!event.isPrimary || event.button!==0)return;
        event.preventDefault();
        event.stopPropagation();
        focus();
        const saved=manual.get(id)?.get(c);
        drag={x:event.clientX,width:th.getBoundingClientRect().width,saved,id:event.pointerId};
        grip.setPointerCapture(event.pointerId);
      });
      grip.addEventListener("pointermove",event=>{
        if(!drag || drag.id!==event.pointerId || data.sheet!==id)return;
        const delta=event.clientX-drag.x;
        if(Math.abs(delta)<2 && !grip.classList.contains("dragging"))return;
        grip.classList.add("dragging");
        if(!manual.has(id))manual.set(id,new Map());
        manual.get(id).set(c,clamp(Math.round(drag.width+delta),44,Math.max(1200,grid.clientWidth)));
        applyWidths();
      });
      grip.addEventListener("lostpointercapture",()=>{
        drag=null;grip.classList.remove("dragging");
      });
      grip.addEventListener("pointercancel",()=>{
        if(!drag || data.sheet!==id)return;
        if(drag.saved==null)manual.get(id)?.delete(c);
        else manual.get(id)?.set(c,drag.saved);
        applyWidths();
      });
      grip.addEventListener("dblclick",()=>{
        manual.get(id)?.delete(c);
        applyWidths();
      });
    }

    function show(batch,saved=null){
      data=batch;
      rows=data.entries.map(row=>row.row);
      const hidden=new Set(data.hiddenColumns);
      cols=Array.from({length:data.columns},(_,i)=>i).filter(c=>!hidden.has(c));
      matrix=new Map(data.entries.map(row=>[row.row,new Map(row.cells.map(cell=>[cell.col,cell]))]));
      sel=head=null;
      anchors=new Map();
      // Merges intersecting a batch boundary are clipped, never expanded
      // into a dense whole-sheet allocation.
      let budget=BATCH*128;
      for(const span of data.merges){
        const start=Math.max(span.row,data.start), end=Math.min(span.row+span.rows,data.end);
        if(start>=end || span.col+span.cols>data.columns || span.row<data.start)continue;
        budget-=(end-start)*span.cols;
        if(budget<0)break;
        const block={...span,rows:end-start};
        for(let r=start;r<end;r++)for(let c=span.col;c<span.col+span.cols;c++)anchors.set(code(r,c),block);
      }
      grid.setAttribute("aria-label",names[data.sheet]);
      table.replaceChildren();body=null;
      tabButtons.forEach((tab,i)=>tab.setAttribute("aria-selected",String(i===data.sheet)));
      tabButtons[data.sheet]?.scrollIntoView({inline:"nearest",block:"nearest"});
      range.textContent=(data.end?(data.start+1)+"–"+data.end:"0")+" / "+data.rowCount;
      range.title=t("行范围","Row range");
      prev.disabled=data.start===0;
      next.disabled=!data.more;
      partial.hidden=!data.truncated;
      empty.hidden=!!rows.length && !!cols.length;
      empty.textContent=t("没有可显示的单元格","No visible cells");
      table.hidden=!empty.hidden;
      if(!empty.hidden){selection();storeView();return;}
      // Fit common values, without letting a single paragraph or title
      // stretch every row. Preserve narrower empty columns as spacers.
      // Narrow side panes can usually fit a compact table without scrolling.
      // Keep the full-size viewer and user-adjusted widths unchanged.
      const compact=!large;
      widths=Array.from({length:data.columns},()=>compact?40:52);
      for(const row of data.entries)for(const cell of row.cells){
        if(anchors.has(code(row.row,cell.col)))continue;
        const n=cell.text?.slice(0,40).replace(/[^\x00-\xff]/g,"aa").length||0;
        widths[cell.col]=Math.max(widths[cell.col],compact?clamp(14+n*6.4,45,218):clamp(25+n*7,78,248));
      }
      const group=node(table,"colgroup");
      const gutter=compact?Math.max(29,12+String(data.end).length*7):Math.max(40,18+String(data.end).length*8);
      node(group,"col").style.width=gutter+"px";
      table.style.setProperty("--sheet-gutter",gutter+"px");
      const tr=node(node(table,"thead"),"tr");
      node(tr,"th","","");
      for(const c of cols){
        node(group,"col").style.width=widths[c]+"px";
        const th=node(tr,"th","",column(c));
        columnHandle(th,c);
        th.scope="col";th.dataset.col=c;
      }
      applyWidths();
      body=node(table,"tbody");
      grid.scrollTop=grid.scrollLeft=0;
      paint(true);
      grid.scrollTop=saved?.top||0;grid.scrollLeft=saved?.left||0;
      paint();
      if(saved?.row!=null && rows.includes(saved.row) && cols.includes(saved.col)){
        pick(saved.row,saved.col,{reveal:false});
      }else selection();
      if(data.truncated)say(partial.title);
      storeView();
    }

    function cancel(channel){
      const job=requests.get(channel);
      requests.delete(channel);
      if(job)job.cancel();
    }
    function request(channel,params,receive){
      cancel(channel);
      const localSlot=slot+"-"+channel;
      const args={sheet:data.sheet,stamp,...params};
      const job=options.officeRequest ? options.officeRequest(args) : {
        promise:q.rpc(channel==="find"?"sheet_find":"sheet_page",{path:entry.path,slot:localSlot,...args}),
        cancel:()=>q.rpc("preview_cancel",{slot:localSlot}).catch(()=>{}),
      };
      requests.set(channel,job);
      job.promise.then(result=>{
        if(requests.get(channel)!==job || !active())return;
        if(result?.officeStamp!==stamp || result.sheet!=null && result.sheet!==args.sheet)
          throw Error(t("工作簿已变化，请重新预览。","The workbook changed. Reopen the preview."));
        receive(result);
      }).catch(err=>{
        if(active() && requests.get(channel)===job){
          say(err.message||String(err),true);
          if(channel==="find")counter.textContent="";
        }
      }).finally(()=>{
        if(requests.get(channel)!==job)return;
        requests.delete(channel);
        if(channel==="find")pending=false;
        else stopLoading();
      });
    }
    function stopLoading(){
      busy=false;currentPage=null;
      root.classList.remove("loading-sheet");grid.removeAttribute("aria-busy");
    }
    function load(sheet,start,target){
      cancel("page");stopLoading();
      function locateTarget(){
        if(target?.row!=null)pick(target.row,target.col);
      }
      if(sheet===data.sheet && start===data.start){
        if(target?.restore)show(data,target);
        else locateTarget();
        return;
      }
      busy=true;currentPage={start,sheet};
      root.classList.add("loading-sheet");grid.setAttribute("aria-busy","true");
      request("page",{sheet,start},batch=>{
        stopLoading();
        show(batch,target?.restore?target:null);
        if(!target?.restore)locateTarget();
      });
    }
    function switchTo(i){
      if(i<0||i>=names.length)return;
      storeView();
      const saved=memory.tabs.get(i);
      if(!bar.hidden)showFind(false);
      focus();
      load(i,saved?.start||0,{...saved,restore:true});
    }
    function step(direction){
      const from=currentPage?.sheet===data.sheet?currentPage.start:data.start;
      const start=from+direction*BATCH;
      if(start>=0 && start<data.rowCount)load(data.sheet,start);
      focus();
    }
    function go(row,col){
      if(!Number.isInteger(row) || row<0 || col<0 || row>=data.rowCount || col>=data.columns || !cols.includes(col)){
        invalid();return;
      }
      focus();
      load(data.sheet,Math.floor(row/BATCH)*BATCH,{row,col});
    }
    function clearFind(){
      cancel("find");pending=false;term="";index=-1;hits=[];
      results.hidden=true;results.replaceChildren();counter.textContent="";
    }
    function selectHit(i){
      if(!hits.length)return;
      results.children[index]?.removeAttribute("aria-current");
      index=(i+hits.length)%hits.length;
      const hit=hits[index],b=results.children[index];
      b.setAttribute("aria-current","true");
      b.scrollIntoView({block:"nearest"});
      counter.textContent=(index+1)+" / "+counter.dataset.total;
      const wasWriting=document.activeElement===query;
      go(hit.row,hit.col);
      if(wasWriting)query.focus({preventScroll:true});
    }
    function find(text,direction){
      if(text===term && hits.length){selectHit(index+direction);return;}
      if(text===term && pending)return;
      clearFind();term=text;pending=true;counter.textContent="…";
      request("find",{query:term},result=>{
        hits=result.entries;
        if(!hits.length){
          counter.textContent="0";
          say(t("没有匹配的文字","No matching text"));
          return;
        }
        counter.dataset.total=String(result.total);
        if(result.limited)say(t("结果仅显示前 500 个匹配单元格。","Showing up to 500 matching cells."));
        for(const [i,hit] of hits.entries()){
          const b=node(results,"button");
          b.type="button";b.dataset.cell=address(hit.row,hit.col);
          b.dataset.sheet=String(data.sheet);
          node(b,"strong","",b.dataset.cell);
          node(b,"span","",hit.text);
          b.title=hit.text;
          b.onclick=()=>{
            selectHit(i);
            if(root.clientWidth<640)showFind(false);
          };
        }
        results.hidden=false;
        selectHit(0);
      });
    }
    locate.addEventListener("focus",()=>locate.select());
    locate.addEventListener("blur",()=>selection());
    locate.addEventListener("keydown",e=>{
      if(e.isComposing)return;
      if(e.key==="Escape"){e.preventDefault();focus();}
      if(e.key!=="Enter")return;
      e.preventDefault();
      const match=/^\$?([a-z]{1,3})\$?([1-9]\d{0,6})$/i.exec(locate.value.trim());
      if(!match){invalid();locate.select();return;}
      const col=Array.from(match[1].toUpperCase()).reduce((acc,c)=>acc*26+c.charCodeAt(0)-64,0)-1;
      go(Number(match[2])-1,col);
    });
    value.addEventListener("focus",()=>value.select());
    function selectFrom(event,extend){
      const cell=document.elementFromPoint(event.clientX,event.clientY)?.closest("td[data-cell]");
      if(!cell || !grid.contains(cell))return;
      if(pointer?.cell===cell && extend)return;
      if(pointer)pointer.cell=cell;
      pick(Number(cell.dataset.row),Number(cell.dataset.col),{extend,reveal:false});
    }
    grid.addEventListener("pointerdown",e=>{
      if(e.button!==0 || !e.isPrimary || busy || e.pointerType==="touch")return;
      focus();
      if(!e.target.closest("td[data-cell]"))return;
      e.preventDefault();
      pointer={id:e.pointerId};
      grid.setPointerCapture(e.pointerId);
      selectFrom(e,e.shiftKey);
    });
    grid.addEventListener("pointermove",e=>{
      if(pointer?.id===e.pointerId && !busy)selectFrom(e,true);
    });
    grid.addEventListener("lostpointercapture",()=>{pointer=null;});
    grid.addEventListener("scroll",()=>{
      if(!raf)raf=requestAnimationFrame(()=>{raf=0;paint();storeView();});
    });
    // Keep a visible selection in sight when a resize or search panel
    // narrows the grid. Do not follow it if the user had scrolled away.
    let previousWidth=0,previousHeight=0;
    const observer=new ResizeObserver(()=>{
      if(!active())return;
      if(body && previousWidth!==grid.clientWidth)applyWidths();
      paint();
      if(head && previousWidth && previousHeight && !pointer){
        const cell=body?.querySelector('[data-cell="'+address(head.row,head.col)+'"]');
        if(cell){
          const left=cell.offsetLeft-grid.scrollLeft;
          const top=cell.offsetTop-grid.scrollTop;
          if(left+cell.offsetWidth>0 && left<previousWidth && top+LINE>0 && top<previousHeight)
            revealCell(head);
        }
      }
      previousWidth=grid.clientWidth;previousHeight=grid.clientHeight;
    });
    observer.observe(grid);
    function move(key,extend){
      if(busy || !rows.length || !cols.length)return;
      if(!head){pick(rows[0],cols[0]);return;}
      let ri=rows.indexOf(head.row),ci=cols.indexOf(head.col);
      if(key==="arrowdown")ri+=head.rows;
      if(key==="arrowup")ri--;
      if(key==="arrowleft")ci--;
      if(key==="arrowright")ci+=head.cols;
      if(key==="home")ci=0;
      if(key==="end")ci=cols.length-1;
      if(!extend && ri===rows.length && data.more)return go(data.end,head.col);
      if(!extend && ri<0 && data.start>0)return go(data.start-1,head.col);
      pick(rows[clamp(ri,0,rows.length-1)],cols[clamp(ci,0,cols.length-1)],{extend});
    }
    function handle(e){
      const key=e.key.toLowerCase();
      if(e.ctrlKey || e.metaKey){
        if(key==="c" && !e.shiftKey){if(!e.repeat)env.copy();}
        else if(key==="home")go(0,cols[0]);
        else if(key==="end")go(data.rowCount-1,cols.at(-1));
        else return false;
      }else if(key==="pageup" || key==="pagedown")step(key==="pageup"?-1:1);
      else if(large && (key==="arrowleft" || key==="arrowright") && !root.contains(e.target))return false;
      else if(["arrowup","arrowdown","arrowleft","arrowright","home","end"].includes(key))move(key,e.shiftKey);
      else return false;
      e.preventDefault();return true;
    }
    function pause(){
      cancel("page");stopLoading();clearFind();cancelAnimationFrame(raf);raf=0;
    }
    function resume(){
      const tab=memory.sheet??0, saved=memory.tabs.get(tab);
      if(!started && (tab!==data.sheet || saved?.start))show(data);
      started=true;
      load(tab,saved?.start||0,{...saved,restore:true});
    }
    return {resume,pause,dispose(){pause();observer.disconnect();},focus,handle,copyText,find,clearFind};
  };
})();
