// A mapped folder shares the per-pixel desktop layer. The DOM still owns
// layout, scrolling and hit testing. Never capture or redraw the wallpaper.
window.DesktopGlass=(()=>{
  'use strict';
  const mint='#75e4c7',sub='#cedae7',white='#f9fbff';
  const segments=typeof Intl.Segmenter==='function'?new Intl.Segmenter(undefined,{granularity:'grapheme'}):null;

  function render(board,{scale=devicePixelRatio||1,hover,focus,canvas=document.createElement('canvas')}={}){
    const origin=board.getBoundingClientRect(),style=getComputedStyle(board);
    const w=Math.round(origin.width*scale),h=Math.round(origin.height*scale);
    if(!(w>0&&h>0&&w<=16384&&h<=16384&&w*h<=16777216))throw RangeError('Desktop window dimensions');
    const reuse=canvas.width===w&&canvas.height===h;
    // Resize only changed dimensions, shrinking first so a portrait-to-
    // landscape change never allocates an enormous intermediate bitmap.
    if(h<canvas.height)canvas.height=h;
    if(w!==canvas.width)canvas.width=w;
    if(h!==canvas.height)canvas.height=h;
    const ctx=canvas.getContext('2d',{alpha:true});
    if(!ctx)throw Error('Canvas unavailable');
    if(reuse){
      if(ctx.reset)ctx.reset();
      else canvas.width=w;
    }
    ctx.scale(scale,scale);
    ctx.imageSmoothingQuality='high';
    ctx.lineJoin=ctx.lineCap='round';
    ctx.textBaseline='middle';
    const px=1/scale,snap=n=>Math.round(n*scale)/scale;
    const width=w*px,height=h*px;
    const box=node=>{
      if(!node||node.hidden)return null;
      const r=node.getBoundingClientRect();
      if(r.width<=0||r.height<=0)return null;
      return {x:r.left-origin.left,y:r.top-origin.top,w:r.width,h:r.height};
    };
    const matches=(node,target)=>!!target?.nodeType&&node.contains(target);
    function rounded(r,radius,paint,stroke,weight=px){
      const d=stroke?weight/2:0;
      if(r.w<=2*d||r.h<=2*d)return;
      ctx.beginPath();ctx.roundRect(r.x+d,r.y+d,r.w-2*d,r.h-2*d,Math.max(0,radius-d));
      if(paint){ctx.fillStyle=paint;ctx.fill();}
      if(stroke){ctx.lineWidth=weight;ctx.strokeStyle=stroke;ctx.stroke();}
    }
    function crop(r,fn){
      ctx.save();
      ctx.beginPath();ctx.rect(r.x,r.y,r.w,r.h);ctx.clip();
      fn();
      ctx.restore();
    }
    function fit(text,max){
      // DOM text and Canvas glyphs round fractional advances differently.
      if(ctx.measureText(text).width<=max+1)return text;
      const chars=segments?Array.from(segments.segment(text),s=>s.segment):Array.from(text);
      let lo=0,hi=chars.length;
      while(lo<hi){
        const mid=Math.ceil((lo+hi)/2);
        if(ctx.measureText(chars.slice(0,mid).join('')+'…').width<=max)lo=mid;
        else hi=mid-1;
      }
      return chars.slice(0,lo).join('')+'…';
    }
    function label(node,color,align='left',chip=false){
      const r=box(node);
      if(!r||!node.textContent)return;
      const s=getComputedStyle(node),pad=chip?5:0;
      const max=r.w-pad*2;
      if(max<=0)return;
      ctx.font=s.fontWeight+' '+s.fontSize+' '+s.fontFamily;
      const value=fit(node.textContent,max);
      const center=align==='center';
      const x=snap(r.x+(center?r.w/2:pad)),y=snap(r.y+r.h/2);
      if(chip){
        const span=ctx.measureText(value).width+2*pad;
        rounded({x:center?x-span/2:r.x,y:r.y,w:span,h:r.h},5,'rgba(8,14,23,.52)');
      }
      ctx.save();
      ctx.fillStyle=color;ctx.textAlign=align;
      ctx.shadowColor='rgba(0,0,0,.68)';ctx.shadowOffsetY=scale;ctx.shadowBlur=scale*2;
      ctx.fillText(value,x,y+.5);
      ctx.restore();
    }
    function symbol(node,color){
      if(!node)return;
      const svg=node.matches('svg')?node:node.querySelector('svg'),r=box(svg);
      if(!r)return;
      const vb=svg.viewBox.baseVal;
      const factor=Math.min(r.w/(vb.width||24),r.h/(vb.height||24));
      ctx.save();
      ctx.translate(r.x+r.w/2,r.y+r.h/2);ctx.scale(factor,factor);
      ctx.translate(-vb.x-(vb.width||24)/2,-vb.y-(vb.height||24)/2);
      for(const path of svg.querySelectorAll('path[d]')){
        const s=getComputedStyle(path),shape=new Path2D(path.getAttribute('d'));
        if(s.fill!=='none'){
          ctx.fillStyle=color;ctx.fill(shape,s.fillRule==='evenodd'?'evenodd':'nonzero');
        }
        if(s.stroke!=='none'){
          ctx.strokeStyle=color;ctx.lineWidth=parseFloat(s.strokeWidth)||1.9;ctx.stroke(shape);
        }
      }
      ctx.restore();
    }
    function toolbar(node){
      for(const b of node.querySelectorAll('.bare')){
        const r=box(b);
        if(!r||b.closest('.find'))continue;
        const hot=matches(b,hover),on=b.getAttribute('aria-pressed')==='true';
        if(hot||on)rounded(r,7,b.classList.contains('close-board')?'#a03649ee':on?'#73e4c938':'#ffffff25');
        symbol(b,hot?white:on?mint:getComputedStyle(b).color);
      }
    }
    function scroll(node,r,horizontal=false){
      const extent=horizontal?node.clientWidth:node.clientHeight;
      const full=horizontal?node.scrollWidth:node.scrollHeight;
      if(full<=extent+1||extent<28)return;
      const track=extent-12,thumb=Math.max(16,track*extent/full);
      const offset=horizontal?node.scrollLeft:node.scrollTop;
      const start=6+Math.max(0,Math.min(1,offset/(full-extent)))*(track-thumb);
      const mark=horizontal?{x:r.x+start,y:r.y+r.h-2,w:thumb,h:2}
        :{x:r.x+r.w-6,y:r.y+start,w:3,h:thumb};
      rounded(mark,2,'#e3f0fc66');
    }
    function paintTabs(tabs,r){
      crop(r,()=>{
        for(const button of tabs.querySelectorAll('button[data-tab]')){
          const t=box(button);
          if(!t||t.x>=r.x+r.w||t.x+t.w<=r.x)continue;
          const on=button.getAttribute('aria-pressed')==='true',hot=matches(button,hover);
          if(button.classList.contains('drop-target'))rounded(t,8,'#44b59477',mint,1.5);
        else if(on||hot)rounded(t,8,on?'#d8fff226':'#ffffff15',on?'#ecfff81a':null);
          symbol(button,mint);
          label(button.querySelector('.tab-title'),on?white:'#e1e9f2','center');
          label(button.querySelector('small'),on?'#ccf0e6':sub,'center');
          const before=button.classList.contains('drop-before');
          if(before||button.classList.contains('drop-after')){
            rounded({x:before?t.x:t.x+t.w-2,y:t.y+3,w:2,h:t.h-6},1,mint);
          }
        }
      });
      scroll(tabs,r,true);
    }
    function face(node){
      const r=box(node);if(!r)return;
      const image=node.iconImage||node.querySelector('img');
      if(image?.naturalWidth){
        const k=Math.min(r.w/image.naturalWidth,r.h/image.naturalHeight);
        const iw=snap(image.naturalWidth*k),ih=snap(image.naturalHeight*k);
        ctx.drawImage(image,snap(r.x+(r.w-iw)/2),snap(r.y+(r.h-ih)/2),iw,ih);
      }else if(node.querySelector('svg')){
        symbol(node,getComputedStyle(node).color);
      }else if(node.path&&/\.(lnk|exe|url|appref-ms)$/i.test(node.path)){
        // When a cold Shell provider is still busy or failed, keep apps
        // distinguishable without showing another shortcut's icon.
        const label=node.closest('.tile')?.item?.title||'?';
        const initial=String.fromCodePoint(label.codePointAt(0)).toUpperCase();
        const swatches=['#166766','#3b5993','#704898','#8a4836','#516630','#905671'];
        const hash=Array.from(label.slice(0,18)).reduce((v,c)=>(31*v+c.codePointAt(0))>>>0,0);
        const size=Math.min(r.w,r.h)*.86;
        rounded({x:r.x+(r.w-size)/2,y:r.y+(r.h-size)/2,w:size,h:size},size*.23,swatches[hash%swatches.length],'#ffffff33');
        ctx.save();ctx.fillStyle=white;ctx.textAlign='center';ctx.textBaseline='middle';
        ctx.font='600 '+Math.round(size*.51)+'px "Segoe UI","Microsoft YaHei UI",sans-serif';
        ctx.fillText(initial,r.x+r.w/2,r.y+r.h/2,size*.85);ctx.restore();
      }else{
        ctx.save();
        ctx.translate(r.x,r.y);ctx.scale(r.w/24,r.h/24);
        if(node.closest('.folder')){
          ctx.fillStyle='#e9a336';ctx.fill(new Path2D('M1 6Q1 4 3 4H9L12 7H21Q23 7 23 9V18H1Z'));
          rounded({x:1,y:8,w:22,h:12},1.5,'#ffcf58');
        }else{
          ctx.fillStyle='#e4edf6';ctx.fill(new Path2D('M5 2H14L20 8V22H5Z'));
          ctx.fillStyle='#a9bdd0';ctx.fill(new Path2D('M14 2V8H20Z'));
        }
        ctx.restore();
      }
    }
    function paintGrid(grid,viewport){
      const list=grid.classList.contains('list');
      const tiles=grid.children;
      // Rows follow DOM order. Skip offscreen rows without forcing layout
      // for every image in a large mapped folder.
      let lo=0,hi=tiles.length;
      while(lo<hi){
        const mid=(lo+hi)>>1,r=box(tiles[mid]);
        if(r&&r.y+r.h<=viewport.y)lo=mid+1;else hi=mid;
      }
      for(let i=lo;i<tiles.length;i++){
        const tile=tiles[i],r=box(tile);
        if(!r)continue;
        if(r.y>=viewport.y+viewport.h)break;
        if(tile.classList.contains('empty')){label(tile,sub,'center');continue;}
        if(!tile.classList.contains('tile'))continue;
        const on=tile.getAttribute('aria-pressed')==='true',hot=matches(tile,hover);
        const over=tile.classList.contains('drop-target');
        if(on||hot||over)rounded(r,9,on||over?'#74e8c838':'#eef8ff21',over?mint:on?'#8bead3a6':'#ffffff36');
        if(matches(tile,focus)&&!on)rounded(r,9,null,'#bae9dc88');
        face(tile.querySelector('.face'));
        label(tile.querySelector('.label'),white,list?'left':'center',!list);
      }
    }
    function paintBody(body,r){
      const visible={...r,w:Math.min(r.w,body.clientWidth),h:Math.min(r.h,body.clientHeight)};
      crop(visible,()=>{
        for(const group of body.children){
          const g=box(group);
          if(!g||g.y+g.h<=r.y||g.y>=r.y+r.h)continue;
          if(group.classList.contains('empty')){label(group,sub,'center');continue;}
          const title=group.querySelector('.section-title');
          if(box(title)){
            label(title.querySelector('strong'),white);
            label(title.querySelector('small'),sub);
            toolbar(title);
          }
          const grid=group.querySelector('.items');
          if(grid)paintGrid(grid,visible);
        }
      });
      scroll(body,r);
      scroll(body,r,true);
    }
    const bar=board.querySelector('.bar'),tabs=board.querySelector('.tabs'),body=board.querySelector('.board-body');
    const br=box(bar),tr=box(tabs),content=box(body);
    const radius=parseFloat(style.borderTopLeftRadius)||0;
    const value=parseFloat(style.getPropertyValue('--opacity'));
    const opacity=Number.isFinite(value)?Math.max(0,Math.min(1,value)):.32;
    const headerEnd=br?snap(br.y+br.h):0,tabEnd=tr?snap(tr.y+tr.h):headerEnd;
    ctx.save();
    ctx.beginPath();ctx.roundRect(0,0,width,height,radius);ctx.clip();
    // Each strip owns its whole alpha. Stacking translucent rectangles
    // would unintentionally darken the wallpaper behind the tab bar.
    function strip(y,bottom,a){
      ctx.fillStyle='rgba(16,23,34,'+Math.min(1,a)+')';
      ctx.fillRect(0,y,width,bottom-y);
    }
    strip(0,headerEnd,opacity+.16);
    strip(headerEnd,tabEnd,opacity+.08);
    strip(tabEnd,height,opacity);
    if(br){
      ctx.fillStyle='#ffffff24';ctx.fillRect(0,headerEnd-px,width,px);
      symbol(bar.querySelector('.window-mark'),mint);
      label(bar.querySelector('.window-name'),white);
      label(bar.querySelector('.window-count'),sub,'center');
      toolbar(bar);
    }
    if(tr)paintTabs(tabs,tr);
    if(content)paintBody(body,content);
    const resize=board.querySelector('.resize'),handle=box(resize);
    if(handle){
      ctx.lineWidth=1.4;ctx.strokeStyle=matches(resize,hover)?white:'#edf6ff70';
      const right=handle.x+handle.w-5,bottom=handle.y+handle.h-5;
      for(const step of [5,10]){
        ctx.beginPath();ctx.moveTo(right-step,bottom);ctx.lineTo(right,bottom-step);ctx.stroke();
      }
    }
    ctx.restore();
    const drop=board.classList.contains('drop-target');
    rounded({x:0,y:0,w:width,h:height},radius,drop?'#43dbaf10':null,drop?mint:'#ffffff33',drop?2:px);
    return canvas;
  }
  return {render};
})();
