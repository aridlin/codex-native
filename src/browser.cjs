'use strict';
// This helper owns one temporary window, with a fixed set of browser actions.
// Requests and responses are JSON lines over the parent's private stdio pipes.
const {chromium, firefox} = require('/usr/lib/chatgpt/resources/cua_node/lib/node_modules/playwright-core');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const net = require('node:net');
const dns = require('node:dns').promises;
const readline = require('node:readline');

let browser, page, lastURL, references = new Map(), serial = 0, generation = 0;
const fixture = process.env.CODEX_NATIVE_TEST_ORIGIN || '';
const local = /^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/.test(fixture) ? fixture : null;
const badURL = 'Use a public HTTPS website. Local and private destinations are unavailable.';
const manual = 'Please take over in the browser. Sign-in, sensitive forms, checkout, orders and payment require your direct action.';
const changed = 'This control or page has changed. Read the page again before acting.';
const invalid = 'This action is unavailable. Use open, read, click, fill, upload, download, scroll, back or close.';
const blocked = new net.BlockList();
for (const subnet of ['0.0.0.0/8','10.0.0.0/8','100.64.0.0/10','127.0.0.0/8','169.254.0.0/16',
  '172.16.0.0/12','192.0.0.0/24','192.0.2.0/24','192.88.99.0/24','192.168.0.0/16',
  '198.18.0.0/15','198.51.100.0/24','203.0.113.0/24','224.0.0.0/3',
  '2001::/23','2001:db8::/32','2002::/16','3fff::/20']) {
  const [addr,len] = subnet.split('/');
  blocked.addSubnet(addr, Number(len), addr.includes(':') ? 'ipv6' : 'ipv4');
}
const globalV6 = new net.BlockList();
globalV6.addSubnet('2000::',3,'ipv6');
function publicIP(addr) {
  if (net.isIPv4(addr)) return !blocked.check(addr);
  return net.isIPv6(addr) && globalV6.check(addr,'ipv6') && !blocked.check(addr,'ipv6');
}

function address(input) {
  if (typeof input !== 'string' || input.length > 4096) return null;
  let u;
  try { u = new URL(input); } catch { return null; }
  if (u.username || u.password) return null;
  if (local && u.origin === local && u.protocol === 'http:') return u;
  if (u.protocol !== 'https:' || u.port) return null;
  const host=u.hostname.replace(/^\[|\]$/g,'').replace(/\.$/,'');
  if (net.isIP(host)) return publicIP(host) ? u : null;
  if (!host.includes('.') || /(?:^|\.)(?:localhost|local|internal|localdomain|test|invalid|lan|home|arpa|onion)$/i.test(host)) return null;
  return u;
}

async function allowed(raw) {
  const u = address(raw);
  if (!u) return false;
  if (local && u.origin === local) return true;
  if (net.isIP(u.hostname.replace(/^\[|\]$/g,''))) return true;
  try {
    const ips=await dns.lookup(u.hostname,{all:true});
    return ips.length>0 && ips.every(({address})=>publicIP(address));
  } catch { return false; }
}

