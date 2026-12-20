// A slide is drawn using point coordinates. The whole page scales together,
// while the optional text column keeps the UI's readable font size.
(() => {
  "use strict";
  const q = window.Qingyu, {t} = window.FileSkiffI18n;
  const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
  const numeric = (value, fallback = 0) => Number.isFinite(value) ? value : fallback;
  const paint = (value, fallback = "transparent") => /^#[a-f\d]{6}$/i.test(value) ? value : fallback;
  const pos = value => clamp(numeric(value), -100000, 100000) + "px";
  const sessions = new WeakMap();
  const keyOf = entry => JSON.stringify([entry.path, entry.size, entry.modified ?? entry.modifiedUnixMs]);
  let current;
  const pageFor = entry => entry?.path && current?.key === keyOf(entry) ? current.page : 0;
  const icons = {
    prev:"M15 5l-7 7 7 7", next:"M9 5l7 7-7 7",
    plus:"M5 12h14M12 5v14", minus:"M5 12h14",
    text:"M4 5h16M4 10h12M4 15h16M4 20h10",
    copy:"M9 9h11v12H9zM5 15H3V3h11v2",
    expand:"M4 9V4h5M15 4h5v5M4 15v5h5M15 20h5v-5M4 4l5 5m11-5-5 5M4 20l5-5m11 5-5-5"
  };
  function node(parent, tag, cls, text) {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text != null) el.textContent = text;
    parent.append(el);
    return el;
  }
  function control(parent, id, title, action, key) {
    const b = node(parent, "button", "office-button");
    b.type = "button";
    b.dataset.slide = id;
    b.title = title + (key ? " (" + key + ")" : "");
    b.setAttribute("aria-label", title);
    if (icons[id]) {
      const ns = "http://www.w3.org/2000/svg";
      const svg = document.createElementNS(ns, "svg"), path = document.createElementNS(ns, "path");
      svg.setAttribute("viewBox", "0 0 24 24");
      svg.setAttribute("aria-hidden", "true");
      path.setAttribute("d", icons[id]);
      svg.append(path);
      b.append(svg);
    }
    b.addEventListener("click", action);
    return b;
  }

  function drawLayer(page, item, missingImage) {
    const shape = node(page, "div", "slide-shape");
    const w = numeric(item.w), h = numeric(item.h);
    const width = Math.max(0, w), height = Math.max(0, h);
    Object.assign(shape.style, {
      left:pos(item.x), top:pos(item.y), width:pos(width), height:pos(height),
      transform:"rotate(" + numeric(item.rotation) % 360 + "deg)"
    });
    if (item.kind === "image") {
      // Only decoded, re-encoded image parts from the preview worker are usable.
      if (!item.src?.startsWith("data:image/png;base64,")) {
        missingImage();
        return;
      }
      const picture = node(shape, "img");
      picture.alt = item.alt || "";
      picture.draggable = false;
      picture.decoding = "async";
      picture.onerror = () => { picture.hidden = true; missingImage(); };
      const [l,u,r,b] = (item.crop || []).map(v => clamp(numeric(v), -100, 100));
      if (100-l-r >= 1 && 100-u-b >= 1) {
        Object.assign(picture.style, {
          width:10000/(100-l-r)+"%", height:10000/(100-u-b)+"%",
          left:-100*l/(100-l-r)+"%", top:-100*u/(100-u-b)+"%"
        });
      }
      picture.style.transform = "scale(" + (item.flipH ? -1 : 1) + "," + (item.flipV ? -1 : 1) + ")";
      picture.src = item.src;
      return;
    }
    const weight = clamp(numeric(item.strokeWidth, 1), .25, 100);
    if (item.shape === "line") {
      const angle = Math.atan2(item.flipV ? -height : height, item.flipH ? -width : width);
      shape.style.overflow = "visible";
      const line = node(shape, "div", "slide-line");
      Object.assign(line.style, {
        left:pos(item.flipH ? width : 0), top:pos((item.flipV ? height : 0) - weight/2),
        width:pos(Math.hypot(width,height)), height:pos(weight), background:paint(item.stroke,paint(item.fill)),
        transform:"rotate(" + angle + "rad)"
      });
      return;
    }
    shape.style.backgroundColor = paint(item.fill);
    if (item.shape === "ellipse") shape.style.borderRadius = "50%";
    else if (item.shape === "roundRect") shape.style.borderRadius = pos(Math.min(width, height)/6);
    if (item.stroke) shape.style.boxShadow = "inset 0 0 0 " + pos(weight) + " " + paint(item.stroke);
    if (!item.paragraphs?.length) return;
    shape.style.justifyContent = item.vAlign === "middle" ? "center" : item.vAlign === "bottom" ? "flex-end" : "flex-start";
    shape.style.padding = [3.6,7.2,3.6,7.2].map((n,i) => pos(Math.max(0,numeric(item.padding?.[i],n)))).join(" ");
    for (const p of item.paragraphs) {
      const line = node(shape, "div", "slide-paragraph");
      if (p.align === "right" || p.align === "center") line.style.textAlign = p.align;
      for (const part of p.runs || []) {
        const span = node(line, "span", "", part.text);
        span.style.fontSize = pos(clamp(numeric(part.size,18),1,1024));
        span.style.color = paint(part.color, "#14171b");
        if (part.bold) span.style.fontWeight = "bold";
        if (part.italic) span.style.fontStyle = "italic";
        if (part.underline) span.style.textDecoration = "underline";
      }
    }
  }

  function mount(host, data, entry, options = {}) {
    const dialog = host.closest("#quickLook");
    const large = !!options.expanded || host.classList.contains("archive-large-preview");
    const inline = !large && !options.officeRequest;
    const key = options.officeKey || keyOf(entry);
    const id = JSON.stringify([key, data.officeStamp, data.pageCount]);
    const old = sessions.get(host);
    const state = old?.id === id ? old : {id, zoom:1, text:!large};
    sessions.set(host, state);
    const {page, pageCount} = data;
    const origin = {key,page};
    if (inline) current = origin;
    const width = clamp(numeric(data.width,720),1,20000);
    const height = clamp(numeric(data.height,405),1,20000);
    const items = data.items || [];
    const root = node(host, "section", "office-reader slides-reader " + (large ? "office-large" : "office-mini"));
    root.setAttribute("aria-label", entry.name);
    root.style.setProperty("--slide-ratio", width + " / " + height);
    const tools = node(root,"div","office-toolbar slides-toolbar");
    const pages = node(tools,"div","office-leading");
    const prev = control(pages,"prev",t("上一页","Previous page"),()=>go(page-1),"PageUp");
    const number = node(pages,"input","slides-page");
    number.inputMode = "numeric";
    number.autocomplete = "off";
    number.maxLength = String(pageCount).length;
    number.value = String(page+1);
    number.style.width = Math.max(4,String(pageCount).length+2) + "ch";
    number.setAttribute("aria-label",t("跳转到页码","Go to page"));
    number.title = t("输入页码，按 Enter 跳转","Enter a page number and press Enter");
    node(pages, "span", "office-counter", "/ " + pageCount);
    const next = control(pages,"next",t("下一页","Next page"),()=>go(page+1),"PageDown");
    prev.disabled = !options.onPage || page === 0;
    next.disabled = !options.onPage || page+1 >= pageCount;
    number.disabled = pageCount <= 1 || !options.onPage;
    const toolsRight = node(tools,"div","office-actions");
    const minus = control(toolsRight,"minus",t("缩小","Zoom out"),()=>zoom(state.zoom/1.25),"−");
    const fit = control(toolsRight,"fit",t("适合整页","Fit page"),()=>zoom(1),"0");
    const plus = control(toolsRight,"plus",t("放大","Zoom in"),()=>zoom(state.zoom*1.25),"+");
    const textButton = control(toolsRight,"text",t("本页文字","Page text"),()=>toggleText(!state.text));
    const expand = dialog && control(toolsRight,"expand",t("放大预览窗口","Expand preview window"),toggleExpand,"F");
    expand?.setAttribute("aria-pressed",String(dialog.classList.contains("picture-wide")));
    const body = node(root, "div", "slides-body");
    const stage = node(body, "div", "slides-stage");
    stage.tabIndex = 0;
    stage.setAttribute("aria-label",t("第 {n} 页","Page {n}", {n:page+1}));
    const frame = node(stage,"div","slide-frame");
    const paper = node(frame, "div", "slide-paper");
    paper.style.width = width+"px"; paper.style.height = height+"px";
    paper.style.backgroundColor = paint(data.background, "#ffffff");
    // The transcript is independent of slide zoom. This is also a readable
    // alternative for very small lettering or unsupported presentation effects.
    const textRows = [];
    for (const item of items) {
      for (const p of item.paragraphs || []) {
        const value = (p.runs || []).map(part=>part.text).join("").trim();
        if (value) textRows.push(value);
      }
    }
    const text = node(body,"section","slides-text");
    const title = node(text,"div","slides-text-head",t("本页文字","Page text"));
    control(title,"copy",t("复制本页文字","Copy page text"),copy);
    const content = node(text,"div","slides-transcript");
    content.tabIndex = 0;
    for (const row of textRows) node(content,"div","slides-line",row);
    const warning = node(root,"div","slides-warning");
    warning.hidden = true;
    let pending = false, disposed = false, noticeTimer;
    const notice = node(root,"div","office-notice");
    notice.hidden = true;
    notice.setAttribute("role","status");
    function say(message,error = false) {
      if (disposed) return;
      clearTimeout(noticeTimer);
      notice.hidden = false;
      notice.classList.toggle("error",error);
      notice.textContent = message;
      noticeTimer = setTimeout(()=>{notice.hidden=true;},error?4500:1800);
    }
    function partial() {
      if (disposed) return;
      warning.hidden = false;
      warning.textContent = t("此页为简化预览，部分内容未显示。","This is a simplified preview. Some slide content is missing.");
    }
    if (data.truncated || data.omittedImages) partial();
    if (!items.length) {
      const blank = node(stage,"div","slides-empty",t("此页没有可预览的内容。","No content to preview on this slide."));
      frame.hidden = true;
      blank.setAttribute("role","status");
      warning.hidden = true;
    }
    for (const item of items) drawLayer(paper,item,partial);
    function toggleText(show) {
      if (!textRows.length) { textButton.hidden = true; show = false; }
      else state.text = show;
      text.hidden = !show;
      textButton.setAttribute("aria-pressed",String(show));
      body.classList.toggle("slides-with-text",show);
    }
    function toggleExpand() {
      if (!dialog) return;
      expand.setAttribute("aria-pressed",String(dialog.classList.toggle("picture-wide")));
    }
    async function copy() {
      try {
        await q.rpc("copy_text",{text:textRows.join("\r\n")});
        say(t("已复制本页文字","Page text copied"));
      } catch(error) { say(error.message,true); }
    }
    function fitPage() {
      if (disposed || !items.length) return;
      const w = Math.max(1, stage.clientWidth - 24), h = Math.max(1, stage.clientHeight - 24);
      const scale = Math.min(w/width,h/height) * state.zoom;
      frame.style.width = Math.floor(width*scale) + "px";
      frame.style.height = Math.floor(height*scale) + "px";
      paper.style.transform = "scale(" + scale + ")";
      fit.textContent = Math.round(state.zoom*100)+"%";
      minus.disabled = state.zoom<=1;
      plus.disabled = state.zoom>=6;
    }
    function zoom(value) {
      const x = (stage.scrollLeft+stage.clientWidth/2)/stage.scrollWidth;
      const y = (stage.scrollTop+stage.clientHeight/2)/stage.scrollHeight;
      state.zoom = clamp(value,1,6);
      fitPage();
      stage.scrollLeft = x*stage.scrollWidth-stage.clientWidth/2;
      stage.scrollTop = y*stage.scrollHeight-stage.clientHeight/2;
    }
    function go(index) {
      number.value = String(page+1);
      if (!options.onPage || disposed || pending || index === page || index<0 || index>=pageCount) return;
      pending = true;
      state.restoreFocus = root.contains(document.activeElement);
      root.setAttribute("aria-busy","true");
      root.classList.add("slides-loading");
      try {
        Promise.resolve(options.onPage(index)).catch(failed);
      } catch(error) { failed(error); }
      function failed(error) {
        if (disposed) return;
        pending = false;
        root.removeAttribute("aria-busy");
        root.classList.remove("slides-loading");
        say(error.message||String(error),true);
      }
    }
    function handle(event) {
      if (disposed || event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey) return false;
      const key = event.key;
      if (event.target===number) {
        if (key==="Enter" || key==="Escape") {
          event.preventDefault();
          if (key==="Enter" && /^\d+$/.test(number.value)) go(Number(number.value)-1);
          number.value=String(page+1);
          stage.focus({preventScroll:true});
        }
        return true;
      }
      if (event.target.closest("input,textarea,select")) return false;
      let action;
      if (key==="PageUp") action = ()=>go(page-1);
      else if (key==="PageDown") action = ()=>go(page+1);
      else if (key==="+" || key==="=") action = ()=>zoom(state.zoom*1.25);
      else if (key==="-") action = ()=>zoom(state.zoom/1.25);
      else if (key==="0") action = ()=>zoom(1);
      else if (key.toLowerCase()==="f" && dialog) action=toggleExpand;
      else if (inline && key==="Escape") action=()=>q.activePane()?.viewport?.focus({preventScroll:true});
      else if (inline && key===" " && !event.target.closest("button")) action=()=>window.QingyuPreview.show(entry);
      if (!action) return false;
      event.preventDefault();
      if (!event.repeat) action();
      return true;
    }
    number.addEventListener("focus",()=>number.select());
    number.addEventListener("blur",()=>{number.value=String(page+1);});
    tools.addEventListener("mousedown",event=>{
      if (event.target.closest("button")) {event.preventDefault(); stage.focus({preventScroll:true});}
    });
    root.addEventListener("keydown",event=>{ if(handle(event)||inline) event.stopPropagation(); });
    stage.addEventListener("dblclick",()=>zoom(state.zoom===1 ? 2 : 1));
    stage.addEventListener("wheel",event=>{
      if (!event.ctrlKey) return;
      event.preventDefault();
      zoom(state.zoom*(event.deltaY>0 ? .8 : 1.25));
    },{passive:false});
    toggleText(state.text);
    if (!items.length) minus.hidden=fit.hidden=plus.hidden=true;
    const observer = new ResizeObserver(fitPage);
    observer.observe(stage);
    fitPage();
    if (state.restoreFocus) {
      state.restoreFocus = false;
      if (document.activeElement===document.body || document.activeElement===host || document.activeElement===dialog)
        stage.focus({preventScroll:true});
    }
    return {
      handle,
      dispose() {
        disposed=true;
        clearTimeout(noticeTimer);
        observer.disconnect();
        if (current===origin) current=null;
      }
    };
  }
  window.FileSkiffSlides = {mount,pageFor};
})();
