// File search filters live outside the text field. The index applies them
// before pagination, using a union within formats and intersections across rows.
(() => {
  "use strict";
  const {t, onChange} = window.FileSkiffI18n;
  const mib = 1024 ** 2, gib = 1024 ** 3;
  const formats = [
    ["document", () => t("文档","Documents"), "txt doc docx docm odt rtf md pages wps epub", "M5 2h9l5 5v15H5z M14 2v6h5 M8 12h8 M8 16h6", "#3978cd"],
    ["sheet", () => t("表格","Sheets"), "xls xlsx xlsm xlsb ods csv tsv et numbers", "M3 4h18v16H3z M3 9h18 M3 14h18 M9 9v11 M15 9v11", "#21845e"],
    ["slides", () => t("演示","Slides"), "ppt pptx pps ppsx pptm odp key dps", "M2 4h20 M4 4v13h16V4 M12 17v5 M8 22h8 M8 13l3-3 3 2 2-3", "#c76335"],
    ["pdf", () => "PDF", "pdf", "M5 2h9l5 5v15H5z M14 2v6h5 M8 17c6-9 2-9 3-5s7 5 4 3-10 2-7 2", "#ce5155"],
    ["image", () => t("图片","Images"), "jpg jpeg png webp heic heif gif avif bmp tif tiff ico svg jfif dng cr2 cr3 nef arw raf rw2 raw", "M3 4h18v16H3z M3 17l6-6 4 4 3-3 5 5 M15 9a1 1 0 1 0 2 0 1 1 0 1 0-2 0", "#2789a1"],
    ["video", () => t("视频","Videos"), "mp4 mov mkv avi m4v wmv webm flv mpg mpeg ts mts m2ts 3gp rmvb vob", "M3 5h18v14H3z M10 9l5 3-5 3z", "#7864cf"],
    ["audio", () => t("音频","Audio"), "mp3 wav flac m4a aac ogg opus wma ape alac aiff aif mid midi", "M9 17V6l11-3v12 M9 10l11-3 M9 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0 M20 15a3 3 0 1 1-6 0 3 3 0 1 1 6 0", "#b04e91"],
    ["archive", () => t("压缩包","Archives"), "zip 7z rar tar gz bz2 xz zst tgz tbz2 txz cab iso", "M3 4h18v5H3z M5 9v11h14V9 M10 13h4", "#ad771e"],
    ["install", () => t("安装包","Installers"), "exe msi msix msixbundle appx appxbundle apk apks xapk aab dmg pkg deb rpm", "M12 2l9 5v10l-9 5-9-5V7z M3 7l9 5 9-5 M12 12v10 M8 5l9 5", "#53759e"],
    ["code", () => t("代码","Code"), "js ts jsx tsx html htm css vue java cs py rs go c h cpp hpp json xml toml yaml yml sh ps1 sql php rb swift kt", "M7 6l-5 6 5 6 M17 6l5 6-5 6 M14 3l-4 18", "#258175"]
  ];
  const dateOptions = () => [
    ["",t("不限","Any")],["today",t("今天","Today")],["yesterday",t("昨天","Yesterday")],
    ["week",t("近 7 天","Last 7 days")],["month",t("近 30 天","Last 30 days")],
    ["thisMonth",t("本月","This month")],["year",t("今年","This year")]
  ];
  const sizeOptions = () => [
    ["",t("不限","Any")],["empty",t("空文件","Empty files"),0,0],
    ["small","< 1 MB",0,mib-1],["medium","1–10 MB",mib,10*mib-1],
    ["big","10–100 MB",10*mib,100*mib-1],["large","≥ 100 MB",100*mib],
    ["huge","≥ 1 GB",gib]
  ];

  // Construct local calendar dates to include the whole last day, including
  // days on which the UTC offset changes.
  function rangeFor(period, custom, now = new Date()) {
    if (!period) return {};
    const y = now.getFullYear(), m = now.getMonth(), d = now.getDate();
    const day = diff => new Date(y, m, d + diff).getTime();
    if (period === "custom") {
      const midnight = (raw, next) => {
        if (!raw) return undefined;
        const [year,month,date] = raw.split("-").map(Number);
        const result = new Date(0);
        result.setFullYear(year,month-1,date+next);
        result.setHours(0,0,0,0);
        return result.getTime();
      };
      return {modifiedFrom:midnight(custom.start,0), modifiedBefore:midnight(custom.end,1)};
    }
    const begin = {today:day(0),yesterday:day(-1),week:day(-6),month:day(-29),
      thisMonth:new Date(y,m,1).getTime(),year:new Date(y,0,1).getTime()};
    return {modifiedFrom:begin[period], modifiedBefore:period === "yesterday" ? day(0) : day(1)};
  }

  function icon(path, color) {
    const ns="http://www.w3.org/2000/svg";
    const svg=document.createElementNS(ns,"svg"), line=document.createElementNS(ns,"path");
    svg.setAttribute("viewBox","0 0 24 24");svg.setAttribute("aria-hidden","true");
    svg.style.setProperty("--tone",color);
    line.setAttribute("d",path);
    svg.append(line);return svg;
  }
  const state = () => ({kind:"",categories:new Set(),suffixes:[],exclude:[],period:"",dates:{},volume:"",size:{}});
  const emptyRange = (a,b) => !a && !b;
  const unique = terms => Array.from(new Set(terms));
  const humanRange = (lo,hi) => lo && hi ? lo+" – "+hi : (lo ? "≥ "+lo : "≤ "+hi);

  window.createSearchFilters = ({byId, el, button, glyph, change, input, getKind}) => {
    const area = byId("searchFilterArea"), panel = byId("filterChoices"), editor = byId("filterEditor");
    const toggle=byId("toggleSearchFilters"), reset=byId("resetSearchFilters");
    const summary=byId("filterSummary"), exclude=byId("filterExclude");
    summary.setAttribute("aria-live", "polite");
    const compact = matchMedia("(max-height: 650px), (max-width: 820px)");
    let selected=state(), editing="", expanded=!compact.matches, manual=false, renderedKind;
    let rows = [], groups = {}, custom = {};
    const kind = () => {
      const typed = getKind(input.value);
      return typed === "" ? selected.kind : typed;
    };
    // Keep every condition reachable without taking another row from the results.
    const strip=el("div","sf-strip");
    summary.before(strip);
    function step(direction) {
      const b=button("","icon-button");
      b.append(glyph(direction<0?"back":"forward"));
      b.setAttribute("aria-controls",summary.id);
      b.addEventListener("click",()=>summary.scrollBy(direction*Math.max(1,summary.clientWidth-40),0));
      b.hidden=true;
      return b;
    }
    const back=step(-1), forward=step(1);
    strip.append(back,summary,forward);
    function edges() {
      back.disabled=summary.scrollLeft<=1;
      forward.disabled=summary.scrollLeft+summary.clientWidth>=summary.scrollWidth-1;
    }
    function measure() {
      back.hidden=forward.hidden=summary.scrollWidth<=strip.clientWidth+1;
      edges();
    }
    new ResizeObserver(measure).observe(strip);
    summary.addEventListener("scroll",edges);
    const option = (name, key, label, onClick) => {
      const b=button(label,"sf-option");
      b.dataset[name]=key;
      b.addEventListener("click",onClick);
      return b;
    };
    function group(name,title) {
      const row=el("div","sf-group");
      row.setAttribute("role","group");row.setAttribute("aria-label",title);
      row.append(el("span","sf-key",title));
      const choices=el("div","sf-options");row.append(choices);panel.append(row);
      groups[name]=row;
      return choices;
    }
    function customButton(parent,key,label) {
      const b=button(label,"sf-option sf-custom");
      b.dataset.edit=key;
      b.setAttribute("aria-controls","filterEditor");
      b.setAttribute("aria-label",parent.parentElement.getAttribute("aria-label")+" · "+label);
      b.append(glyph("down"));
      b.addEventListener("click",()=>edit(key));
      parent.append(b);custom[key]=b;
    }
    function build() {
      dismiss();panel.replaceChildren();rows=[];groups={};custom={};
      back.title=t("上一项","Previous");
      forward.title=t("下一项","Next");
      for (const b of [back,forward]) b.setAttribute("aria-label",b.title);
      toggle.replaceChildren(glyph("filter"),el("span","",t("筛选","Filters")),el("b","sf-number"),glyph("down"));
      toggle.setAttribute("aria-label",t("筛选","Filters"));
      reset.textContent=t("清空筛选","Reset filters");
      exclude.replaceChildren(glyph("sf-exclude"),el("span","",t("排除词","Exclude")));
      area.setAttribute("aria-label",t("筛选","Filters"));
      const types=group("format",t("文件类型","File type"));
      for(const [key,label,extensions,path,color] of formats){
        const b=option("format",key,label(),()=>{
          if(selected.categories.has(key))selected.categories.delete(key);
          else selected.categories.add(key);
          commit();
        });
        b.prepend(icon(path,color));
        b.title=extensions.split(" ").join(" · ");
        types.append(b);rows.push({name:"format",key,b});
      }
      customButton(types,"suffix",t("扩展名","Extensions"));
      for(const [name,title,items] of [
        ["period",t("修改时间","Modified"),dateOptions()],
        ["volume",t("文件大小","File size"),sizeOptions()]
      ]){
        const choices=group(name,title);
        for(const [key,label] of items){
          const b=option(name,key,label,()=>{
            selected[name]=selected[name]===key ? "" : key;
            commit();
          });
          choices.append(b);
          rows.push({name,key,b});
        }
        customButton(choices,name,t("自定义","Custom"));
      }
      sync(true);
    }

    function payload() {
      const result={};
      const current=kind();
      if(current)result.kind=current.slice(0,-1);
      if(current!=="folder:"){
        const extensions=selected.suffixes.slice();
        for(const [key,,list] of formats)if(selected.categories.has(key))extensions.push(...list.split(" "));
        if(extensions.length)result.extensions=unique(extensions);
        if(selected.volume){
          const [, ,min,max]=sizeOptions().find(item=>item[0]===selected.volume)||[];
          const bounds=selected.volume==="custom" ? selected.size : {minBytes:min,maxBytes:max};
          if(bounds.minBytes!=null)result.minBytes=bounds.minBytes;
          if(bounds.maxBytes!=null)result.maxBytes=bounds.maxBytes;
        }
      }
      if(selected.period) Object.assign(result,rangeFor(selected.period,selected.dates));
      if(selected.exclude.length)result.excludeWords=selected.exclude.slice();
      return result;
    }
    function canReset() {
      // A typed file:/folder: clause survives resetting the point-and-click filters.
      return Boolean(selected.period || selected.exclude.length ||
        (selected.kind && getKind(input.value)==="") ||
        (kind()!=="folder:" && (selected.categories.size || selected.suffixes.length || selected.volume)));
    }

    function sync(force = false) {
      const current=kind();
      if (!force && current === renderedKind) return;
      renderedKind = current;
      const onlyFolders=current==="folder:";
      for(const b of byId("searchPanel").querySelectorAll("[data-kind]")){
        b.setAttribute("aria-pressed",String(current===b.dataset.kind));
      }
      for(const {name,key,b} of rows){
        b.setAttribute("aria-pressed",String(name==="format" ? selected.categories.has(key) : selected[name]===key));
      }
      for(const name of ["format","volume"]){
        groups[name].classList.toggle("paused",onlyFolders);
        for(const b of groups[name].querySelectorAll("button"))b.disabled=onlyFolders;
      }
      for(const [name,b] of Object.entries(custom)) {
        b.setAttribute("aria-pressed",String(name==="suffix" ? selected.suffixes.length>0 : selected[name]==="custom"));
        b.setAttribute("aria-expanded",String(editing===name));
      }
      exclude.setAttribute("aria-pressed",String(!!selected.exclude.length));
      exclude.setAttribute("aria-expanded",String(editing==="exclude"));
      toggle.setAttribute("aria-expanded",String(expanded));
      panel.hidden=!expanded;
      let count=0;
      summary.replaceChildren();
      function tag(label,remove,paused=false) {
        const b=button(label,"sf-tag");
        const text=el("span","",label);
        b.replaceChildren(text,glyph("close"));
        b.classList.toggle("paused",paused);
        b.title=t("移除筛选","Remove filter")+" · "+label;
        b.setAttribute("aria-label",b.title);
        b.addEventListener("click",()=>{remove();commit();});
        summary.append(b);count++;
      }
      for(const [key,label] of formats)if(selected.categories.has(key))
        tag(label(),()=>selected.categories.delete(key),onlyFolders);
      for(const suffix of selected.suffixes)
        tag("."+suffix,()=>{selected.suffixes=selected.suffixes.filter(s=>s!==suffix);},onlyFolders);
      if(selected.period){
        const label=selected.period==="custom" ? humanRange(selected.dates.start,selected.dates.end) :
          dateOptions().find(row=>row[0]===selected.period)[1];
        tag(label,()=>{selected.period="";});
      }
      if(selected.volume){
        const {lo,hi,unit}=selected.size;
        const label=selected.volume==="custom" ? humanRange(lo,hi)+" "+unit :
          sizeOptions().find(row=>row[0]===selected.volume)[1];
        tag(label,()=>{selected.volume="";},onlyFolders);
      }
      for(const word of selected.exclude)
        tag(t("排除","Exclude word")+" "+word,()=>{selected.exclude=selected.exclude.filter(s=>s!==word);});
      const badge=toggle.querySelector("b");
      badge.hidden=!count;badge.textContent=count;
      reset.hidden=!count && !selected.kind;
      if(!count)summary.append(el("span","sf-hint",onlyFolders
        ? t("搜索文件夹时，文件类型和大小筛选暂停。","File type and size filters are paused for folders.")
        : t("类型可多选，其他条件同时生效。","Choose one or more types, then narrow by date and size.")));
      byId("filterOverview").hidden=!expanded&&!count&&!selected.kind&&!editing;
      byId("fileFilterPause").textContent=t("仅在搜索文件时生效","Applies to files only");
      byId("fileFilterPause").hidden=!onlyFolders||!count||
        !(selected.categories.size||selected.suffixes.length||selected.volume);
      requestAnimationFrame(measure);
    }

    function dismiss() {
      if(!manual)expanded=!compact.matches;
      editing="";editor.hidden=true;editor.onsubmit=null;editor.replaceChildren();
    }
    function commit() {
      dismiss();sync(true);area.scrollTop=0;change();input.focus({preventScroll:true});
    }
    function edit(name) {
      if(editing===name) {dismiss();sync(true);input.focus();return;}
      dismiss();editing=name;
      if(name!=="exclude")expanded=true;
      const controls=el("div","sf-fields"),error=el("span","sf-error");
      editor.setAttribute("aria-label",name==="exclude"?exclude.textContent:custom[name].getAttribute("aria-label"));
      error.setAttribute("role","alert");
      const box=(id,type,label,value="")=>{
        const field=el("input");field.type=type;field.id=id;field.value=value;
        field.placeholder=label;field.setAttribute("aria-label",label);
        field.autocomplete="off";
        controls.append(field);return field;
      };
      let read;
      if(name==="suffix"||name==="exclude"){
        const suffix=name==="suffix";
        const field=box(suffix?"sfSuffix":"sfExclude","text",suffix?
          t("例如 psd、dwg、svg","e.g. psd, dwg, svg"):t("排除文件名中的词，用逗号分隔","Exclude words in names, separated by commas"),
          (suffix?selected.suffixes:selected.exclude).join(", "));
        field.maxLength=1024;
        read=()=>{
          const terms=unique(field.value.split(suffix ? /[\s,，;；|、]+/u : /[,，;；、]+/u)
            .map(value=>suffix?value.replace(/^\*?\./,"").toLowerCase():value.trim()).filter(Boolean));
          if(terms.length>32 || terms.some(value=>value.length>255||/[\u0000-\u001f]/.test(value)))return fail(t("最多 32 项，每项不超过 255 个字符。","Use up to 32 entries of 255 characters each."));
          if(suffix&&terms.some(ext=>/[./\\:*?"<>|]/.test(ext)))return fail(t("请输入扩展名，例如 pdf、png。","Enter extensions such as pdf, png."));
          if(suffix)selected.suffixes=terms;
          else selected.exclude=terms;
          return true;
        };
      } else if(name==="period"){
        const a=box("sfStart","date",t("开始日期","Start date"),selected.dates.start);
        controls.append(el("span","sf-to","–"));
        const b=box("sfEnd","date",t("结束日期","End date"),selected.dates.end);
        for(const f of [a,b]){f.min="0001-01-01";f.max="9999-12-31";}
        read=()=>{
          if(!a.validity.valid||!b.validity.valid||emptyRange(a.value,b.value)||(a.value&&b.value&&a.value>b.value))
            return fail(t("请填写有效日期，结束日期不能早于开始日期。","Enter valid dates in chronological order."));
          selected.dates={start:a.value,end:b.value};selected.period="custom";return true;
        };
      } else {
        const a=box("sfMin","number",t("最小值","Minimum"),selected.size.lo);
        controls.append(el("span","sf-to","–"));
        const b=box("sfMax","number",t("最大值","Maximum"),selected.size.hi);
        for(const f of [a,b]){f.min="0";f.step="any";}
        const unit=el("select");unit.id="sfUnit";unit.setAttribute("aria-label",t("单位","Unit"));
        for(const key of ["B","KB","MB","GB","TB"])unit.append(new Option(key,key));
        unit.value=selected.size.unit||"MB";controls.append(unit);
        read=()=>{
          const factor=1024**unit.selectedIndex;
          const minBytes=a.value?Math.ceil(Number(a.value)*factor):undefined;
          const maxBytes=b.value?Math.floor(Number(b.value)*factor):undefined;
          if(!a.validity.valid||!b.validity.valid||emptyRange(a.value,b.value)||
              [minBytes,maxBytes].some(n=>n!=null&&(!Number.isSafeInteger(n)||n<0))||minBytes>maxBytes)
            return fail(t("请填写有效大小，最大值不能小于最小值。","Enter a valid size range, smallest first."));
          selected.size={lo:a.value,hi:b.value,unit:unit.value,minBytes,maxBytes};selected.volume="custom";return true;
        };
      }
      const fail=message=>{error.textContent=message;return false;};
      const apply=button(t("应用","Apply"),"tool-button sf-apply");
      apply.type="submit";apply.id="sfApply";
      const cancel=button(t("取消","Cancel"),"tool-button");
      cancel.addEventListener("click",()=>{dismiss();sync(true);input.focus();});
      editor.onsubmit=event=>{event.preventDefault();if(read())commit();};
      editor.replaceChildren(controls,apply,cancel,error);
      editor.hidden=false;
      sync(true);
      controls.firstElementChild.focus();editor.scrollIntoView({block:"nearest"});
    }

    function togglePanel(){
      manual=true;
      dismiss();expanded=!expanded;sync(true);
      area.scrollTop=0;
      input.focus({preventScroll:true});
    }
    function resetAll(){selected=state();commit();}
    compact.addEventListener("change",()=>{
      if(manual || editing)return;
      expanded=!compact.matches;
      sync(true);
    });
    toggle.addEventListener("click",togglePanel);
    reset.addEventListener("click",resetAll);
    exclude.addEventListener("click",()=>edit("exclude"));
    build();
    onChange(build);
    return {
      payload, sync, canReset, resetAll, dismiss(){dismiss();sync(true);},
      setKind(value){selected.kind=value;dismiss();sync(true);},
      escape(){
        if(!editing)return false;
        dismiss();sync(true);input.focus({preventScroll:true});return true;
      }
    };
  };
})();