const normalize = s => String(s||'').replace(/[łŁ]/g,'l').normalize('NFKD').replace(/\p{M}/gu,'').toLowerCase();
const transaction = /\b(?:checkout|check[ -]?out|buy(?: now)?|purchase|pay(?:ment)?s?|place (?:your |the )?order|confirm(?: (?:order|payment|purchase|booking))?|submit order|order now|subscribe|book now|donate|complete (?:order|purchase)|one.click|kup(?:uje|uj|ic)?|kupuje i place|place|zaplac\w*|oplac\w*|zamow\w*|platnos\w*|potwierdz\w*|finaliz\w*|przejdz do kasy|dostawa i platnosc|blik|allegro pay)\b/i;
const sensitive = /(?:password|passwd|passcode|sign[ _-]?in|sign[ _-]?up|log[ _-]?(?:in|on|out)|register|credential|authenticat|verification|one[ _-]?time|autofill|card[ _-]?(?:number|holder|expiry|code)|credit[ _-]?card|debit[ _-]?card|billing|iban|\bcc[-_]|\bcvv|\bcvc|\botp\b|\bpin\b|haslo|zalog\w*|wylog\w*|rejestr\w*|kod (?:blik|sms|weryfikacyjny)|numer karty|dane karty|pesel|konto bankowe|przelew)/i;
function protectedText(s) {
  const clean=normalize(s.replace(/([a-z])([A-Z])/g,'$1 $2')).replace(/[_-]/g,' ');
  return sensitive.test(clean) || transaction.test(clean) || /\b(?:buy now|pay now|proceed to checkout|finalize purchase|continue to payment|continue to delivery|przejdz do dostawy|przejdz do podsumowania|dalej do platnosci|dokoncz zakup|dokoncz transakcje|zloz dyspozycje|wybierz platnosc|subskrybuj|akceptuje i place)\b/.test(clean);
}
function protectedURL(raw) {
  if (!raw) return false;
  try {
    const url=new URL(raw);
    return protectedText(decodeURIComponent(url.pathname).replace(/[_-]/g,' ')) ||
      /(?:^|\.)(?:auth|login|checkout|pay|payments|bank|secure)\./i.test(url.hostname) ||
      [...url.searchParams.keys()].some(k=>/token|secret|password|credential|authorization|signature|api.?key/i.test(k));
  } catch { return true; }
}
function redact(text) {
  return String(text||'').replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]+/g,' ')
    .replace(/https?:\/\/[^\s]+/gi,'[link]').replace(/\b\S+@\S+\.\S+/g,'[email]')
    .replace(/(?:\d[ -]?){8,}/g,'[number]').replace(/[A-Za-z0-9_=-]{26,}/g,'[hidden]')
    .replace(/(?:password|passcode|api[ _-]?key|secret|token|authorization|bearer|hasło|kod sms)\s*[:= ]\s*\S+/gi,'[hidden]')
    .replace(/\s+/g,' ').trim();
}

function binaries() {
  const cache=process.env.PLAYWRIGHT_BROWSERS_PATH || path.join(os.homedir(),'.cache','ms-playwright');
  let dirs=[];
  try { dirs=fs.readdirSync(cache).sort((a,b)=>b.localeCompare(a,'en',{numeric:true})); } catch {}
  const candidates=[];
  for(const d of dirs.filter(x=>/^chromium-\d+$/.test(x))){
    for(const sub of ['chrome-linux64/chrome','chrome-linux/chrome']) candidates.push([chromium,path.join(cache,d,sub)]);
  }
  for(const exe of ['/usr/bin/chromium','/usr/bin/chromium-browser','/usr/bin/google-chrome-stable','/usr/bin/google-chrome'])
    candidates.push([chromium,exe]);
  for(const d of dirs.filter(x=>/^firefox-\d+$/.test(x))) candidates.push([firefox,path.join(cache,d,'firefox/firefox')]);
  return candidates.filter(([,exe])=>fs.existsSync(exe));
}

