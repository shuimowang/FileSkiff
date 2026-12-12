// Crop coordinates refer to the oriented full-resolution image. The canvas
// is just a bounded display surface. Save always decodes the verified source.
(() => {
  "use strict";
  const { t } = window.FileSkiffI18n;
  const q = window.Qingyu;
  const clamp = (value, lo, hi) => Math.min(hi, Math.max(lo, value));
  const caption = () => t("裁剪与调整尺寸", "Crop and resize");
  const boundsError = () => t("裁剪区域超出图片范围，请重新选择。", "The crop is outside the image. Select the area again.");
  const sizes = (w,h) => w+" × "+h;

  function node(parent, tag, id, cls, text) {
    const child = document.createElement(tag);
    if (id) child.id = id;
    if (cls) child.className = cls;
    if (text != null) child.textContent = text;
    parent.append(child);
    return child;
  }
  function button(parent, id, label, fn, cls = "") {
    const control = node(parent, "button", id, cls, label);
    control.type = "button";
    control.addEventListener("click", fn);
    return control;
  }
  function icon(parent, glyph) {
    const span = node(parent, "span", "", "icon icon-"+glyph);
    span.setAttribute("aria-hidden", "true");
    return span;
  }

  function open({img, width, height, turns, flip, request, name, onSaved}) {
    if (document.getElementById("pictureEditor")) return;
    const W = turns%2 ? height : width, H = turns%2 ? width : height;
    const full = () => ({x:0, y:0, width:W, height:H});
    let area = full(), proportion = 0, locked = true, scale = 1;
    let drag = null, busy = false, output = null;
    let editedAxis = null, viewWidth = 0, viewHeight = 0;

    const dialog = node(document.body,"dialog","pictureEditor","dialog");
    dialog.setAttribute("aria-labelledby","cropTitle");
    const header = node(dialog,"header");
    node(header,"h2","cropTitle","",caption());
    const file = node(header,"bdi","","",name);
    file.title = name;
    node(header,"span","","crop-size",sizes(W,H)+" px");
    const history = [];
    let position = -1;
    const undo = button(header,"cropUndo","",()=>replay(-1));
    const redo = button(header,"cropRedo","",()=>replay(1));
    icon(undo,"ops-undo");
    icon(redo,"ops-redo");
    undo.title = t("撤销","Undo")+" (Ctrl+Z)";
    redo.title = t("重做","Redo")+" (Ctrl+Y)";
    undo.setAttribute("aria-label",undo.title);
    redo.setAttribute("aria-label",redo.title);
    undo.setAttribute("aria-keyshortcuts","Control+Z");
    redo.setAttribute("aria-keyshortcuts","Control+Y");
    const close = button(header,"cropClose","",cancel);
    icon(close,"close");
    close.title = t("关闭","Close");
    close.setAttribute("aria-label",close.title);

    const main = node(dialog,"div","","crop-layout");
    const stage = node(main,"div","cropStage");
    const surface = node(stage,"div","cropSurface");
    const sample = node(surface,"canvas","cropImage");
    // Never hold a second full-size photo just to show selection handles.
    const shrink = Math.min(1, 1920 / Math.max(W,H));
    sample.width = Math.max(1, Math.round(W*shrink));
    sample.height = Math.max(1, Math.round(H*shrink));
    const ctx = sample.getContext("2d");
    try {
      ctx.translate(sample.width/2, sample.height/2);
      ctx.scale((flip?-1:1)*sample.width/W, sample.height/H);
      ctx.rotate(turns*Math.PI/2);
      ctx.drawImage(img,-width/2,-height/2,width,height);
    } catch {
      dialog.remove();
      q.toast(t("无法载入图片。","Could not load this image."), true);
      return;
    }
    const veil = node(surface,"div","","crop-veil");
    const light = node(veil,"div");
    const box = node(surface,"div","cropSelection");
    box.tabIndex=0;
    box.setAttribute("role","group");
    const help = t("拖动边框裁剪，方向键微调，按住 Shift 每次移动 10 像素", "Drag handles to crop. Use arrows to move, or Shift+arrows for 10 px.");
    box.title=help;
    box.setAttribute("aria-label", help);
    for (const edge of ["nw","n","ne","e","se","s","sw","w"]) {
      const handle = node(box,"span","","crop-handle");
      handle.dataset.handle=edge;
    }
    const ruler = node(stage,"span","cropRuler");
    const panel = node(main,"section","","crop-options");
    const heading = node(panel,"div","","crop-heading");
    node(heading,"h3","","",t("裁剪区域","Crop area"));
    button(heading,"cropReset",t("重置","Reset"),resetAll);
    const ratio = node(panel,"select","cropRatio");
    ratio.setAttribute("aria-label", t("裁剪比例","Crop ratio"));
    for (const [id,text] of [
      ["free", t("自由裁剪","Free crop")], ["original",t("原图比例","Original ratio")],
      ...["1:1","4:3","3:2","16:9","9:16"].map(id=>[id,id.replace(":"," : ")]),
    ]) {
      const option=node(ratio,"option","","",text);
      option.value=id;
    }
    const cropGrid = node(panel,"div","","crop-grid");
    const widthLabel=t("宽度","Width"), heightLabel=t("高度","Height");
    function field(parent,id,label,min,max) {
      const wrap=node(parent,"label");
      node(wrap,"span","","",label);
      const input=node(wrap,"input",id);
      input.type="number";
      input.step="1";
      input.min=min;
      input.max=max;
      input.required=true;
      input.inputMode="numeric";
      input.autocomplete="off";
      input.addEventListener("focus",()=>input.select());
      return input;
    }
    const x=field(cropGrid,"cropX","X",0,W-1), y=field(cropGrid,"cropY","Y",0,H-1);
    const cw=field(cropGrid,"cropWidth",widthLabel,1,W), ch=field(cropGrid,"cropHeight",heightLabel,1,H);
    const group=node(panel,"div","","crop-heading output-heading");
    node(group,"h3","","",t("输出尺寸","Output size"));
    const lock=button(group,"outputLock","",toggleLock);
    const link=icon(lock,"locked");
    const label=node(lock,"span");
    const outputGrid=node(panel,"div","","crop-grid");
    const ow=field(outputGrid,"outputWidth",widthLabel,1,16384);
    const oh=field(outputGrid,"outputHeight",heightLabel,1,16384);
    const steps=node(panel,"div","","crop-scale");
    const presets = [0.25,0.5,1].map(n=>button(steps,"",n*100+"%",()=>{
      scale=n;
      editedAxis=null;
      recalc();
      validate();
      remember();
    }));
    const message=node(panel,"div","cropMessage");
    message.setAttribute("role","status");
    const footer=node(dialog,"footer");
    node(footer,"span","","",t("另存为 PNG，原图保持不变。","Saves a new PNG. The original stays unchanged."));
    const back=button(footer,"cropCancel",t("取消","Cancel"),cancel);
    const save=button(footer,"cropSave",t("另存副本","Save copy"),write,"primary");

    save.setAttribute("aria-keyshortcuts","Control+S");

    // History stores coordinates, not image buffers. One drag is one step.
    function historyButtons() {
      undo.disabled=busy || (position<=0 && !!output);
      redo.disabled=busy || position>=history.length-1;
    }
    function remember() {
      if (!output || drag || busy) return;
      const record=JSON.stringify([area.x,area.y,area.width,area.height,ratio.value,
        proportion,locked,editedAxis?.id||"",scale,output.width,output.height]);
      if (history[position]!==record) {
        history.splice(position+1, history.length, record);
        if(history.length>40)history.shift();
        position=history.length-1;
      }
      historyButtons();
    }
    function replay(delta) {
      if (busy || drag || position<0) return;
      // Reaching the end of the stack disables the focused toolbar button.
      // Move focus first so the next shortcut still reaches this dialog.
      if (document.activeElement===undo || document.activeElement===redo) {
        box.focus({preventScroll:true});
      }
      if (output) {
        remember();
        position=clamp(position+delta,0,history.length-1);
      }
      const [left,top,w,h,id,ratioValue,linkSize,axis,percent,outW,outH]=JSON.parse(history[position]);
      ratio.value=id;
      proportion=ratioValue;
      locked=linkSize;
      editedAxis=axis===ow.id?ow:axis===oh.id?oh:null;
      scale=percent;
      paintLock();
      draw({x:left,y:top,width:w,height:h});
      ow.value=outW;
      oh.value=outH;
      validate();
      historyButtons();
    }
    function recalc() {
      // A preset follows the selection. A manually chosen dimension stays
      // fixed as the crop changes. With no lock, keep both typed values.
      if (!editedAxis) {
        ow.value=Math.max(1,Math.round(area.width*scale));
        oh.value=Math.max(1,Math.round(area.height*scale));
      } else if (locked && editedAxis.validity.valid) {
        if (editedAxis===ow) oh.value=Math.max(1,Math.round(ow.valueAsNumber*area.height/area.width));
        else ow.value=Math.max(1,Math.round(oh.valueAsNumber*area.width/area.height));
      }
    }

    function paintLock() {
      label.textContent=locked?t("锁定比例","Lock ratio"):t("自由调整","Unlocked");
      link.className="icon icon-"+(locked?"locked":"unlocked");
      lock.setAttribute("aria-pressed",String(locked));
    }
    function toggleLock() {
      locked=!locked;
      paintLock();
      recalc();
      validate();
      remember();
    }
    function sizeInput(control) {
      editedAxis=control;
      recalc();
      validate();
    }
    for (const input of [ow,oh]) input.addEventListener("input",()=>sizeInput(input));

    function validCrop() {
      return [x,y,cw,ch].every(n=>n.validity.valid) &&
        x.valueAsNumber+cw.valueAsNumber<=W && y.valueAsNumber+ch.valueAsNumber<=H;
    }
    function validate() {
      const w=ow.valueAsNumber, h=oh.valueAsNumber;
      const valid=ow.validity.valid && oh.validity.valid && w*h<=16000000;
      const issue = !validCrop() ? boundsError() : !valid ?
        t("请使用正整数，每边不超过 16384 像素，合计不超过 1600 万像素。","Use whole numbers above zero, up to 16,384 px per side and 16 MP in total.") : "";
      message.textContent=issue;
      message.classList.toggle("error",!!issue);
      output=issue?null:{width:w,height:h};
      save.disabled=busy || !output;
      historyButtons();
      for(const [i,n] of [0.25,0.5,1].entries()){
        const same = Math.max(1,Math.round(area.width*n))===w && Math.max(1,Math.round(area.height*n))===h;
        presets[i].setAttribute("aria-pressed",String(same));
      }
    }

    function draw(next, fromInput=false, resetSize=false) {
      const resize=area.width!==next.width || area.height!==next.height;
      area=next;
      if(!fromInput){
        x.value=area.x; y.value=area.y; cw.value=area.width; ch.value=area.height;
      }
      for(const frame of [box,light]){
        frame.style.left=100*area.x/W+"%"; frame.style.top=100*area.y/H+"%";
        frame.style.width=100*area.width/W+"%"; frame.style.height=100*area.height/H+"%";
      }
      updateHandles();
      const size=sizes(area.width,area.height)+" px";
      if(ruler.textContent!==size)ruler.textContent=size;
      if(resize || resetSize)recalc();
      validate();
    }

    function resetAll() {
      proportion=0;
      scale=1;
      editedAxis=null;
      locked=true;
      ratio.value="free";
      paintLock();
      draw(full(),false,true);
      remember();
    }

    // Fit a ratio around the current center, moving the rectangle back
    // inside the source as necessary. Numeric fields use exact pixel units.
    ratio.addEventListener("change",()=>{
      const [a,b]=ratio.value.split(":").map(Number);
      proportion=ratio.value==="original"?W/H:a/b || 0;
      if(!proportion){draw({...area});remember();return;}
      const width=clamp(Math.round(H*proportion),1,W);
      const height=clamp(Math.round(W/proportion),1,H);
      draw({
        x:clamp(Math.round(area.x+(area.width-width)/2),0,W-width),
        y:clamp(Math.round(area.y+(area.height-height)/2),0,H-height),
        width,height,
      });
      remember();
    });
    for(const input of [x,y,cw,ch,ow,oh]) input.addEventListener("change",remember);
    for(const input of [x,y,cw,ch]){
      input.addEventListener("input",()=>{
        if(proportion && input.validity.valid){
          if(input===cw)ch.value=Math.max(1,Math.round(cw.valueAsNumber/proportion));
          if(input===ch)cw.value=Math.max(1,Math.round(ch.valueAsNumber*proportion));
        }
        if(validCrop())draw({x:x.valueAsNumber,y:y.valueAsNumber,width:cw.valueAsNumber,height:ch.valueAsNumber},true);
        else validate();
      });
    }

    function translate(origin,dx,dy){
      return {...origin,x:clamp(origin.x+dx,0,W-origin.width),y:clamp(origin.y+dy,0,H-origin.height)};
    }
    function stretch({origin:r,edge},dx,dy) {
      const west=edge.includes("w"), north=edge.includes("n");
      const horizontal=west || edge.includes("e"), vertical=north || edge.includes("s");
      const ax=west?r.x+r.width:r.x, ay=north?r.y+r.height:r.y;
      const maxW=horizontal?(west?ax:W-ax):W, maxH=vertical?(north?ay:H-ay):H;
      let width=horizontal?clamp(r.width+(west?-dx:dx),1,maxW):r.width;
      let height=vertical?clamp(r.height+(north?-dy:dy),1,maxH):r.height;
      if(proportion) {
        const byWidth=horizontal && (!vertical || Math.abs(dx)>=Math.abs(dy)*proportion);
        if (byWidth) {
          width=clamp(width,1,Math.max(1,Math.round(maxH*proportion)));
          height=clamp(Math.round(width/proportion),1,maxH);
        } else {
          height=clamp(height,1,Math.max(1,Math.round(maxW/proportion)));
          width=clamp(Math.round(height*proportion),1,maxW);
        }
      }
      return {
        x:horizontal?(west?ax-width:ax):clamp(r.x+Math.round((r.width-width)/2),0,W-width),
        y:vertical?(north?ay-height:ay):clamp(r.y+Math.round((r.height-height)/2),0,H-height),
        width,height
      };
    }
    function fit(){
      if (!dialog.open) return;
      const factor=Math.min((stage.clientWidth-48)/W,(stage.clientHeight-78)/H);
      viewWidth=Math.max(1,Math.round(W*factor));
      viewHeight=Math.max(1,Math.round(H*factor));
      surface.style.width=viewWidth+"px";
      surface.style.height=viewHeight+"px";
      updateHandles();
    }
    function updateHandles() {
      box.classList.toggle("compact",area.width*viewWidth/W<60 || area.height*viewHeight/H<60);
      box.classList.toggle("whole",area.width===W && area.height===H);
    }
    const observer=new ResizeObserver(fit);
    surface.addEventListener("pointerdown",event=>{
      if(busy || !event.isPrimary || event.button!==0 || drag)return;
      event.preventDefault();
      const edge=event.target.dataset.handle;
      const create=!edge && (!box.contains(event.target) || event.shiftKey || (area.width===W && area.height===H));
      drag={id:event.pointerId,x:event.clientX,y:event.clientY,origin:area,edge,create,
        rect:surface.getBoundingClientRect(),inputs:[x,y,cw,ch,ow,oh].map(field=>field.value)};
      surface.setPointerCapture(event.pointerId);
      surface.classList.add("adjusting");
      box.focus({preventScroll:true});
    });

    function move(event){
      if(!drag || drag.id!==event.pointerId)return;
      const {rect,edge,origin}=drag;
      if (drag.create) {
        if(Math.abs(event.clientX-drag.x)+Math.abs(event.clientY-drag.y)<3 && !drag.moved)return;
        drag.moved=true;
        // Round endpoints independently. Dragging the same rectangle in
        // reverse must yield exactly the same source pixels at fractional DPI.
        const px=v=>clamp(Math.round((v-rect.left)*W/rect.width),0,W);
        const py=v=>clamp(Math.round((v-rect.top)*H/rect.height),0,H);
        const ax=px(drag.x), ay=py(drag.y), bx=px(event.clientX), by=py(event.clientY);
        const west=bx<ax || ax===W, north=by<ay || ay===H;
        draw(stretch({
          origin:{x:ax-Number(west),y:ay-Number(north),width:1,height:1},
          edge:(north?"n":"s")+(west?"w":"e")
        }, bx-ax+(west?1:-1),by-ay+(north?1:-1)));
      }else {
        const dx=Math.round((event.clientX-drag.x)*W/rect.width);
        const dy=Math.round((event.clientY-drag.y)*H/rect.height);
        draw(edge?stretch(drag,dx,dy):translate(origin,dx,dy));
      }
    }
    surface.addEventListener("pointermove",move);
    function end(event){
      if(!drag || event.pointerId!==drag.id)return;
      if(event.type==="pointerup")move(event);
      else {
        draw(drag.origin);
        [x,y,cw,ch,ow,oh].forEach((field,i)=>field.value=drag.inputs[i]);
        validate();
      }
      surface.classList.remove("adjusting");
      drag=null;
      if(event.type==="pointerup")remember();
    }
    for(const event of ["pointerup","pointercancel","lostpointercapture"])surface.addEventListener(event,end);
    box.addEventListener("keydown",event=>{
      const delta={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[event.key];
      if(!delta || drag || event.isComposing || event.altKey || event.ctrlKey || event.metaKey)return;
      event.preventDefault();
      const step=event.shiftKey?10:1;
      draw(translate(area,delta[0]*step,delta[1]*step));
      remember();
    });

    function cancel(){ if(!busy)dialog.close(); }
    dialog.addEventListener("cancel",event=>{if(busy)event.preventDefault();});
    dialog.addEventListener("keydown",event=>{
      event.stopPropagation();
      if(event.isComposing || busy)return;
      if(drag) {
        if(event.key==="Escape") {
          event.preventDefault();
          const pointerId=drag.id;
          end({pointerId,type:"pointercancel"});
          if(surface.hasPointerCapture(pointerId))surface.releasePointerCapture(pointerId);
        }
        return;
      }
      const key=event.key.toLowerCase();
      if((event.ctrlKey || event.metaKey) && !event.altKey && (key==="z" || key==="y")){
        event.preventDefault();
        if(!event.repeat)replay(key==="y" || event.shiftKey ? 1 : -1);
        return;
      }
      if((event.key==="Enter" && event.target.tagName==="INPUT") ||
          ((event.ctrlKey || event.metaKey) && event.key.toLowerCase()==="s")){
        event.preventDefault();
        if(!event.repeat && !save.disabled)save.click();
      }
    });
    dialog.addEventListener("close",()=>{
      observer.disconnect();
      sample.width=sample.height=1;
      dialog.remove();
    },{once:true});

    async function write(){
      if(busy || drag)return;
      validate();
      if(!output)return;
      const args={...request, turns, flip};
      if(area.width!==W || area.height!==H)args.crop={...area};
      if(output.width!==area.width || output.height!==area.height)args.resize={...output};
      main.inert=busy=close.disabled=back.disabled=save.disabled=true;
      historyButtons();
      let error="";
      try {
        const destination=await q.rpc("pick_folder",{path:q.parentOf(request.path)});
        if(!destination || !dialog.open)return;
        save.textContent=t("正在保存…","Saving…");
        const result=await q.rpc("picture_export",{...args,destination});
        dialog.close();
        onSaved(result.path);
      }catch(e){ error=e.message || String(e); }
      finally {
        main.inert=busy=close.disabled=back.disabled=save.disabled=false;
        historyButtons();
        save.textContent=t("另存副本","Save copy");
        if(error){
          message.classList.add("error");
          message.textContent=error;
          message.scrollIntoView({block:"nearest"});
        }
        if(dialog.open)save.focus({preventScroll:true});
      }
    }

    resetAll();
    dialog.showModal();
    observer.observe(stage);
    fit();
    box.focus({preventScroll:true});
  }
  window.FileSkiffPictureEditor={open};
})();
