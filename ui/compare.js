(() => {
  "use strict";
  const q=window.Qingyu;
  const {t,onChange}=window.FileSkiffI18n;
  function node(parent,tag,cls,text){
    const n=document.createElement(tag);
    if(cls)n.className=cls;
    if(text!=null)n.textContent=text;
    parent.append(n);
    return n;
  }
  function id(n,key){n.id="compare"+key;return n;}
  function button(parent,key,text,click,cls=""){
    const b=id(node(parent,"button",cls,text),key);
    b.type="button";
    b.addEventListener("click",click);
    return b;
  }
  function glyph(parent,name){
    const g=node(parent,"span","icon icon-"+name);
    g.setAttribute("aria-hidden","true");
  }
  const trigger=document.createElement("button");
  trigger.id="compareButton";trigger.className="tool-button";trigger.type="button";
  trigger.setAttribute("aria-haspopup","dialog");
  trigger.addEventListener("click",open);
  document.querySelector('[data-action="split"]').after(trigger);
  function label(){
    trigger.title=t("比较左右文件夹","Compare left and right folders");
    trigger.setAttribute("aria-label",trigger.title);
    trigger.replaceChildren();
    glyph(trigger,"compare");
    node(trigger,"span","",t("比较","Compare"));
  }
  function update(){trigger.hidden=!q.currentTab()?.split;}
  window.FileSkiffCompare={update};
  label();update();onChange(label);

  function open(){
    const tab=q.currentTab();
    if(!tab?.split || q.searchOpen() || document.querySelector("dialog:modal"))return;
    const roots=[tab.left.path,tab.right.path];
    const rpc=(action,args={})=>q.rpc("compare",{action,...args});
    let session=null,job="",poll=0,sequence=0,queryTimer=0,verifying=false,stopping=false;
    let filter="all",dir="ltr",page=null,plan=null,receipt=null,localOffset=0;
    const selected=new Set(),checks=new Map();
    const modal=id(node(document.body,"dialog","dialog compare-dialog"),"Dialog");
    modal.setAttribute("aria-labelledby","compareTitle");
    const header=node(modal,"header","cmp-head");
    glyph(header,"compare");
    const title=id(node(header,"h2","",t("文件夹比较","Compare folders")),"Title");
    const tools=node(header,"div","cmp-tools");
    const verify=button(tools,"Content","",()=>scan(!verifying));
    const refresh=button(tools,"Refresh","",()=>scan(verifying));
    glyph(refresh,"refresh");
    refresh.title=t("重新比较","Compare again");refresh.setAttribute("aria-label",refresh.title);
    const close=button(header,"Close","",exit,"cmp-close");
    glyph(close,"close");close.title=t("关闭","Close");close.setAttribute("aria-label",close.title);
    const pair=node(modal,"div","cmp-pair");
    function folder(i){
      const b=button(pair,i?"Right":"Left","",()=>choose(i),"cmp-location");
      glyph(b,"folder");
      const text=node(b,"div");
      node(text,"small","",i?t("右侧文件夹","Right folder"):t("左侧文件夹","Left folder"));
      const name=node(text,"bdi");
      const paint=()=>{
        const leaf=q.basename(roots[i]);
        const other=q.basename(roots[1-i]);
        name.textContent=leaf.toLowerCase()===other.toLowerCase()?roots[i]:leaf;
        b.title=roots[i];
      };
      paint();
      async function choose(i){
        if(job || !["ready","error"].includes(phase()))return;
        try{
          const value=await q.rpc("pick_folder",{path:roots[i]});
          if(!value || !modal.open || q.same(value,roots[i]))return;
          roots[i]=value;
          left.paint();right.paint();
          scan(verifying);
        }catch(e){showNote(e.message,true);}
      }
      return {button:b,paint};
    }
    const left=folder(0);
    const arrows=node(pair,"div","cmp-direction");
    const toRight=button(arrows,"ToRight",t("左 → 右","L → R"),()=>direction("ltr"));
    const toLeft=button(arrows,"ToLeft",t("右 → 左","R → L"),()=>direction("rtl"));
    const right=folder(1);
    for(const location of [left,right])glyph(location.button,"forward");
    const filters=node(modal,"div","cmp-filters");
    const pills=node(filters,"div","cmp-pills");
    const labels={
      all:t("全部","All"),left:t("仅左侧","Left only"),right:t("仅右侧","Right only"),
      different:t("不同","Different"),pending:t("待核对","Unchecked"),
      same:t("相同","Same"),blocked:t("无法同步","Blocked")
    };
    const statusText={
      ...labels, time:t("时间不同","Times differ"),unverified:t("未核对内容","Not verified"),
      conflict:t("名称冲突","Conflict")
    };
    const groups={};
    for(const [key,name] of Object.entries(labels)){
      const b=button(pills,"Filter-"+key,name,()=>{filter=key;loadPage(0);});
      b.dataset.filter=key;
      groups[key]={button:b,count:node(b,"span","cmp-count")};
    }
    const query=id(node(filters,"input","cmp-query"),"Query");
    query.type="search";query.maxLength=160;query.autocomplete="off";
    query.placeholder=t("筛选相对路径","Filter by path");
    query.setAttribute("aria-label",query.placeholder);
    query.addEventListener("input",()=>{
      clearTimeout(queryTimer);
      if(!["ready","loading"].includes(phase()))return;
      setPhase("loading");++sequence;
      queryTimer=setTimeout(()=>loadPage(0),115);
    });
    const note=node(modal,"div","cmp-note");
    note.setAttribute("role","status");
    const headers=node(modal,"div","cmp-columns cmp-grid");
    const all=id(node(headers,"input"),"All");all.type="checkbox";
    all.title=t("选中筛选范围内所有可同步项","Select all eligible items matching this filter");
    all.setAttribute("aria-label",all.title);
    node(headers,"span","",t("名称和位置","Name and location"));
    const lHead=node(headers,"span");
    const stateHead=node(headers,"span");
    const rHead=node(headers,"span");
    const list=id(node(modal,"div","cmp-list"),"List");
    list.tabIndex=0;
    list.setAttribute("aria-label",title.textContent);
    const footer=node(modal,"footer","cmp-footer");
    const info=node(footer,"div","cmp-summary");
    const pager=node(footer,"div","cmp-pages");
    const previous=button(pager,"Prev","",()=>paginate(-1));
    glyph(previous,"back");previous.title=t("上一页","Previous page");
    const range=node(pager,"span");
    const next=button(pager,"Next","",()=>paginate(1));
    glyph(next,"forward");next.title=t("下一页","Next page");
    const clear=button(footer,"Clear",t("清除选择","Clear selection"),()=>{selected.clear();selection();},"cmp-clear");
    const policy=id(node(footer,"select"),"Policy");
    policy.title=t("同名文件处理方式","Existing files");policy.setAttribute("aria-label",policy.title);
    for(const [value,text] of [
      ["new",t("仅补缺失项","Missing only")],
      ["keepBoth",t("同名保留两份","Keep both")],
      ["update",t("更新并保留旧版","Update and keep old")],
    ])node(policy,"option","",text).value=value;
    policy.addEventListener("change",()=>{selected.clear();loadPage(0);});
    const review=button(footer,"Review",t("预览同步","Review sync"),preview,"primary");
    const back=button(footer,"Back",t("返回选择","Back"),()=>{plan=null;loadPage(page.offset);});
    const apply=button(footer,"Apply",t("开始同步","Start sync"),sync,"primary");
    const cancel=button(footer,"Cancel",t("取消","Cancel"),stop);
    const finish=button(footer,"Finish",t("完成","Done"),exit,"primary");
    const phase=()=>modal.dataset.phase;
    const format=new Intl.DateTimeFormat(document.documentElement.lang,{year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit",hour12:false});
    function showNote(text,error=false){
      note.textContent=text;
      note.classList.toggle("error",error);
    }
    function setPhase(stage){
      modal.dataset.phase=stage;
      title.textContent=stage==="review"?t("预览同步","Review sync"):
        stage==="done"?t("同步结果","Sync results"):t("文件夹比较","Compare folders");
      const active=["ready","loading"].includes(stage), loading=stage==="loading";
      const waiting=["scanning","copying"].includes(stage);
      const readOnly=stage==="review" || stage==="done";
      filters.hidden=!active;
      headers.hidden=!(active || readOnly);
      all.hidden=!active;
      all.disabled=loading;
      list.inert=loading;
      tools.hidden=waiting || stage==="review";
      verify.hidden=stage!=="ready" && !loading;
      verify.disabled=loading;
      refresh.disabled=loading;
      refresh.replaceChildren();glyph(refresh,"refresh");
      if(stage==="done" || stage==="error")node(refresh,"span","",refresh.title);
      verify.textContent=verifying?t("快速比较","Quick compare"):t("核对文件内容","Compare contents");
      for(const b of [toLeft,toRight,left.button,right.button])b.disabled=!active && stage!=="error";
      toLeft.setAttribute("aria-pressed",String(dir==="rtl"));
      toRight.setAttribute("aria-pressed",String(dir==="ltr"));
      close.disabled=waiting;
      cancel.hidden=!waiting;cancel.disabled=stopping;
      finish.hidden=stage!=="done" && stage!=="error";
      review.hidden=policy.hidden=!active;
      // Keep keyboard focus as the user moves through the policies.
      policy.disabled=!active;
      back.hidden=apply.hidden=stage!=="review";
      clear.hidden=!active || !selected.size;
      review.disabled=loading || !selected.size;
      pager.hidden=true;
      if(!active)info.textContent="";
      if(waiting || stage==="error")list.replaceChildren();
    }
    function direction(value){
      if(!["ready","loading","error"].includes(phase()) || value===dir)return;
      dir=value;selected.clear();
      if(session)loadPage(0);
      else setPhase("error");
    }
    function release(){
      if(session)rpc("release",{session:session.session}).catch(()=>{});
      session=null;
    }
    function exit(){
      if(job){stop();return;}
      modal.close();
    }
    modal.addEventListener("cancel",event=>{
      event.preventDefault();
      if(job)stop();
      else if(plan)back.click();
      else if(query.value && phase()==="ready"){query.value="";loadPage(0);}
      else exit();
    });
    modal.addEventListener("close",()=>{
      ++sequence;clearTimeout(queryTimer);clearTimeout(poll);
      release();modal.remove();
    },{once:true});
    modal.addEventListener("keydown",event=>{
      if(event.defaultPrevented || event.isComposing)return;
      if(event.key==="Escape" && query.value && ["ready","loading"].includes(phase())){
        event.preventDefault();query.value="";loadPage(0);return;
      }
      if(phase()!=="ready")return;
      if(event.ctrlKey && event.key.toLowerCase()==="f"){
        event.preventDefault();query.focus();query.select();
      }
      if(event.ctrlKey && event.key.toLowerCase()==="a" && event.target!==query && event.target!==policy){
        event.preventDefault();if(!all.disabled){all.checked=true;all.dispatchEvent(new Event("change"));}
      }
    });
    function stop(){
      if(!job || stopping)return;
      stopping=cancel.disabled=true;
      cancel.textContent=t("正在取消…","Cancelling…");
      rpc("cancel",{job}).catch(e=>{stopping=cancel.disabled=false;showNote(e.message,true);});
    }
    async function run(action,args){
      const key=Array.from(crypto.getRandomValues(new Uint32Array(3))).join("-");
      stopping=false;job=key;cancel.textContent=t("取消","Cancel");
      const scanning=action==="scan";
      setPhase(scanning?"scanning":"copying");
      cancel.focus({preventScroll:true});
      const caption=scanning?(verifying?t("正在核对文件内容…","Comparing contents…"):t("正在比较文件夹…","Comparing folders…")):t("正在同步…","Syncing…");
      showNote("");
      const progress=node(list,"div","cmp-progress");
      node(progress,"span","cmp-spinner");
      node(progress,"strong","",caption);
      const current=node(progress,"bdi");
      async function tick(){
        if(job!==key)return;
        try{
          const s=await rpc("status",{job:key});
          if(job===key && s.active){
            current.textContent=s.current;
            info.textContent=(scanning?String(s.processed):s.processed+" / "+plan.count)+" · "+q.formatSize(s.bytes);
          }
        }catch{ /* Progress is best effort and never resubmits a task. */ }
        if(job===key)poll=setTimeout(tick,160);
      }
      poll=setTimeout(tick,100);
      try{return await rpc(action,{...args,job:key});}
      finally{clearTimeout(poll);job="";stopping=false;}
    }
    function failure(e){
      plan=null;
      setPhase("error");showNote("");
      refresh.focus({preventScroll:true});
      node(list,"div","cmp-empty",e.message||String(e));
    }
    async function scan(content){
      if(job)return;
      release();selected.clear();clearTimeout(queryTimer);
      verifying=content;receipt=plan=page=null;
      const token=++sequence;
      filter="all";query.value="";policy.value="new";
      try{
        const data=await run("scan",{left:roots[0],right:roots[1],content,hidden:!!q.state.prefs.showHidden,system:!!q.state.prefs.showProtected});
        if(token!==sequence || !modal.open){rpc("release",{session:data.session}).catch(()=>{});return;}
        session=data;
        for(const [key,g] of Object.entries(groups)){
          g.count.textContent=key==="all"?session.total:session.counts[key]||0;
        }
        await loadPage(0);
      }catch(e){if(sequence===token && modal.open)failure(e);}
    }
    function fileLabel(parent,path){
      const name=node(parent,"div","cmp-name");
      const full=path.replaceAll("/","\\");
      const split=full.lastIndexOf("\\");
      node(name,"bdi","",full.slice(split+1));
      if(split>=0)node(name,"bdi","cmp-sub",full.slice(0,split));
      name.title=path;
    }
    function meta(parent,item,empty){
      const cell=node(parent,"div","cmp-meta");
      if(!item){node(cell,"span","cmp-absent","—");return;}
      node(cell,"span","",item.directory?(empty?t("空文件夹","Empty folder"):t("文件夹","Folder")):q.formatSize(item.size));
      const date=new Date(item.modified);
      if(!Number.isNaN(date.getTime())){
        node(cell,"span","cmp-sub",format.format(date));
        cell.title=(item.directory?"":item.size.toLocaleString()+" B · ")+date.toLocaleString(document.documentElement.lang);
      }
    }
    function row(frag,item,view){
      const choose=view==="ready",done=view==="done";
      const line=node(frag,choose?"label":"div","compare-row cmp-grid");
      line.dataset.id=item.id;
      line.dataset.status=done?(item.ok?"same":"blocked"):item.status;
      line.dataset.path=item.path;
      if(choose){
        const box=node(line,"input");
        box.type="checkbox";box.disabled=!item.eligible;
        box.setAttribute("aria-label",item.path);
        box.addEventListener("change",()=>{
          if(box.checked && selected.size>=page.maxSelection){
            box.checked=false;sayLimit();return;
          }
          if(box.checked)selected.add(item.id);else selected.delete(item.id);
          selection();
        });
        checks.set(item.id,box);
      }
      fileLabel(line,item.path);
      if(done){
        const text=item.ok?item.output:item.error;
        const result=node(line,"div","cmp-outcome");
        node(result,"strong",item.ok?"cmp-ok":"cmp-bad",item.ok?t("已复制","Copied"):t("未完成","Incomplete"));
        node(result,"bdi","",text);
        if(item.retained)node(result,"bdi","",t("保留的旧文件","Previous version")+" · "+item.retained);
        result.title=[text,item.retained].filter(Boolean).join("\n");
      }else{
        const oneSide=item.status==="left" || item.status==="right";
        meta(line,item.left,oneSide);
        const action=dir==="ltr"?"→":"←";
        const status=choose?statusText[item.status]:action+" "+
          (item.status!=="different"?t("新增","Add"):policy.value==="keepBoth"?t("保留两份","Keep both"):t("更新","Update"));
        const tag=node(line,"span","cmp-tag",status);
        tag.title=item.reason||status;
        meta(line,item.right,oneSide);
        if(item.reason)line.title=item.reason;
        if(!choose && item.left && item.right){
          const newer=dir==="ltr"?item.left.modified<item.right.modified:item.left.modified>item.right.modified;
          if(newer)line.classList.add("newer-destination");
        }
      }
    }
    function render(entries,offset,total,view){
      checks.clear();
      const frag=document.createDocumentFragment();
      if(!entries.length && view==="done")node(frag,"div","cmp-empty",t("已取消","Cancelled"));
      else if(!entries.length)node(frag,"div","cmp-empty",total===0 && session?.total===0?
        t("这两个文件夹中没有可比较的项目。","No items to compare in these folders."):
        t("没有符合条件的项目","No matching items"));
      for(const item of entries)row(frag,item,view);
      list.replaceChildren(frag);
      list.scrollTop=0;
      const done=view==="done";
      lHead.textContent=done?t("结果","Result"):t("左侧","Left");
      rHead.textContent=done?"":t("右侧","Right");
      stateHead.textContent=done?"":view==="review"?t("操作","Action"):t("比较结果","Comparison");
      pager.hidden=total<=page.size;
      previous.disabled=offset<=0;next.disabled=offset+entries.length>=total;
      range.textContent=(offset+1)+"–"+(offset+entries.length)+" / "+total;
    }
    function sayLimit(){
      showNote(t("选择的项目过多，请筛选后分批同步。","Too many items selected. Filter the list and sync in smaller batches."),true);
    }
    function explain(){
      if(filter==="blocked")return showNote(t("冲突、链接或无法核验的项目不会同步。","Conflicts, links and unverified items are excluded from sync."));
      if(!verifying && (session.counts.pending||0)>0)
        return showNote(t("快速比较只看大小和时间。点击「核对文件内容」后，才会标出内容相同的文件。","Quick comparison uses size and time. Compare contents to confirm matching files."));
      if(policy.value==="new" && session.counts.different)
        return showNote(t("当前仅补缺失项。要选择不同的同名文件，请更改下方的处理方式。","Only missing items can be selected. Change the policy below to include different files."));
      showNote(verifying?t("已核对同名文件的内容。同步前会再次检查文件身份。","File contents compared. Identities are checked again before sync."):
        t("按当前隐藏文件设置比较子目录。不会删除任何项目。","Subfolders follow the current visibility settings. Nothing will be deleted."));
    }
    function selection(){
      if(!page || phase()!=="ready")return;
      for(const [i,box] of checks)box.checked=selected.has(i);
      const matches=page.selectable.reduce((n,id)=>n+Number(selected.has(id)),0);
      all.disabled=!page.eligible;
      all.checked=matches>0 && matches===page.eligible;
      all.indeterminate=matches>0 && !all.checked;
      clear.hidden=!selected.size;
      review.disabled=!selected.size;
      info.textContent=t("已选 {n} 项","Selected {n}",{n:selected.size});
      if(selected.size>matches)info.textContent+=" · "+t("筛选外 {n} 项","{n} outside filter",{n:selected.size-matches});
      info.title=info.textContent;
    }
    all.addEventListener("change",()=>{
      if(!page || phase()!=="ready")return;
      const ids=page.selectable;
      if(all.checked && (page.eligible>page.maxSelection || selected.size+ids.filter(i=>!selected.has(i)).length>page.maxSelection)){
        sayLimit();selection();return;
      }
      if(all.checked)for(const i of ids)selected.add(i);
      else for(const i of ids)selected.delete(i);
      explain();selection();
    });
    function criteria(){
      return {session:session.session,dir,policy:policy.value};
    }
    async function loadPage(offset){
      if(!session || job)return;
      clearTimeout(queryTimer);
      const ticket=++sequence;
      setPhase("loading");
      for(const [key,g] of Object.entries(groups))g.button.setAttribute("aria-pressed",String(key===filter));
      try{
        const result=await rpc("page",{...criteria(),filter,query:query.value,offset});
        if(ticket!==sequence || !modal.open)return;
        page=result;
        setPhase("ready");
        render(page.entries,page.offset,page.total,"ready");
        explain();selection();
        // A hidden toolbar button can return focus to BODY during a scan.
        if(!modal.contains(document.activeElement) || document.activeElement===cancel)list.focus({preventScroll:true});
      }catch(e){if(ticket===sequence)failure(e);}
    }
    function paginate(step){
      if(phase()==="ready")return loadPage(page.offset+step*page.size);
      const items=plan?.entries||receipt?.entries;
      if(!items)return;
      localOffset=Math.max(0,localOffset+step*page.size);
      render(items.slice(localOffset,localOffset+page.size),localOffset,items.length,phase());
    }
    async function preview(){
      if(phase()!=="ready"||!selected.size)return;
      const ticket=++sequence;
      setPhase("planning");list.inert=true;
      showNote(t("正在生成同步清单…","Preparing the sync plan…"));
      try{
        const result=await rpc("plan",{...criteria(),ids:[...selected]});
        if(!modal.open || sequence!==ticket)return;
        plan=result;
        setPhase("review");
        localOffset=0;paginate(0);
        const target=dir==="ltr"?1:0;
        info.textContent=t("共 {n} 项","{n} items",{n:plan.count})+" · "+q.formatSize(plan.bytes);
        let summary=roots[1-target]+"  →  "+roots[target]+"\n";
        if(!plan.existing)summary+=t("仅添加缺失的项目，不修改目标目录中已有的文件。","Add missing items only. Existing files stay in place.");
        else if(policy.value==="keepBoth")summary+=t("保留原文件，同名副本自动编号。","Originals stay in place. New copies get a number.");
        else {
          summary+=t("将更新 {n} 个同名文件，旧版以编号文件保留在原目录。","Update {n} files. Previous versions stay in the same folder with numbered names.",{n:plan.existing});
          if(plan.newer)summary+=" "+t("其中 {n} 个目标文件较新。","{n} destination files are newer.",{n:plan.newer});
        }
        showNote(summary,plan.existing>0 && policy.value==="update");
        // Never focus the commit action as a side effect of Enter.
        back.focus({preventScroll:true});
      }catch(e){if(ticket===sequence){setPhase("ready");selection();showNote(e.message,true);}}
    }
    async function sync(){
      if(phase()!=="review" || !plan || job)return;
      try{
        const result=await run("sync",{session:session.session,plan:plan.plan});
        receipt=result;plan=null;session=null;
        setPhase("done");
        localOffset=0;paginate(0);
        const text=t("已完成 {done}/{total} 项","Completed {done} of {total}",{done:result.completed,total:result.total});
        info.textContent=text;
        showNote((result.cancelled?t("已取消","Cancelled")+" · ":"")+text+
          (result.failed?" · "+t("失败 {n} 项","Failed {n}",{n:result.failed}):"")+
          " · "+t("重新比较可查看最新差异。","Compare again to see the latest changes."),!!result.failed);
        finish.focus({preventScroll:true});
      }catch(e){failure(e);}
      finally{q.refresh(true).catch(e=>q.toast(e.message,true));}
    }
    modal.showModal();scan(false);
  }
})();