const MAX_BYTES=40*1024*1024;
const transfers = {
  mp3:'audio/mpeg', flac:'audio/flac', wav:'audio/wav', m4a:'audio/mp4',
  aac:'audio/aac', opus:'audio/opus', ogg:'audio/ogg', oga:'audio/ogg',
  mp4:'video/mp4', webm:'video/webm', mov:'video/quicktime',
  png:'image/png', jpg:'image/jpeg', jpeg:'image/jpeg', gif:'image/gif',
  webp:'image/webp', avif:'image/avif', pdf:'application/pdf',
  txt:'text/plain', md:'text/markdown', csv:'text/csv', json:'application/json',
  srt:'application/x-subrip', vtt:'text/vtt',
};
const typeOf = file => transfers[path.extname(file).slice(1).toLowerCase()];
const forbiddenName=/(?:^\.|[\\/\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]|\.(?:exe|com|bat|cmd|msi|ps1|dll|scr|bin|deb|rpm|appimage|desktop|lnk|jar|apk|sh|js|mjs|cjs|py|html?|svg|php|vbs|zip|gz|tar|7z|rar)\.)/i;
const suspiciousHeader=/^(?:MZ|#!|\x7fELF|PK\x03\x04|\xd0\xcf\x11\xe0|\s*<\s*(?:html|script|!doctype|svg|\?xml|\?php)\b)/i;
const useDownload='An unexpected download was blocked. Use the download action on a listed control to save a file.';
const unsafeFile='Unsupported, suspicious or oversized file. The transfer limit is 40 MiB.';
let awaitingDownload = null, unexpectedDownload=false;

// Only Rust supplies these paths, independently of the model's arguments.
// Read a bounded regular file from the same descriptor that was checked.
function uploadIdentity(stat){
  return [stat.dev,stat.ino,stat.size,stat.mtimeNs,stat.ctimeNs].join(':');
}
async function fileBytes(file,identity=null){
  const f=await fs.promises.open(file,fs.constants.O_RDONLY|fs.constants.O_NOFOLLOW|fs.constants.O_NONBLOCK);
  try{
    const stat=await f.stat({bigint:true});
    if(identity!==null && uploadIdentity(stat)!==identity)return null;
    if(!stat.isFile()||stat.size<1||stat.size>MAX_BYTES) return null;
    const bytes=Buffer.alloc(Number(stat.size));
    let at=0;
    while(at<bytes.length){
      const {bytesRead}=await f.read(bytes,at,bytes.length-at,at);
      if(!bytesRead)return null;
      at+=bytesRead;
    }
    if(identity!==null&&uploadIdentity(await f.stat({bigint:true}))!==identity)return null;
    if(suspiciousHeader.test(bytes.subarray(0,256).toString('latin1')))return null;
    return bytes;
  }finally{await f.close();}
}

function fileControlHost(desc){
  const target=desc.target||desc.action||page.url();
  const url=new URL(target);
  return url.protocol==='blob:'?new URL(url.origin).host:url.host;
}

function safeBasename(name){
  if(typeof name!=='string'||!name||forbiddenName.test(name)||!Object.hasOwn(transfers,path.extname(name).slice(1).toLowerCase()))return null;
  const ext=path.extname(name);
  const stem=path.basename(name,ext).normalize('NFC').replace(/[^\p{L}\p{M}\p{N}_.() -]/gu,'_').trim().slice(0,64);
  return stem&&!stem.startsWith('.')?stem+ext:null;
}

async function saveExclusive(dir,name,bytes){
  const ext=path.extname(name);
  for(let n=0;n<100;n++){
    const file=path.join(dir,n?path.basename(name,ext)+' ('+n+')'+ext:name);
    let output;
    try{output=await fs.promises.open(file,'wx',0o600);}
    catch(e){if(e.code==='EEXIST')continue;throw e;}
    try {await output.writeFile(bytes);}
    catch(e){await fs.promises.unlink(file).catch(()=>{});throw e;}
    finally{await output.close();}
    return file;
  }
  throw Error('Name collision');
}

async function discard(d){
  await d.cancel().catch(()=>{});
  await d.delete().catch(()=>{});
}

async function downloadFile(dir,desc,item){
  if(typeof dir!=='string'||!path.isAbsolute(dir)||!await fs.promises.lstat(dir).then(s=>s.isDirectory(),()=>false))
    return result(false,'Select a valid download directory in Codex Native.');
  if(desc.filename && !safeBasename(desc.filename))return result(false,unsafeFile);
  const host=fileControlHost(desc);
  let deliver;
  const received=new Promise(resolve=>{deliver=resolve;});
  let timer;
  const pending={deliver,host,target:desc.target,download:null};
  awaitingDownload=pending;
  try{
    timer=setTimeout(()=>deliver(null),16000);
    // The browser may report navigation cancellation for a valid attachment.
    await item.click({timeout:4000}).catch(()=>{});
    const d=await received;
    if(!d)return result(false,'No file download was offered by that control.');
    const source=d.url();
    const blob=source.startsWith('blob:')&&new URL(source).origin===new URL(lastURL).origin;
    if(!blob&&(!address(source)||new URL(source).host!==host||protectedURL(source)))
      return result(false,'The download destination changed. Use a direct link from the current page.');
    const name=safeBasename(d.suggestedFilename());
    if(!name)return result(false,unsafeFile);
    const tmp=await d.path();
    if(!tmp)return result(false,'The browser did not complete the download.');
    const bytes=await fileBytes(tmp);
    if(!bytes)return result(false,unsafeFile);
    const file=await saveExclusive(dir,name,bytes);
    return result(true,'Saved '+bytes.length+' bytes to '+file+'. The file has not been opened.');
  }finally{
    clearTimeout(timer);
    awaitingDownload=null;
    if(pending.download)await discard(pending.download);
  }
}

async function guard(route) {
  const request = route.request();
  try {
    if (!await allowed(request.url())) return await route.abort();
    // Playwright's ordinary route handler can skip the next hop after a
    // redirect. Inspect redirects before handing the response to the browser.
    const response=await route.fetch({maxRedirects:0,timeout:14000});
    try {
      const location=response.headers().location;
      if(location && response.status()>=300 && response.status()<400){
        const next=new URL(location,request.url());
        if (!await allowed(next.href)) return await route.abort();
      }
      const headers=response.headers();
      const disposition=headers['content-disposition']||'';
      const offered=/^attachment/i.test(disposition);
      const filenames=[...disposition.matchAll(/(?:^|;)\s*filename\*?\s*=\s*(?:"([^"]+)"|([^;]+))/ig)]
        .map(m=>decodeURIComponent((m[1]||m[2]).trim().replace(/^UTF-8''/i,'')));
      const explicit=awaitingDownload && request.url()===awaitingDownload.target;
      const media=/^(?:audio\/|video\/|image\/|application\/(?:pdf|octet-stream))/i.test(headers['content-type']||'');
      if(offered || (explicit&&media)){
        if(!awaitingDownload){
          unexpectedDownload=true;
          return await route.abort();
        }
        if(filenames.some(name=>!safeBasename(name)) || new URL(request.url()).host!==awaitingDownload.host||Number(headers['content-length'])>MAX_BYTES||
            /(?:executable|x-msdownload|x-sharedlib|javascript|text\/html|image\/svg)/i.test(headers['content-type']||'')){
          awaitingDownload.deliver(null);
          return await route.abort();
        }
        if(!offered) return await route.fulfill({response,headers:{...headers,'content-disposition':'attachment'}});
      }
      await route.fulfill({response});
    } finally { await response.dispose(); }
  } catch { await route.abort().catch(()=>{}); }
}

async function shutdown(){
  const owned = browser;
  browser=page=lastURL=null;
  references.clear();generation++;
  if(owned)await owned.close().catch(()=>{});
}

async function launch(){
  if(page && !page.isClosed())return true;
  await shutdown();
  const env={};
  for(const key of ['PATH','HOME','LANG','LC_ALL','DISPLAY','WAYLAND_DISPLAY','XDG_RUNTIME_DIR','XDG_SESSION_TYPE','XAUTHORITY','TMPDIR','FONTCONFIG_PATH','DBUS_SESSION_BUS_ADDRESS']){
    if(process.env[key])env[key]=process.env[key];
  }
  for(const [engine,exe] of binaries()){
    try{
      browser=await engine.launch({executablePath:exe,env,headless:false,timeout:12000,
        ...(engine===chromium ? {chromiumSandbox:true} : {})});
      const context=await browser.newContext({acceptDownloads:true,serviceWorkers:'block',viewport:null});
      await context.route('**/*',guard);
      await context.routeWebSocket('**/*',ws=>ws.close());
      page=await context.newPage();
      page.setDefaultTimeout(4500);
      page.on('dialog',d=>d.dismiss().catch(()=>{}));
      page.on('popup',popup=>popup.close().catch(()=>{}));
      page.on('filechooser',()=>{});
      page.on('download',d=>{
        const pending=awaitingDownload;
        if(!pending||pending.download){
          unexpectedDownload=true;
          void discard(d);
        }else{
          pending.download=d;
          pending.deliver(d);
        }
      });
      page.on('framenavigated',frame=>{
        if(page && frame===page.mainFrame()){
          references.clear();generation++;
        }
      });
      return true;
    } catch { await shutdown(); }
  }
  return false;
}

// Only this fixed inspection code runs in the page. It never reads input
// values, storage, hidden fields, cookies or complete document markup.
function visiblePage(){
  const selector='a[href],button,input,textarea,[role="button"],[role="link"],[role="searchbox"],[role="textbox"],[role="checkbox"],[role="radio"]';
  const visible=e=>{
    const b=e.getBoundingClientRect(),s=getComputedStyle(e);
    return b.width>0 && b.height>0 && b.top<innerHeight && b.left<innerWidth && b.bottom>0 && b.right>0 &&
      s.visibility==='visible' && Number(s.opacity)>0 && !e.closest('[hidden],[inert],[aria-hidden="true"]');
  };
  const controls=[];
  for(const e of document.querySelectorAll(selector)){
    if(visible(e))controls.push(e);
    if(controls.length>=50)break;
  }
  const lines=[];
  if(document.body){
    const it=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
    let node, walked=0;
    while((node=it.nextNode())&&walked++<6000&&lines.length<80){
      const e=node.parentElement;
      if(!e||!node.textContent.trim()||e.closest(selector+',script,style,noscript,template,form,label,select,option,pre,code,[contenteditable],[role="form"],[role="textbox"]')||!visible(e))continue;
      lines.push(node.textContent.trim().slice(0,200));
    }
  }
  return {controls,brief:lines.join(' ')};
}

function describe(e){
  if(!e.isConnected || e.closest('[inert],[hidden],[aria-hidden="true"],[aria-disabled="true"],[contenteditable]') || e.matches(':disabled'))return null;
  const r=e.getBoundingClientRect();
  if(!r.width||!r.height||r.top>=innerHeight||r.bottom<=0||r.left>=innerWidth||r.right<=0)return null;
  const style=getComputedStyle(e);
  if(style.visibility!=='visible'||Number(style.opacity)===0||style.pointerEvents==='none')return null;
  const tag=e.tagName.toLowerCase(),type=(e.getAttribute('type')||'').toLowerCase();
  if(tag==='input'&&!['','text','search','button','submit','checkbox','radio','file'].includes(type))return null;
  const role=e.getAttribute('role')||tag;
  const upload=tag==='input'&&type==='file';
  if(upload&&e.hasAttribute('webkitdirectory'))return null;
  const caption=tag==='input' && ['button','submit'].includes(type)?e.getAttribute('value'):
    tag==='input'||tag==='textarea'?'':e.innerText;
  const label=(e.getAttribute('aria-label')||caption||e.getAttribute('title')||e.getAttribute('placeholder')||
    e.labels?.[0]?.innerText||(upload?'Choose file':'')).trim().replace(/\s+/g,' ');
  if(!label||label.length>250)return null;
  const form=e.form||e.closest('form');
  if(form?.querySelector('input[type="password"],[autocomplete^="cc-"],[autocomplete="one-time-code"]'))return null;
  const target=e.closest('a[href]')?.href||'';
  const action=e.hasAttribute('formaction')?e.formAction:form?.action||'';
  const info=[e.getAttribute('aria-label'),e.getAttribute('title'),caption,e.name,e.id,e.autocomplete,e.getAttribute('placeholder'),form?.name,form?.id].join(' ');
  const fill=(tag==='textarea'||(tag==='input'&&['','text','search'].includes(type)))&&!e.readOnly;
  const download=!!e.closest('a[download]')||target.startsWith('blob:');
  const filename=e.closest('a[download]')?.getAttribute('download')||'';
  return {tag,type,role,label,info,fill,upload,download,filename,target,action,method:e.formMethod||form?.method||'',destination:e.target||form?.target||''};
}

function safe(control) {
  if(!control||protectedText(control.label+' '+control.info))return false;
  if(control.fill && /(?:email|phone|address|street|postal|zip|birthday|username|personal|dane osobowe|telefon|adres|nazwisko|imie|kod pocztowy|(?:^| )name(?: |$))/i.test(normalize(control.info)))return false;
  if(control.target?.startsWith('blob:')){
    return !control.upload && !control.fill && !control.action && new URL(control.target).origin===new URL(page.url()).origin;
  }
  return [control.target,control.action].every(raw=>!raw || (!!address(raw)&& !protectedURL(raw)));
}

function result(ok,text,targets={},origins={}){
  const u=address(page?.url());
  return {ok,text,targets,origins,host:u?.host||''};
}

async function snapshot(){
  if(!page||page.isClosed())return result(false,'Open a website first.');
  const url=page.url(),stamp=generation;
  if(!address(url))return result(false,badURL);
  if(protectedURL(url))return result(false,manual);
  const old=references,next=new Map(),targets={},origins={},controls=[];
  const data=await page.evaluateHandle(visiblePage);
  const brief=redact(await data.evaluate(v=>v.brief)).slice(0,1800);
  const handles=await data.getProperty('controls');
  const current=await handles.getProperties();
  await data.dispose();await handles.dispose();
  let handoff=false;
  for(const h of current.values()){
    const item=h.asElement();
    if(!item)continue;
    const desc=await item.evaluate(describe).catch(()=>null);
    if(!safe(desc)){
      if(desc&&protectedText(desc.label+' '+desc.info))handoff=true;
      await item.dispose();continue;
    }
    const label=redact(desc.label).slice(0,90);
    if(!label){await item.dispose();continue;}
    const signature=JSON.stringify(desc);
    let ref;
    for(const [number,previous] of old){
      if(previous.signature===signature&&await previous.item.evaluate((e,other)=>e===other,item).catch(()=>false)){
        ref=number;break;
      }
    }
    if(!ref)ref=String(++serial);
    const kind=desc.upload?'upload':desc.download?'download':desc.fill?'field':desc.target?'link':'button';
    origins[ref]=fileControlHost(desc);
    const targetHost=desc.target||origins[ref]!==new URL(url).host ? origins[ref] : '';
    const title=kind+' · '+label+(targetHost?' → '+targetHost:'');
    controls.push('['+ref+'] '+title);targets[ref]=title;
    next.set(ref,{item,signature,stamp});
  }
  for(const previous of old.values())await previous.item.dispose().catch(()=>{});
  if(page.url()!==url||stamp!==generation)return result(false,changed);
  references=next;lastURL=url;
  return result(true,[new URL(url).host,brief,...controls,handoff?'Some controls require you to take over in the browser. Do not automate sign-in, checkout, orders or payment.':''].filter(Boolean).join('\n'),targets,origins);
}

async function run(q){
  unexpectedDownload=false;
  if(!q||typeof q.action!=='string')return result(false,invalid);
  if(q.action==='close'){await shutdown();return result(true,'Browser closed.');}
  if(q.action==='open'){
    if(!await allowed(q.url))return result(false,badURL);
    if(protectedURL(q.url))return result(false,manual);
    if(!await launch())return result(false,'Could not start a sandboxed browser. Install Playwright Chromium or Firefox.');
    await page.goto(q.url,{waitUntil:'domcontentloaded',timeout:22000});
  }else if(!page||page.isClosed())return result(false,'Open a website first.');
  else if(q.action==='back')await page.goBack({waitUntil:'domcontentloaded',timeout:18000});
  else if(q.action==='scroll'){
    if(!['up','down'].includes(q.direction))return result(false,invalid);
    await page.mouse.wheel(0,q.direction==='up'?-540:540);
  }else if(['click','fill','upload','download'].includes(q.action)){
    const saved=references.get(String(q.ref));
    if(!saved||saved.stamp!==generation||page.url()!==lastURL)return result(false,changed);
    if(protectedURL(page.url()))return result(false,manual);
    // Wait for the element to settle before the final role/target comparison.
    if(['click','upload','download'].includes(q.action)){
      try{await saved.item.click({trial:true,timeout:1400});}catch{return result(false,changed);}
    }
    const now=await saved.item.evaluate(describe).catch(()=>null);
    if(!now||saved.stamp!==generation||page.url()!==lastURL||JSON.stringify(now)!==saved.signature)return result(false,changed);
    if(!safe(now))return result(false,manual);
    if(now.upload&&q.action!=='upload')return result(false,'Use upload on the file control with an attached file.');
    if(now.download&&q.action!=='download')return result(false,useDownload);
    if(q.action==='upload'){
      const file=q.uploadPath;
      if(!now.upload||typeof file!=='string'||!path.isAbsolute(file)||typeof q.uploadIdentity!=='string')return result(false,'Select a visible upload control and an attached file.');
      const name=path.basename(file);
      if(!safeBasename(name))return result(false,unsafeFile);
      const buffer=await fileBytes(file,q.uploadIdentity).catch(()=>null);
      if(!buffer)return result(false,unsafeFile);
      if(saved.stamp!==generation||page.url()!==lastURL||JSON.stringify(await saved.item.evaluate(describe))!==saved.signature)return result(false,changed);
      await saved.item.setInputFiles({name,mimeType:typeOf(file),buffer},{timeout:10000});
      await page.waitForTimeout(300);
      const response=await snapshot();
      response.text='File selected. Check whether the page needs a separate submit action.\n'+response.text;
      return response;
    }else if(q.action==='download'){
      if(now.fill||now.upload)return result(false,'Use download on a visible file link or download button.');
      return downloadFile(q.downloadDir,now,saved.item);
    }else if(q.action==='fill'){
      if(!now.fill||typeof q.text!=='string'||q.text.length>500||/[\x00-\x1f]/.test(q.text)||redact(q.text)!==q.text.trim().replace(/\s+/g,' ')||sensitive.test(normalize(q.text)))return result(false,manual);
      await saved.item.fill(q.text,{timeout:1500});
    }else{
      await saved.item.click({timeout:1800});
    }
  }else if(q.action!=='read')return result(false,invalid);
  if(q.action!=='read')await page.waitForTimeout(230);
  if(unexpectedDownload)return result(false,useDownload);
  return snapshot();
}

const input=readline.createInterface({input:process.stdin,crlfDelay:Infinity});
async function end(){
  await shutdown();process.exit(0);
}
process.on('SIGTERM',end);process.on('SIGINT',end);
(async()=>{
  for await (const line of input){
    let reply;
    try{reply=await run(JSON.parse(line));}
    catch {reply=result(false,unexpectedDownload?useDownload:'Browser action failed or navigation was blocked. Read the current page before retrying.');}
    process.stdout.write(JSON.stringify(reply)+'\n');
  }
  await shutdown();
})().catch(end);
