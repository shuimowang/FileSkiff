(() => {
  "use strict";
  window.FileSkiffWord=(env,data)=>{
    const {node,t,button,root,work,leading,active,memory,large,counter,say}=env;
    const outlineButton=button(leading,"outline",t("文档目录","Document outline"),()=>showOutline(outline.hidden));
    button(leading,"minus",t("缩小","Zoom out"),()=>resize(-1),"−");
    const gauge=button(leading,"zoom",t("重置缩放","Reset zoom"),()=>resize(0),"0");
    button(leading,"plus",t("放大","Zoom in"),()=>resize(1),"+");
    const outline=node(work,"nav","word-outline");
    const scroll=node(work,"div","word-scroll");
    scroll.tabIndex=0;
    scroll.setAttribute("aria-label",t("文档正文","Document body"));
    const paper=node(scroll,"article","word-paper");
    const blocks=[], paragraphs=[], chapters=[], plain=[];
    let list=null,zoom=100,frame=0,chapter=-1,restoredTop=-1;
    let matches=[],marks=[],index=-1,term="",limited=false;
    function focus(){scroll.focus({preventScroll:true});}
    function showOutline(show){
      outline.hidden=!show || !chapters.length;
      outlineButton.setAttribute("aria-pressed",String(!outline.hidden));
      if(!show)focus();
    }
    function addChapter(block,level){
      const n=chapters.length;
      const link=node(outline,"button","",block.textContent.trim().slice(0,128));
      link.type="button";link.title=link.textContent;
      link.style.paddingInlineStart=10+Math.min(level-1,3)*12+"px";
      link.onclick=()=>{
        if(root.clientWidth<740)showOutline(false);
        focus();
        scroll.scrollTop=block.offsetTop+paper.offsetTop-16;
        activeChapter(n);
      };
      chapters.push({block,link});
    }
    function run(parent,part){
      let span=parent;
      if(part.bold)span=node(span,"strong");
      if(part.italic)span=node(span,"em");
      if(part.underline)span=node(span,"u");
      span.append(document.createTextNode(part.text));
    }
    for(const block of data.entries){
      if(!block.list)list=null;
      if(block.kind==="paragraph"){
        if(block.list && !list)list=node(paper,"ul");
        const level=Number.isInteger(block.level) && block.level>=1 && block.level<=6 ? block.level:0;
        const el=node(list||paper,block.list?"li":level?"h"+level:"p");
        if(block.align==="center")el.classList.add("centered");
        for(const item of block.runs)run(el,item);
        paragraphs.push(el);
        blocks.push(el);
        plain.push((block.list?"• ":"")+el.textContent);
        if(level && el.textContent.trim())addChapter(el,level);
      }else if(block.kind==="table"){
        const container=node(paper,"div","word-table");
        const table=node(container,"table");
        for(const row of block.rows){
          const tr=node(table,"tr");
          for(const cell of row)paragraphs.push(node(tr,"td","",cell));
          plain.push(row.join("\t"));
        }
        blocks.push(container);
      }else if(block.kind==="image" && block.uri.startsWith("data:image/png;base64,")){
        const img=node(paper,"img");
        img.alt=block.alt||"";
        img.decoding="async";img.draggable=false;
        // Reserve the decoded thumbnail's aspect ratio before scroll restoration.
        try{
          const head=atob(block.uri.slice(22,54)),bytes=Uint8Array.from(head,c=>c.charCodeAt(0));
          const info=new DataView(bytes.buffer);
          const w=info.getUint32(16),h=info.getUint32(20);
          if(w && h){img.style.aspectRatio=w+"/"+h;img.style.width="min(100%, "+w+"px)";}
        }catch{ /* Failed images can still show their alternative text. */ }
        img.src=block.uri;
        blocks.push(img);
      }
    }
    if(!blocks.length)node(paper,"p","office-empty",t("文档中没有可提取的正文。","No text could be extracted from this document."));
    outlineButton.disabled=!chapters.length;
    outline.hidden=!large || root.clientWidth<820 || !chapters.length;
    outlineButton.setAttribute("aria-pressed",String(!outline.hidden));
    if(data.truncated || data.omittedImages){
      const notes=[];
      if(data.truncated)notes.push(t("预览已截断，部分内容未显示。","Preview truncated. Some content is not shown."));
      if(data.omittedImages)notes.push(t("未显示 {n} 张图片","Images omitted: {n}",{n:data.omittedImages}));
      node(paper,"div","word-end",notes.join(" · "));
    }
    function activeChapter(i){
      if(i===chapter || i<0)return;
      chapters[chapter]?.link.removeAttribute("aria-current");
      chapter=i;
      const link=chapters[i].link;
      link.setAttribute("aria-current","true");
      if(!outline.hidden){
        if(link.offsetTop<outline.scrollTop)outline.scrollTop=link.offsetTop;
        else if(link.offsetTop+link.offsetHeight>outline.scrollTop+outline.clientHeight)
          outline.scrollTop=link.offsetTop+link.offsetHeight-outline.clientHeight;
      }
    }
    function currentBlock(items,top){
      let lo=0,hi=items.length;
      while(lo<hi){
        const i=(lo+hi)>>>1;
        if((items[i].block||items[i]).offsetTop<=top)lo=i+1;
        else hi=i;
      }
      return Math.max(0,lo-1);
    }
    function remember(){
      frame=0;
      if(!active() || !blocks.length)return;
      if(scroll.scrollTop===restoredTop)return;
      restoredTop=-1;
      const y=scroll.scrollTop-paper.offsetTop;
      const pos=currentBlock(blocks,y+20),block=blocks[pos];
      memory.block=pos;
      memory.end=scroll.scrollTop>0 && scroll.scrollTop+scroll.clientHeight>=scroll.scrollHeight-2;
      memory.offset=scroll.scrollTop===0?null:(y-block.offsetTop)/Math.max(1,block.offsetHeight);
      if(chapters.length)activeChapter(memory.end?chapters.length-1:currentBlock(chapters,y+20));
    }
    function redraw(){
      gauge.textContent=zoom+"%";
      paper.style.setProperty("--word-size",Math.round((large?16:14)*zoom/100)+"px");
      const block=blocks[memory.block];
      scroll.scrollTop=memory.end?scroll.scrollHeight:block && memory.offset!=null ?
        paper.offsetTop+block.offsetTop+Math.round(memory.offset*block.offsetHeight):0;
      restoredTop=scroll.scrollTop;
      if(chapters.length)activeChapter(memory.end?chapters.length-1:currentBlock(chapters,scroll.scrollTop-paper.offsetTop+20));
    }
    function resize(direction){
      remember();
      zoom=direction?Math.max(70,Math.min(200,zoom+10*direction)):100;
      memory[large?"fullZoom":"paneZoom"]=zoom;
      redraw();
    }
    function resume(){
      zoom=memory[large?"fullZoom":"paneZoom"]||100;
      redraw();
    }
    scroll.addEventListener("scroll",()=>{
      if(active() && !frame)frame=requestAnimationFrame(remember);
    });
    scroll.addEventListener("wheel",e=>{
      if(e.ctrlKey && e.deltaY){
        e.preventDefault();resize(e.deltaY<0?1:-1);
      }
    },{passive:false});

    function clearFind(){
      const parents=new Set();
      for(const mark of marks){
        parents.add(mark.parentNode);
        mark.replaceWith(document.createTextNode(mark.textContent));
      }
      for(const parent of parents)parent.normalize();
      matches=[];marks=[];index=-1;term="";limited=false;counter.textContent="";
    }
    // Match each paragraph as a whole, then mark ranges inside its styled
    // runs. Neither filenames nor document strings are treated as HTML.
    function collect(el,pattern){
      const text=el.textContent;
      if(!text)return;
      const pieces=[];
      pattern.lastIndex=0;
      for(let match;(match=pattern.exec(text));){
        if(matches.length===1000){limited=true;break;}
        const range={start:match.index,end:match.index+match[0].length,parts:[]};
        matches.push(range);pieces.push(range);
      }
      if(!pieces.length)return;
      const walker=document.createTreeWalker(el,NodeFilter.SHOW_TEXT);
      const nodes=[];
      while(walker.nextNode())nodes.push(walker.currentNode);
      let off=0,at=0;
      for(const textNode of nodes){
        const value=textNode.data, end=off+value.length;
        const fragment=document.createDocumentFragment();
        let pos=0;
        while(at<pieces.length && pieces[at].start<end){
          const piece=pieces[at];
          const start=Math.max(0,piece.start-off),stop=Math.min(value.length,piece.end-off);
          if(start>pos)fragment.append(value.slice(pos,start));
          const mark=node(fragment,"mark","",value.slice(start,stop));
          piece.parts.push(mark);marks.push(mark);
          pos=stop;
          if(piece.end>end)break;
          at++;
        }
        if(pos){
          if(pos<value.length)fragment.append(value.slice(pos));
          textNode.replaceWith(fragment);
        }
        off=end;
      }
    }
    function find(text,direction){
      if(term!==text){
        clearFind();term=text;
        const pattern=new RegExp(text.replace(/[.*+?^$(){}|[\]\\]/g,"\\$&"),"giu");
        for(const p of paragraphs){
          collect(p,pattern);
          if(limited)break;
        }
      }
      if(!matches.length){counter.textContent="0";say(t("没有匹配的文字","No matching text"));return;}
      if(index>=0)matches[index].parts.forEach(el=>el.classList.remove("active"));
      index=index<0?(direction>0?0:matches.length-1):(index+direction+matches.length)%matches.length;
      const parts=matches[index].parts;
      parts.forEach(el=>el.classList.add("active"));
      parts[0].scrollIntoView({block:"center",inline:"nearest"});
      counter.textContent=(index+1)+" / "+matches.length+(limited?"+":"");
    }
    function handle(e){
      const key=e.key.toLowerCase();
      if(key==="+"||key==="=")resize(1);
      else if(key==="-")resize(-1);
      else if(key==="0")resize(0);
      else if(e.ctrlKey||e.metaKey)return false;
      else if(key==="home")scroll.scrollTop=0;
      else if(key==="end")scroll.scrollTop=scroll.scrollHeight;
      else if(key==="pageup"||key==="pagedown")scroll.scrollTop+=(key==="pageup"?-1:1)*scroll.clientHeight*.87;
      else if(key==="arrowup"||key==="arrowdown")scroll.scrollTop+=key==="arrowup"?-60:60;
      else return false;
      e.preventDefault();return true;
    }
    return {focus,handle,copyText:()=>plain.join("\r\n").trim(),find,clearFind,resume,
      onFind(){if(root.clientWidth<740)showOutline(false);},
      pause(){cancelAnimationFrame(frame);frame=0;},
      dispose(){cancelAnimationFrame(frame);for(const img of paper.querySelectorAll("img"))img.removeAttribute("src");}};
  };
})();
