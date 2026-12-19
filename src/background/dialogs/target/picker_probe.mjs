// Optional driver for the isolated desktop integration test. The Rust harness
// launches one disposable FileSkiff with a random, local-only debugging port.
const [port,root,path,kind] = process.argv.slice(1);
const pause = ms => new Promise(resolve=>setTimeout(resolve,ms));
async function until(test) {
    const start=Date.now();
    while(Date.now()-start<12000) {
        const item=await test();
        if(item) return item;
        await pause(110);
    }
    throw Error('Picker did not become ready');
}
const page=await until(async()=>{
    try {
        const response=await fetch('http://127.0.0.1:'+port+'/json',{signal:AbortSignal.timeout(750)});
        return (await response.json()).find(i=>/qingyu\.app\/|qingyu:\/\/app/i.test(i.url));
    } catch { return null; }
});
const url=new URL(page.webSocketDebuggerUrl);
if(url.port!==port || !['127.0.0.1','localhost','[::1]'].includes(url.hostname))throw Error('Unexpected endpoint');
const connection=new WebSocket(url);
await new Promise((ok,fail)=>{connection.onopen=ok;connection.onerror=fail;});
let id=0;
function evaluate(expression) {
    return new Promise((ok,fail)=>{
        const n=++id;
        const limit=setTimeout(()=>fail(Error('Endpoint failure')),3000);
        connection.onmessage=e=>{
            const msg=JSON.parse(e.data);
            if(msg.id!==n)return;
            clearTimeout(limit);
            if(msg.result?.exceptionDetails||msg.error)fail(Error('Command failed'));
            else ok(msg.result?.result?.value);
        };
        connection.send(JSON.stringify({id:n,method:'Runtime.evaluate',params:{expression,returnByValue:true}}));
    });
}
await until(()=>evaluate('Boolean(window.Qingyu?.picker && Qingyu.activePane()?.key && document.querySelector("#pickerName"))'));
const run=(root,path,kind)=>{
    const name=document.querySelector('#pickerName');
    if(!Qingyu.same(Qingyu.activePane().path,root))return false;
    if(kind==='Save' && name.value!=='initial.zip')return false;
    if(kind!=='Folder' && !document.querySelector('.picker-type')?.innerText.toLowerCase().includes('zip'))return false;
    name.value=path;
    name.dispatchEvent(new Event('input',{bubbles:true}));
    const btn=document.querySelector('#pickerAccept');
    if(btn.disabled)return false;
    setTimeout(()=>btn.click(),40);
    return true;
};
if(!await evaluate('('+run.toString()+')(...'+JSON.stringify([root,path,kind])+')'))throw Error('Unexpected FileSkiff instance');
connection.close();
