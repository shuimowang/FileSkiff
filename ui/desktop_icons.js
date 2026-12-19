// Static layout and bitmap generation are separate from input and persistence.
// All positions here are CSS pixels. Only the native paint message is in device pixels.
window.DesktopIcons=(()=>{
  function grid(monitors,items,spots,size,page=0) {
    let [w,h,icon]=size==='small'?[76,70,32]:size==='large'?[110,116,72]:[82,90,48];
    const screens=monitors.map((m,screen)=>({...m,screen,rows:Math.max(1,Math.floor((m.h-4)/h)),cols:Math.max(1,Math.floor((m.w-4)/w))}));
    const cells=[],placed=new Map(),used=new Set();
    const key=p=>[p.screen,p.col,p.row].join('/');
    const order=[...screens].sort((a,b)=>Number(b.primary)-Number(a.primary));
    for(const m of order){
      for(let col=0;col<m.cols;col++)for(let row=0;row<m.rows;row++)cells.push({screen:m.screen,col,row});
    }
    const pages=Math.max(1,Math.ceil(items.length/cells.length));
    page=Math.max(0,Math.min(page,pages-1));
    items=items.slice(page*cells.length,(page+1)*cells.length);
    const valid=new Map(cells.map(c=>[key(c),c]));
    function claim(id,p){
      const k=key(p);
      if(!valid.has(k)||used.has(k))return;
      used.add(k);placed.set(id,valid.get(k));
    }
    for(const {id} of items)if(spots[id])claim(id,spots[id]);
    let i=0;
    for(const {id} of items){
      if(placed.has(id))continue;
      while(i<cells.length&&used.has(key(cells[i])))i++;
      if(i===cells.length)break;
      claim(id,cells[i++]);
    }
    function rect(p){
      const m=screens[p.screen];
      return {x:m.x+3+p.col*w,y:m.y+3+p.row*h,w:w-4,h:h-3};
    }
    function move(ids,start,x,y){
      const m=screens.find(m=>x>=m.x&&y>=m.y&&x<m.x+m.w&&y<m.y+m.h);
      const from=placed.get(start);
      if(!m||!from)return;
      const dx=Math.min(m.cols-1,Math.floor((x-m.x)/w))-from.col;
      const dy=Math.min(m.rows-1,Math.floor((y-m.y)/h))-from.row;
      const result=new Map(placed),reserved=new Set(),unplaced=[];
      const moving=[start,...ids.filter(i=>i!==start&&placed.has(i))];
      for(const id of moving){
        const src=placed.get(id);
        const p={screen:m.screen,col:src.col+dx,row:src.row+dy};
        const k=key(p);
        if(!valid.has(k)||reserved.has(k)){unplaced.push(id);continue;}
        reserved.add(k);result.set(id,p);
      }
      for(const [id,p] of placed){
        if(moving.includes(id))continue;
        if(reserved.has(key(p)))unplaced.push(id);
        else reserved.add(key(p));
      }
      // When a cell is occupied, move its old icon into a vacated cell.
      const free=[...moving.map(id=>placed.get(id)),...cells].filter(p=>!reserved.has(key(p)));
      const unique=new Map(free.map(p=>[key(p),p])).values();
      for(const id of unplaced)result.set(id,unique.next().value);
      return Object.fromEntries(result);
    }
    return {icon,placed,rect,move,page,pages,items};
  }
  // Render each tile on transparent pixels, never sampling a wallpaper frame.
  function raster(node,scale,size,icon,hot,on,image) {
    const c=document.createElement('canvas');
    c.width=Math.round(size.width*scale);
    c.height=Math.round(size.height*scale);
    const ctx=c.getContext('2d');
    ctx.scale(scale,scale);
    const w=size.width,h=size.height;
    if(hot||on){
      ctx.beginPath();ctx.roundRect(.5,.5,w-1,h-1,4);
      ctx.fillStyle=on?(hot?'#77baff66':'#78bcff4f'):'#e6f1ff29';
      ctx.fill();ctx.strokeStyle=on?'#b2ddff99':'#ffffff47';ctx.stroke();
    }
    const left=Math.round((w-icon)/2),top=2;
    ctx.imageSmoothingQuality='high';
    if(image)ctx.drawImage(image,left,top,icon,icon);
    else{
      ctx.font=(icon*.82)+'px "Segoe Fluent Icons","Segoe MDL2 Assets"';
      ctx.textAlign='center';ctx.fillStyle=node.item.isDir?'#ffd461':'#eef6ff';
      ctx.fillText(String.fromCharCode(node.item.isDir?0xe8b7:0xe7c3),w/2,icon*.88);
    }
    if(node.querySelector('.shortcut')){
      const d=Math.round(icon*.30),y=top+icon-d;
      ctx.fillStyle='#f5fbff';ctx.fillRect(left,y,d,d);
      ctx.strokeStyle='#155096';ctx.lineWidth=Math.max(1,d*.13);
      ctx.beginPath();ctx.moveTo(left+.2*d,y+.8*d);ctx.lineTo(left+.77*d,y+.23*d);
      ctx.lineTo(left+.27*d,y+.23*d);ctx.moveTo(left+.77*d,y+.23*d);ctx.lineTo(left+.77*d,y+.73*d);ctx.stroke();
    }
    ctx.font='12px "Segoe UI","Microsoft YaHei UI",sans-serif';ctx.textAlign='center';
    ctx.shadowColor='#000';ctx.shadowOffsetY=scale;ctx.shadowBlur=2*scale;ctx.fillStyle='white';
    const chars=Array.from(node.item.title);
    for(let line=0;line<2&&chars.length;line++){
      let label='';
      while(chars.length&&ctx.measureText(label+chars[0]).width<=w-6)label+=chars.shift();
      if(line===1&&chars.length){
        const tail=Array.from(label);
        while(tail.length&&ctx.measureText(tail.join('')+'…').width>w-6)tail.pop();
        label=tail.join('')+'…';
      }
      const y=top+icon+14+line*15;
      ctx.fillText(label,w/2,y);ctx.fillText(label,w/2,y);
    }
    return c.toDataURL();
  }
  return {grid,raster};
})();
