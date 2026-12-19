// A desktop Quick Look has no file manager tabs or background services.
// Reuse the same decoders, media controls, zoom and document viewers.
(() => {
  if (!document.documentElement.hasAttribute('data-desktop-look')) return;
  window.startDesktopLook = async () => {
    const q = window.Qingyu, preview = window.QingyuPreview;
    const {items, index} = await q.rpc('desktop_look_data');
    const pane = {kind:'directory', cursor:index, total:items.length};
    const dialog = document.getElementById('quickLook');
    let closing = false, navigating = null;
    const follow = (path, select=false) => {
      navigating = q.rpc('desktop_look_open', {path,select}).catch(e=>q.toast(e.message,true));
      return navigating;
    };
    q.activePane = () => pane;
    q.otherPane = () => null;
    q.selection = () => [items[pane.cursor]];
    q.moveSelection = delta => {
      pane.cursor = Math.min(items.length-1, Math.max(0,pane.cursor + delta));
      document.title=items[pane.cursor].name;
      q.rpc('caption',{text:document.title}).catch(()=>{});
    };
    q.open = entry => follow(entry.path);
    q.locateSearchItem = entry => follow(entry.path,true);
    q.addTab = path => follow(path);
    const finish = async () => {
      if(closing)return;
      closing=true;
      if(navigating)await navigating;
      q.rpc('desktop_look_close').catch(()=>{});
    };
    dialog.addEventListener('close',finish,{once:true});
    document.addEventListener('keydown',event=>{
      if(event.isComposing||event.ctrlKey||event.altKey||event.metaKey||
        event.target.closest('input,select,textarea,[contenteditable=true]')||
        document.querySelector('dialog:modal:not(.quick-look)'))return;
      if(event.key===' '&&dialog.open){
        event.preventDefault();event.stopImmediatePropagation();
        if(!event.repeat)preview.close();
      }
    },true);
    q.moveSelection(0);
    const task=preview.show(items[index],{playMedia:true});
    if(!dialog.open){finish();return;}
    q.rpc('ready').catch(()=>{});
    await task;
  };
})();
