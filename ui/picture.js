(() => {
  "use strict";
  const {t} = window.FileSkiffI18n;
  const q = window.Qingyu;
  const svg = "http://www.w3.org/2000/svg";
  const shapes = {
    minus: "M5 12h14", plus: "M5 12h14M12 5v14",
    fit: "M8 3H3v5M16 3h5v5M3 16v5h5M21 16v5h-5M7 8h10v8H7z",
    right: "M20.5 10A8.5 8.5 0 1 0 20 16M20.5 4.5V10H15",
    left: "M3.5 10A8.5 8.5 0 1 1 4 16M3.5 4.5V10H9",
    mirror: "M12 3v3m0 4v4m0 4v3M8.5 5v14h-6zM15.5 5v14h6z",
    reset: "M3 4v6h6M3.5 9.5A8.5 8.5 0 1 1 5 17M12 7v5l3 2",
    expand: "M9 4H4v5m11-5h5v5M4 15v5h5m6 0h5v-5M4 4l5 5m11-5-5 5M4 20l5-5m11 5-5-5",
    crop: "M6 2v14a2 2 0 0 0 2 2h14M2 6h14a2 2 0 0 1 2 2v14M21 3l-9 9",
    copy: "M15 5V3H3v12h2M8 8h13v13H8zM8 18l4-4 4 4 2-2 3 3M17 12h.1",
    export: "M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5",
  };
  const sessions = new Set();
  const adjustments = new Map();
  const backgrounds = ["auto","grid","dark","light"];
  let backdrop = 0;

  function el(tag,cls,text) {
    const node = document.createElement(tag);
    node.className = cls;
    if (text) node.textContent = text;
    return node;
  }
  function button(id,label,fn,key) {
    const b = el("button","picture-button");
    b.type = "button";
    b.dataset.picture = id;
    b.title = label + (key ? " (" + key + ")" : "");
    b.setAttribute("aria-label",label);
    if (shapes[id]) {
      const icon = document.createElementNS(svg,"svg");
      icon.setAttribute("viewBox","0 0 24 24");
      icon.setAttribute("aria-hidden","true");
      const path = document.createElementNS(svg,"path");
      path.setAttribute("d",shapes[id]);
      icon.append(path);
      b.append(icon);
    }
    b.addEventListener("click",fn);
    return b;
  }

  function mount(host,data,entry,expanded,notify) {
    const root = el("div","picture-viewer");
    const large = expanded || host.classList.contains("archive-large-preview");
    const dialog = host.closest("#quickLook");
    if (large) root.classList.add("picture-large");
    const viewport = el("div","preview-image-zone picture-stage");
    const img = el("img","picture-image");
    img.alt = entry?.name || "";
    img.draggable = false;
    img.decoding = "async";
    const info = el("span","picture-label");
    const tools = el("div","picture-tools");
    tools.setAttribute("role","group");
    tools.setAttribute("aria-label",t("图片工具","Image tools"));
    const group = (...buttons) => {
      const section = el("div","picture-group");
      section.append(...buttons);
      tools.append(section);
    };
    const local = data.kind === "image" && entry?.path && data.pictureStamp;
    const request = local && {path:entry.path, stamp:data.pictureStamp, page:data.page || 0};
    const slot = expanded ? "quick-pixels" : "pane-pixels";
    const key = local ? JSON.stringify(request) : null;
    let {turns,flip} = adjustments.get(key) || {turns:0,flip:false};
    let scale = 1, fitMode = true, offsetX = 0, offsetY = 0, drag;
    let vw = 0, vh = 0, width = 0, height = 0, full = false;
    let minScale, maxScale, fitScale, actual;
    let disposed = false, decoding = false, fetching = false, failed = false;
    let ticket = 0, frame = 0, idle = 0;
    if(!dialog) {
      viewport.tabIndex=0;
      viewport.setAttribute("aria-label", img.alt || t("图片","Image"));
      viewport.addEventListener("keydown",event=>{
        if(!event.defaultPrevented && !event.isComposing && !event.ctrlKey && !event.metaKey && !event.altKey && handle(event)) event.stopPropagation();
      });
    }
    const live = () => !disposed && root.isConnected;
    const show = (msg,error) => {
      if (!live()) { q.toast(msg,error); return; }
      if (host.closest("dialog") && !dialog) {
        status.textContent = msg;
        status.hidden = false;
        clearTimeout(ticket);
        ticket = setTimeout(()=>status.hidden=true,3200);
      } else notify(msg,error);
    };
    const originalTooLarge=!!entry?.path && data.kind==="image" && !local &&
      (data.width*data.height>16000000 || data.width>16384 || data.height>16384);
    const smaller=button("minus",t("缩小","Zoom out"),()=>zoom(scale/1.25), "−");
    const larger=button("plus",t("放大","Zoom in"),()=>zoom(scale*1.25), "+");
    const gauge=button("actual",t("按实际像素查看","View at actual pixels"),()=>zoom(actual),"1");
    gauge.textContent="100%";
    const fit=button("fit",t("适合窗口","Fit to window"),()=>restore(false),"0");
    const left=button("left",t("向左旋转 90°","Rotate left 90°"),()=>rotate(-1),"Shift+R");
    const right=button("right",t("向右旋转 90°","Rotate right 90°"),()=>rotate(1),"R");
    const mirror=button("mirror",t("水平翻转","Flip horizontally"),()=>{
      flip = !flip;
      offsetX = -offsetX;
      remember();
    },"H");
    const reset=button("reset",t("重置视图和方向","Reset view and orientation"),()=>restore(true));
    const bg=button("background",t("切换背景","Cycle background"),()=>{
      backdrop=(backdrop+1)%backgrounds.length;
      for(const session of sessions) session.background();
    },"B");
    bg.append(el("span","picture-swatch"));
    const maximize=button("expand",t("放大预览窗口","Expand preview window"),()=>{
      if (dialog) maximize.setAttribute("aria-pressed",String(dialog.classList.toggle("picture-wide")));
    },"F");
    if (dialog) maximize.setAttribute("aria-pressed",String(dialog.classList.contains("picture-wide")));
    const crop=button("crop",t("裁剪与调整尺寸","Crop and resize"),editPicture,"C");
    crop.disabled=true;
    const copy=button("copy",t("复制图片","Copy image"),copyImage);
    copy.disabled=true;
    const save=button("export",t("另存 PNG 副本","Save PNG copy"),saveCopy);
    save.append(el("span","",t("另存副本","Save copy")));
    save.title=t("选择目录，另存当前画面为 PNG，不含照片元数据","Choose a folder to save the current frame as PNG without photo metadata");
    const status=el("span","picture-status");
    status.hidden=true;
    status.setAttribute("role","status");
    if (originalTooLarge) {
      save.disabled=true;
      save.title=t("超过 1600 万像素或单边 16384 像素，仅供预览","Preview only above 16 MP or 16,384 pixels per side");
      save.setAttribute("aria-label",save.title);
    }
    group(smaller,gauge,larger,fit);
    group(left,right,mirror,reset);
    group(bg,...(dialog?[maximize]:[]),...(local?[copy,crop]:[]),...(local||originalTooLarge?[save]:[]));
    viewport.append(img,info,status);
    root.append(viewport,tools);
    host.append(root);
    const session = {key,background:()=>viewport.dataset.background=backgrounds[backdrop],
      sync:(turn,flipped)=>{
        turns=turn; flip=flipped;
        fitMode=true;offsetX=offsetY=0;
        paint();
      }
    };
    session.background();
    sessions.add(session);

    function remember() {
      if(key) {
        adjustments.delete(key);
        if(turns || flip) adjustments.set(key,{turns,flip});
        if(adjustments.size>32) adjustments.delete(adjustments.keys().next().value);
        for(const other of sessions) if(other!==session && other.key===key) other.sync(turns,flip);
      }
      paint();
    }
    function rotate(direction) {
      turns=(turns+(flip?-direction:direction)+4)%4;
      [offsetX,offsetY]=[-direction*offsetY,direction*offsetX];
      remember();
    }
    function restore(orientation) {
      fitMode=true;
      offsetX=offsetY=0;
      if (orientation) {turns=0;flip=false;remember();}
      else paint();
    }
    function zoom(requested,point) {
      if (!width || !Number.isFinite(requested)) return;
      const newScale=Math.min(maxScale,Math.max(minScale,requested));
      const rect=viewport.getBoundingClientRect();
      const x=point ? point.clientX-rect.left-vw/2 : 0;
      const y=point ? point.clientY-rect.top-vh/2 : 0;
      offsetX=x-(x-offsetX)*newScale/scale;
      offsetY=y-(y-offsetY)*newScale/scale;
      fitMode=false;
      scale=newScale;
      paint();
    }
    function paint() {
      if (!live() || !width || !height || !vw || !vh) return;
      const swapped=turns%2!==0;
      const w=swapped?height:width, h=swapped?width:height;
      // A 100% pixel maps to one physical display pixel, including at 125% DPI.
      actual=1/(window.devicePixelRatio||1);
      fitScale=Math.min(vw/w,vh/h,actual);
      minScale=Math.min(actual/10,fitScale);
      maxScale=Math.max(8*actual,Math.min(64*actual,Math.min(vw/w,vh/h)*2));
      if (fitMode) scale=fitScale;
      else scale=Math.max(minScale,Math.min(maxScale,scale));
      const limitX=Math.max(0,(w*scale-vw)/2), limitY=Math.max(0,(h*scale-vh)/2);
      offsetX=Math.max(-limitX,Math.min(limitX,offsetX));
      offsetY=Math.max(-limitY,Math.min(limitY,offsetY));
      img.style.transform="translate(-50%, -50%) translate("+offsetX+"px,"+offsetY+"px) scale("+
        (flip?-scale:scale)+","+scale+") rotate("+turns*90+"deg)";
      gauge.textContent=Math.max(1,Math.round(scale/actual*100))+"%";
      smaller.disabled=scale<=minScale;
      larger.disabled=scale>=maxScale;
      mirror.setAttribute("aria-pressed",String(flip));
      fit.setAttribute("aria-pressed",String(fitMode));
      gauge.setAttribute("aria-pressed",String(!fitMode && Math.abs(scale-actual)<.00001));
      reset.disabled=!turns && !flip && fitMode;
      viewport.classList.toggle("zoomed",limitX>.25 || limitY>.25);
      const displayedTurns=flip?(4-turns)%4:turns;
      const angle=displayedTurns ? " · "+displayedTurns*90+"°" : "";
      const dim=swapped ? [data.height,data.width] : [data.width,data.height];
      const limited=!full && scale/actual>img.naturalWidth/width+.001;
      info.textContent=(dim[0]?dim.join(" × "):w+" × "+h) + angle +
        (limited ? " · "+t("缩略预览","Reduced preview"):"");
      if (local && !full && !fitMode && !fetching && !failed && limited && !idle) {
        idle=setTimeout(()=>{idle=0;if(!fitMode && live())fetchDetail();},100);
      }
    }
    function dimensions(){
      const rect=viewport.getBoundingClientRect();
      vw=rect.width; vh=rect.height;
      paint();
    }
    async function fetchDetail() {
      fetching=true;
      viewport.classList.add("fetching");
      let token;
      try {
        token=await q.rpc("picture_detail",{...request,slot});
        if(!live() || fitMode)return;
        const sample=new Image();
        sample.src=token.uri;
        await sample.decode();
        if(!live())return;
        if(sample.naturalWidth!==width || sample.naturalHeight!==height) throw new Error(t("无法载入图片。","Could not load this image."));
        // Keep the existing image visible until the replacement is ready.
        decoding=true;
        img.src=sample.src;
        await img.decode();
        full=true;
      } catch (err) {
        if(live()) {
          failed=true;
          if(decoding && !img.naturalWidth)img.src=data.uri;
          show(err.message,true);
        }
      } finally {
        if(token?.uri)q.rpc("preview_release_media",{uri:token.uri}).catch(()=>{});
        fetching=decoding=false;
        viewport.classList.remove("fetching");
        paint();
      }
    }
    function editPicture() {
      if (!live() || !local || crop.disabled || save.disabled || !width || !height) return;
      window.FileSkiffPictureEditor.open({
        img, width, height, turns, flip, name:entry.name, request, onSaved:path=>{
          show(t("已保存副本","Copy saved")+" · "+path);
        }
      });
    }
    let copying=false;
    async function copyImage(){
      if (!local || copy.disabled || !live()) return;
      copy.disabled=copying=true;
      copy.setAttribute("aria-busy","true");
      try {
        await q.rpc("picture_copy",{...request,turns,flip,slot:"picture-copy"});
        if (live()) show(t("已复制图片","Image copied"));
      } catch(error) {
        if (live()) show(error.message,true);
      } finally {
        copy.disabled=copying=false;
        copy.removeAttribute("aria-busy");
      }
    }
    async function saveCopy(){
      if (!local || save.disabled) return;
      const options={...request,turns,flip};
      save.disabled=true;
      try {
        const destination=await q.rpc("pick_folder",{path:q.parentOf(entry.path)});
        if(!destination || !live())return;
        const result=await q.rpc("picture_export",{...options,destination});
        show(t("已保存副本","Copy saved")+" · "+result.path);
      } catch(err){ show(err.message,true); }
      finally { save.disabled=false; }
    }
    const observer = new ResizeObserver(dimensions);
    observer.observe(viewport);
    viewport.title=t("滚轮缩放，双击切换实际像素与适合窗口，放大后拖动","Scroll to zoom, double-click for actual pixels or fit, drag to pan");
    viewport.addEventListener("wheel",event=>{
      if(!event.deltaY || !width)return;
      event.preventDefault();
      zoom(scale*(event.deltaY<0?1.18:1/1.18),event);
    },{passive:false});
    viewport.addEventListener("dblclick",event=>{
      if(fitMode)zoom(Math.abs(scale-actual)<.00001?2*actual:actual,event);
      else restore(false);
    });
    viewport.addEventListener("pointerdown",event=>{
      if(!event.isPrimary || event.button!==0 || !viewport.classList.contains("zoomed"))return;
      drag={id:event.pointerId,x:event.clientX-offsetX,y:event.clientY-offsetY};
      viewport.setPointerCapture(event.pointerId);
    });
    viewport.addEventListener("pointermove",event=>{
      if(!drag || drag.id!==event.pointerId)return;
      offsetX=event.clientX-drag.x;offsetY=event.clientY-drag.y;
      if(!frame)frame=requestAnimationFrame(()=>{frame=0;paint();});
    });
    const stop=()=>drag=null;
    viewport.addEventListener("lostpointercapture",stop);
    viewport.addEventListener("pointerup",stop);
    viewport.addEventListener("pointercancel",stop);
    // Mouse actions shouldn't steal the list's Space and arrow shortcuts.
    tools.addEventListener("mousedown",event=>{
      event.preventDefault();
      if(!dialog && !host.closest("dialog"))viewport.focus({preventScroll:true});
    });
    tools.addEventListener("keydown",event=>{
      if(!dialog && !event.ctrlKey && !event.altKey && !event.metaKey && handle(event)) event.stopPropagation();
    });
    function handle(event){
      const code=event.key.toLowerCase();
      let control;
      switch(code){
        case "r": control=event.shiftKey?left:right; break;
        case "h": control=mirror;break;
        case "b": control=bg;break;
        case "c": if(local) control=crop;break;
        case "1": control=gauge;break;
        case "0": control=fit;break;
        case "-": control=smaller;break;
        case "+": case "=": control=larger;break;
        case "f": if(dialog)control=maximize;break;
      }
      if (!control)return false;
      event.preventDefault();
      if(!event.repeat || control===smaller || control===larger)control.click();
      return true;
    }
    img.addEventListener("load",()=>{
      if (!live() || width) return;
      width=data.width||img.naturalWidth;
      height=data.height||img.naturalHeight;
      full=width===img.naturalWidth && height===img.naturalHeight;
      copy.disabled=crop.disabled=!local;
      img.style.width=width+"px"; img.style.height=height+"px";
      root.style.setProperty("--ratio",width+"/"+height);
      if (!full && !local)gauge.title=t("按原图尺寸放大，清晰度受预览分辨率限制","Original dimensions at reduced preview resolution");
      dimensions();
      root.classList.add("ready");
    });
    img.addEventListener("error",()=>{
      if (!live() || decoding)return;
      tools.hidden=true;
      viewport.replaceChildren(el("p","preview-note",t("无法解码此图像。","Could not decode this image.")));
    });
    img.src=data.uri;
    return {handle,dispose(){
      disposed=true;
      clearTimeout(ticket);clearTimeout(idle);cancelAnimationFrame(frame);
      sessions.delete(session);
      observer.disconnect();
      if(fetching)q.rpc("preview_cancel",{slot}).catch(()=>{});
      if(copying)q.rpc("preview_cancel",{slot:"picture-copy"}).catch(()=>{});
      img.removeAttribute("src");
    }};
  }
  window.FileSkiffPicture={mount};
})();
