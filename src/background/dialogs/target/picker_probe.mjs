// Optional driver for the isolated desktop integration test. The Rust harness
// launches one disposable FileSkiff with a random, local-only debugging port.
import { writeFile } from 'node:fs/promises';
import { isAbsolute, join } from 'node:path';
const [port,root,path,kind,action] = process.argv.slice(1);
if (!['Open','Save','Folder'].includes(kind) || !['accept','cancel'].includes(action))
    throw Error('Unexpected test mode');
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
function call(method,params) {
    return new Promise((ok,fail)=>{
        const n=++id;
        const limit=setTimeout(()=>fail(Error('Endpoint failure')),3000);
        connection.onmessage=e=>{
            const msg=JSON.parse(e.data);
            if(msg.id!==n)return;
            clearTimeout(limit);
            if(msg.result?.exceptionDetails||msg.error)fail(Error('Command failed'));
            else ok(msg.result);
        };
        connection.send(JSON.stringify({id:n,method,params}));
    });
}
async function evaluate(expression) {
    return (await call('Runtime.evaluate',{expression,returnByValue:true})).result.value;
}
await until(()=>evaluate('Boolean(window.Qingyu?.picker && Qingyu.activePane()?.key && document.querySelector("#pickerName"))'));
const run=(root,path,kind,action)=>{
    const name=document.querySelector('#pickerName');
    if(!Qingyu.same(Qingyu.activePane().path,root))return false;
    if(kind==='Save' && name.value!=='initial.zip')return false;
    const type=document.querySelector('#pickerType');
    if(kind!=='Folder' && !type?.textContent.toLowerCase().includes('zip'))return false;
    const bar=document.querySelector('#pickerBar[data-return-to-dialog="true"]');
    if(!bar || !document.querySelector('#pickerHint')?.textContent)return false;
    const btn=document.querySelector('#pickerAccept');
    if(action==='accept'){
        const edit=value=>{
            name.value=value;
            name.dispatchEvent(new Event('input',{bubbles:true}));
        };
        if(kind!=='Folder'){
            edit(path+'.txt');
            if(!btn.disabled || type.dataset.match!=='false')return false;
        }
        // Omit .zip in Save As. Preview and receipt must agree on the suffix.
        edit(kind==='Save'?path.slice(0,-4):path);
        if(btn.disabled || !Qingyu.same(document.querySelector('#pickerTarget').title,path))return false;
    }
    const {x,y,width,height}=bar.getBoundingClientRect();
    if(width<=0 || height<=0 || y<0 || y+height>innerHeight+1)return false;
    return {x,y,width,height,scale:1};
};
const clip=await evaluate('('+run.toString()+')(...'+JSON.stringify([root,path,kind,action])+')');
if(!clip)throw Error('Unexpected picker context, target path or filter state');
const shots=process.env.FILESKIFF_SHELL_TEST_SHOTS;
if(action==='accept' && shots && isAbsolute(shots)){
    try{
        const result=await call('Page.captureScreenshot',{format:'png',clip});
        await writeFile(join(shots,'Dialog-'+kind+'.png'),Buffer.from(result.data,'base64'),{flag:'wx'});
    }catch(err){console.warn('Optional dialog screenshot unavailable',err.message);}
}
const button=action==='cancel'?'#pickerCancel':'#pickerAccept';
if(!await evaluate('(()=>{const b=document.querySelector('+JSON.stringify(button)+');if(!b||b.disabled)return false;setTimeout(()=>b.click(),40);return true;})()'))
    throw Error('Missing picker button');
connection.close();
