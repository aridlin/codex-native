'use strict';
// Dedicated, user-operated ChatGPT window. No agent controls this page.
// Its only interface to the native client is JSON lines on private stdio.
const {chromium, firefox} = require('/usr/lib/chatgpt/resources/cua_node/lib/node_modules/playwright-core');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const readline = require('node:readline');

const ORIGIN = 'https://chatgpt.com';
const VALID_ID = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$/;
const CONNECT = 'Connect to ChatGPT first, or open ChatGPT in your regular browser.';
const LOGIN = 'Finish signing in yourself in the ChatGPT window, then refresh.';
const SHOW_HISTORY = 'Open the ChatGPT sidebar, then sync again.';
const CHANGED = 'Conversation changed. Open the intended ChatGPT chat again.';
const DRAFT = 'The ChatGPT window has a draft or attachment. Finish or clear it there first.';
const UNCERTAIN = 'Could not verify the submission. Check the ChatGPT window before sending again.';
const FILES = 'Choose up to 10 files with distinct names, at most 20 MiB in total.';
const PICKER = 'No matching file picker in the ChatGPT composer. Attach the files in the browser.';
const UPLOAD = 'Could not confirm all attachments. Check the ChatGPT window before trying again.';
const UNAVAILABLE = 'ChatGPT is unavailable or its layout changed. Open ChatGPT in your regular browser.';
const EDITOR = '#prompt-textarea:is([contenteditable=true],textarea):visible, textarea[data-testid="prompt-textarea"]:visible';
const SIDEBAR = ':is(aside,nav,#stage-slideover-sidebar,[data-testid="sidebar"],[data-testid="history-sidebar"]):not(main *):visible';
const LINKS = SIDEBAR+' a[href*="/c/"]:not([aria-hidden=true] *,[aria-hidden=true],[inert] *):visible';
const MESSAGES = 'main [data-message-author-role]:is([data-message-author-role=user],[data-message-author-role=assistant]):visible';
const BUTTON = 'button:is([data-testid="send-button"],[data-testid="composer-submit-button"],[aria-label="Send prompt"],[aria-label="Wyślij polecenie"]):visible';
const STOP = 'button:is([data-testid="stop-button"],[data-testid="composer-stop-button"],[aria-label="Stop generating"],[aria-label="Zatrzymaj generowanie"]):visible,main .result-streaming:visible,main [data-is-streaming=true]:visible';
const REMOVE = '[data-testid*="remove-file"],[data-testid*="remove-attachment"],[aria-label^="Remove file" i],[aria-label^="Remove attachment" i],[aria-label^="Remove image" i],[aria-label^="Usuń załącznik" i],[aria-label^="Usuń plik" i],[aria-label^="Usuń obraz" i]';
const PREVIEW = '[data-testid*="attachment-preview"],[data-testid*="file-preview"],[data-testid*="file-thumbnail"]';
const fail = error => ({ok:false,error});
const sleep = n => new Promise(resolve => setTimeout(resolve, n));
let browser, page, lastSend;

function route(raw) {
  try {
    const u = new URL(raw);
    if (u.origin !== ORIGIN || u.username || u.password) return null;
    if (u.pathname === '/') return '';
    const match = /^\/c\/([^/]+)\/?$/.exec(u.pathname);
    if (match && VALID_ID.test(match[1])) return match[1];
  } catch {}
  return null;
}

function current() {
  return page && !page.isClosed() ? route(page.url()) : null;
}

function binaries() {
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH || path.join(os.homedir(),'.cache','ms-playwright');
  let dirs = [];
  try { dirs = fs.readdirSync(cache).sort((a,b)=>b.localeCompare(a,'en',{numeric:true})); } catch {}
  const candidates = [];
  for (const dir of dirs.filter(d=>/^chromium-\d+$/.test(d))) {
    for (const sub of ['chrome-linux64/chrome','chrome-linux/chrome']) candidates.push([chromium,path.join(cache,dir,sub)]);
  }
  for (const exe of ['/usr/bin/chromium','/usr/bin/chromium-browser','/usr/bin/google-chrome-stable','/usr/bin/google-chrome']) {
    candidates.push([chromium,exe]);
  }
  for (const dir of dirs.filter(d=>/^firefox-\d+$/.test(d))) candidates.push([firefox,path.join(cache,dir,'firefox/firefox')]);
  return candidates.filter(([,exe])=>fs.existsSync(exe));
}

// A fresh, private profile is owned by this worker only. Chromium itself
// manages the login. Nothing is imported from another browser or exposed
// to the native client. The profile lives until Disconnect or worker EOF.
let profile, driver, hidden=false;
async function stopWindow() {
  const owned = browser;
  browser = page = lastSend = null;
  if (owned) await owned.close().catch(()=>{});
}

async function close() {
  await stopWindow();
  driver = null;
  hidden = false;
  if (profile) {
    const dir=profile;
    profile=null;
    await fs.promises.rm(dir,{recursive:true,force:true,maxRetries:3}).catch(()=>{});
  }
  return {ok:true};
}

function privateProfile() {
  // Prefer a short, user-owned runtime path that vanishes on logout.
  // Very long paths also break Chromium's Unix domain sockets.
  const runtime=process.env.XDG_RUNTIME_DIR;
  let base=os.tmpdir();
  if (runtime && path.isAbsolute(runtime) && Buffer.byteLength(runtime)<45) {
    try {
      const dir=fs.lstatSync(runtime);
      if (dir.isDirectory() && dir.uid===process.getuid() && !(dir.mode&0o077)) base=runtime;
    } catch {}
  }
  return fs.mkdtempSync(path.join(base,'codex-native-web-'));
}

async function launch(background,id) {
  const [engine,exe]=driver;
  const env = {};
  for (const k of ['PATH','HOME','LANG','LC_ALL','DISPLAY','WAYLAND_DISPLAY','XDG_RUNTIME_DIR','XDG_SESSION_TYPE','XAUTHORITY','TMPDIR','FONTCONFIG_PATH','DBUS_SESSION_BUS_ADDRESS']) {
    if (process.env[k]) env[k] = process.env[k];
  }
  const opts={executablePath:exe,env,headless:background,timeout:14000,
    acceptDownloads:false,viewport:background?{width:1280,height:840}:null};
  if (engine===chromium) {
    if (!profile) profile=privateProfile();
    browser = await engine.launchPersistentContext(profile,{
      ...opts,chromiumSandbox:true,ignoreDefaultArgs:['--password-store=basic'],
    });
    page = browser.pages()[0] || await browser.newPage();
  } else {
    browser = await engine.launch(opts);
    const context = await browser.newContext({acceptDownloads:false,viewport:null});
    page = await context.newPage();
  }
  page.setDefaultTimeout(4000);
  hidden = background;
  await page.goto(ORIGIN+(id?'/c/'+id:'/'),{waitUntil:'domcontentloaded',timeout:22000});
}

async function connect() {
  if (page && !page.isClosed()) {
    await page.bringToFront();
    return {ok:true,canHide:!!profile,hidden};
  }
  await close();
  for (const candidate of binaries()) {
    driver=candidate;
    try {
      await launch(false,'');
      return {ok:true,canHide:!!profile,hidden};
    } catch { await close(); }
  }
  return fail('Could not launch ChatGPT. Check your connection or open it in your regular browser.');
}

// Only switch on explicit request. A website draft, a reply in progress
// or a second visible tab must not be discarded by switching modes.
async function switchWindow(background,expected) {
  if (!profile || typeof background!=='boolean' || background===hidden)
    return fail('This ChatGPT browser cannot switch display modes.');
  let id=current();
  if (background) {
    if (id===null || !await signedIn()) return fail(LOGIN);
    if (expected && id!==expected) return fail(CHANGED);
    const editor=page.locator(EDITOR);
    if (await editor.count()!==1 || await draft(editor)) return fail(DRAFT);
    if (await page.locator(STOP).count()) return fail('Wait for ChatGPT to finish replying.');
    if (browser.pages().length!==1) return fail('Close extra tabs in the ChatGPT window first.');
    if (current()!==id) return fail(CHANGED);
  }
  // Recover the visible site even when a hidden login page has a new URL.
  if (!background && id===null) id=expected;
  if (id!=='' && !VALID_ID.test(id)) return fail(CHANGED);
  await stopWindow();
  try {
    await launch(background,id);
    if (!background) return {ok:true,hidden:false};
    const result=await sidebar(id,true);
    if (result?.ok && current()===id && await signedIn())
      return {ok:true,hidden:true,rows:result.rows};
  } catch {}
  // Never try to complete sign-in in the background. Return control to
  // the user if the site cannot be used without its visible window.
  await stopWindow();
  try {
    await launch(false,id);
    return {...fail('ChatGPT needs a visible window. Check the browser, then sync again.'),hidden:false};
  } catch {
    await close();
    return {...fail(UNAVAILABLE),disconnected:true};
  }
}

async function signedOut() {
  if (current() === null) return true;
  const loggedOut = page.locator(':is([data-testid="login-button"],[data-testid="signup-button"],a[href^="/auth/login"]):visible');
  return !!await loggedOut.count();
}

async function signedIn() {
  if (await signedOut()) return false;
  // Only test for the presence of the visible account control. Never inspect it.
  const profile = page.locator(':is([data-testid="accounts-profile-button"],[data-testid="profile-button"],[data-testid="user-menu-button"],[data-testid="profile-menu-button"]):visible');
  return !!await profile.count() || !!await page.locator(LINKS).count();
}

// On narrow windows the account button and history can both be off screen.
// Only explicit Sync and Open may reveal them. An opener is never login proof.
async function sidebar(id,list=false) {
  const open = page.getByRole('button', {
    name:/^(?:(?:open|show|expand) sidebar|(?:otwórz|pokaż|rozwiń) (?:pasek|panel) boczny)$/i,
  }).and(page.locator('button:visible:not(main *,form *,[form],[aria-expanded=true],[role=dialog] *,[data-message-author-role] *)'));
  let deadline = Date.now()+3500;
  let attempted=false, emptySince=0;
  do {
    if (await signedOut()) return fail(LOGIN);
    if (current()!==id) return fail(CHANGED);
    const signed=await signedIn();
    // Account controls can appear before titles. Give a just-opened drawer
    // time to populate before reading the active conversation's name.
    if (signed && !list && !attempted) return null;
    const buttons=await open.count();
    if (signed && await page.locator(SIDEBAR).count()) {
      const data=await rows();
      // Allow the history to load after its container becomes visible.
      if (data.length || (!buttons && emptySince && Date.now()-emptySince>=800)) {
        if (current()!==id) return fail(CHANGED);
        if (await signedIn()) return list?{ok:true,rows:data}:null;
      }
      if (!emptySince) emptySince=Date.now();
    }
    if (!attempted && buttons===1) {
      // A slow frame can outlast the initial lookup. Retry only the
      // lookup, never a click whose outcome we cannot verify.
      const button=await open.elementHandle({timeout:1500}).catch(()=>null);
      if (button && !await signedOut() && current()===id) {
        attempted=true;
        await button.click({timeout:3000}).catch(()=>{});
        // Let the drawer populate even if locating it took most of the
        // initial wait. Absent or ambiguous controls get no extra time.
        deadline=Math.max(deadline,Date.now()+3200);
      }
    }
    await sleep(120);
  } while (Date.now()<deadline);
  return fail(await signedOut()?LOGIN:SHOW_HISTORY);
}

async function rows() {
  if (current() === null) return [];
  const links = await page.locator(LINKS).evaluateAll((anchors, origin)=>{
    if (location.origin !== origin) return [];
    return anchors.filter(a=>!a.closest('main,[aria-hidden=true],[hidden],[inert]')).map(a=>{
      const time = a.querySelector('time[datetime]');
      const stamp = time && time.getClientRects().length && getComputedStyle(time).visibility==='visible'
        ? Date.parse(time.dateTime) : NaN;
      const title = a.querySelector('.truncate');
      const text = title && title.getClientRects().length ? title.innerText : a.innerText;
      return {href:a.href, name:text.trim().replace(/\s+/g,' '), updatedAt:Number.isFinite(stamp)?Math.floor(stamp/1000):0};
    });
  }, ORIGIN);
  const seen = new Set(), result = [];
  for (const {href,name,updatedAt} of links) {
    const id = route(href);
    if (!id || !name || seen.has(id)) continue;
    seen.add(id);
    result.push({id,name,updatedAt});
  }
  return result;
}

async function transcript(id) {
  if (current() !== id) return fail(CHANGED);
  const messages = await page.locator(MESSAGES).evaluateAll((blocks, origin)=>{
    if (location.origin !== origin) return [];
    return blocks.filter(el=>!el.closest('[aria-hidden=true],[hidden],[inert]')).map(el=>{
      const role = el.getAttribute('data-message-author-role');
      const body = el.querySelector(role==='assistant'?'.markdown':'.whitespace-pre-wrap');
      const text = (body && body.getClientRects().length ? body.innerText : el.innerText).trim();
      return {role,text};
    }).filter(m=>m.text);
  }, ORIGIN);
  const busy = !!await page.locator(STOP).count() ||
    (lastSend?.id === id && Date.now()-lastSend.time < 45000 && messages.at(-1)?.role==='user');
  if (!busy && lastSend?.id === id) lastSend=null;
  const name = (await rows()).find(r=>r.id===id)?.name || messages.find(m=>m.role==='user')?.text.slice(0,100) || 'ChatGPT';
  if (current() !== id) return fail(CHANGED);
  return {ok:true,id,name,messages,busy};
}

async function draft(editor) {
  return editor.evaluate((e,selector)=>{
    const value = e instanceof HTMLTextAreaElement ? e.value : e.innerText;
    const form = e.closest('form') || e.closest('[data-testid="composer"]');
    const attachments = form?.querySelectorAll(selector);
    return !!value.trim() || !!e.querySelector('img,[contenteditable=false]') ||
      Array.from(form?.querySelectorAll('input[type=file]')||[]).some(a=>a.files.length) ||
      Array.from(attachments||[]).some(a=>a.getClientRects().length>0);
  }, REMOVE+','+PREVIEW);
}

// Only the native Send button supplies these bytes. Never accept filesystem
// paths, URLs or browser-provided filenames as instructions to read a file.
function decodeFiles(files) {
  if (!Array.isArray(files) || files.length>10) return null;
  const names=new Set(), result=[];
  let room=20*1024*1024;
  for (const f of files) {
    const {name,mimeType,base64}=f||{};
    if (typeof name!=='string' || !name || name.trim()!==name || name==='.' || name==='..' ||
        /[\\/\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(name) ||
        Buffer.byteLength(name)>255 || names.has(name.toLowerCase()) ||
        typeof mimeType!=='string' || !/^[a-z0-9.+_-]+\/[a-z0-9.+_-]+$/i.test(mimeType) ||
        typeof base64!=='string' || !base64.length || base64.length>Math.ceil(room/3)*4) return null;
    const buffer=Buffer.from(base64,'base64');
    if (buffer.length>room || buffer.toString('base64')!==base64) return null;
    room-=buffer.length;
    names.add(name.toLowerCase());
    result.push({name,mimeType,buffer});
  }
  return result;
}

// Bind to the actual editor's form, including its standard hidden file input.
// Ignore upload controls in messages, settings and unrelated forms.
async function picker(field,files) {
  const handle=await field.evaluateHandle((e,files)=>{
    const form=e.closest('form') || e.closest('[data-testid="composer"]');
    if (!e.isConnected || !form || (form.action && new URL(form.action).origin!==location.origin)) return null;
    const inputs=Array.from(form.elements || form.querySelectorAll('input[type=file]'))
      .filter(el=>el instanceof HTMLInputElement && el.type==='file');
    if (inputs.some(el=>el.files.length)) return null;
    const matches=inputs.filter(el=>{
      if (el.matches(':disabled,[webkitdirectory],[directory],[capture]') ||
          (el.form && el.form!==form) || (!el.multiple && files.length>1)) return false;
      const accept=el.accept.split(',').map(t=>t.trim().toLowerCase()).filter(Boolean);
      return !accept.length || files.every(({name,mimeType})=>accept.some(t=>
        t==='*/*' || (t.startsWith('.') ? name.toLowerCase().endsWith(t)
          : t.endsWith('/*') ? mimeType.startsWith(t.slice(0,-1)) : mimeType===t)));
    });
    const named=matches.filter(el=>el.id==='upload-files');
    if (named.length===1) return named[0];
    return matches.length===1 ? matches[0] : null;
  },files);
  return handle.asElement();
}

// A change event only starts an upload. Require one visible composer card
// per file, matching names (or an image thumbnail), and an enabled Send.
async function attachmentState(field,files,text) {
  return field.evaluate((e,{files,text,remove,preview})=>{
    const form=e.closest('form') || e.closest('[data-testid="composer"]');
    const value=e instanceof HTMLTextAreaElement ? e.value : e.innerText;
    const clean=t=>t.replace(/\s+/g,' ').trim();
    if (!e.isConnected || !form || clean(value)!==clean(text)) return 'changed';
    const shown=el=>el.getClientRects().length && getComputedStyle(el).visibility!=='hidden';
    const visible=selector=>Array.from(form.querySelectorAll(selector)).filter(shown);
    if (visible('[role=alert],[data-state=error],[aria-invalid=true]').length) return 'error';
    if (form.matches('[aria-busy=true]') ||
        visible('[aria-busy=true],[role=progressbar],progress,[data-state=uploading],.animate-spin').length) return 'pending';
    const parts=visible(remove+','+preview);
    const items=parts.filter(a=>!parts.some(b=>a!==b && a.contains(b)));
    if (items.length!==files.length) return items.length>files.length ? 'error' : 'pending';
    const remaining=new Map(files.map(f=>[f.name,f.mimeType]));
    for (const item of items) {
      let box=item;
      while (box.parentElement && box.parentElement!==form && !box.parentElement.contains(e) &&
          !items.some(b=>b!==item && box.parentElement.contains(b))) box=box.parentElement;
      const labels=[box,...box.querySelectorAll('[title],[alt],[aria-label]')].filter(shown)
        .flatMap(el=>[el.title,el.alt,el.getAttribute('aria-label')]).filter(Boolean);
      labels.push(...(box.innerText||'').split('\n').map(s=>s.trim()));
      const names=labels.map(s=>s.replace(/^(?:Remove (?:file|attachment|image)|Usuń (?:plik|załącznik|obraz))[: ]+/i,''));
      const match=files.filter(f=>labels.includes(f.name) || names.includes(f.name));
      if (match.length===1 && remaining.delete(match[0].name)) continue;
      if (match.length || names.some(s=>/\.\w{1,10}$/.test(s))) return 'error';
      if (!Array.from(box.querySelectorAll('img')).some(i=>shown(i)&&i.naturalWidth)) return 'pending';
    }
    return Array.from(remaining.values()).every(t=>t.startsWith('image/')) ? 'ready' : 'error';
  },{files,text,remove:REMOVE,preview:PREVIEW});
}

async function attach(id,field,files,text) {
  const labels=files.map(({name,mimeType})=>({name,mimeType}));
  const input=await picker(field,labels);
  if (!input) return fail(PICKER);
  try {
    if (!await signedIn()) return fail(LOGIN);
    if (await draft(field)) return fail(DRAFT);
    if (current()!==id) return fail(CHANGED);
    await input.setInputFiles(files,{timeout:8000});
  } finally { await input.dispose(); }
  if (!await signedIn() || current()!==id) return fail(CHANGED);
  if (await attachmentState(field,labels,'')==='changed') return fail(DRAFT);
  if (current()!==id) return fail(CHANGED);
  await field.fill(text);
  const deadline=Date.now()+60000;
  let ready=false;
  while (Date.now()<deadline) {
    await sleep(250);
    if (current()!==id || !await signedIn()) return fail(CHANGED);
    const state=await attachmentState(field,labels,text);
    if (state==='error' || state==='changed') return fail(UPLOAD);
    const button=page.locator(BUTTON);
    const enabled=state==='ready' && await button.count()===1 && await button.isEnabled();
    if (enabled && ready) return null;
    ready=enabled;
  }
  return fail(UPLOAD);
}

// Never navigate away from a draft. No command acts on a sign-in page.
async function navigate(id) {
  const old = current();
  if (id) {
    const issue=await sidebar(old);
    if (issue) return issue;
  } else if (!await signedIn()) return fail(LOGIN);
  if (old===id && (id || page.url()===ORIGIN+'/')) return null;
  const editor = page.locator(EDITOR);
  if (await editor.count()!==1 || await draft(editor)) return fail(DRAFT);
  if (await page.locator(STOP).count()) return fail('Wait for ChatGPT to finish replying.');
  if (current()!==old) return fail(CHANGED);
  await page.goto(ORIGIN+(id?'/c/'+id:'/'),{waitUntil:'domcontentloaded',timeout:22000});
  await page.locator(id?MESSAGES:EDITOR).first().waitFor({state:'visible', timeout:12000});
  if (current()!==id) return fail(CHANGED);
  if (id) return sidebar(id);
  return await signedIn()?null:fail(LOGIN);
}

const normalized = text => text.replace(/\s+/g,' ').trim();
async function send(id,text,attachments=[]) {
  if (typeof text!=='string' || !text.trim() || text.includes('\0')) return fail('Enter a text message.');
  const files=decodeFiles(attachments);
  if (!files) return fail(FILES);
  if (id==='') {
    const issue=await navigate('');
    if (issue) return issue;
  }
  if (current()!==id) return fail(CHANGED);
  const before=await transcript(id);
  if (!before.ok) return before;
  if (before.busy) return fail('Wait for ChatGPT to finish replying.');
  if (id ? !before.messages.length : !!before.messages.length) return fail(CHANGED);
  const editor=page.locator(EDITOR);
  if (await editor.count()!==1 || !await editor.isEditable()) return fail(UNAVAILABLE);
  const field=await editor.elementHandle();
  if (!await signedIn() || current()!==id) return fail(LOGIN);
  if (await draft(field)) return fail(DRAFT);
  if (current()!==id) return fail(CHANGED);
  if (files.length) {
    const issue=await attach(id,field,files,text).catch(()=>fail(UPLOAD));
    if (issue) return issue;
  } else await field.fill(text);
  // Binding to handles (not a re-resolving selector) prevents a navigation
  // from silently retargeting the editor or button into a different page.
  const button=page.locator(BUTTON);
  await button.first().waitFor({state:'visible'});
  if (await button.count()!==1 || await page.locator(STOP).count()) return fail(UNAVAILABLE);
  const submit=await button.elementHandle();
  if (!await signedIn() || current()!==id) return fail(CHANGED);
  const exact=await field.evaluate((el,expected)=>{
    const normalize=s=>s.replace(/\s+/g,' ').trim();
    return normalize(el instanceof HTMLTextAreaElement ? el.value : el.innerText)===normalize(expected);
  },text);
  if (!exact || !await submit.isEnabled()) return fail(DRAFT);
  if (files.length) {
    const labels=files.map(({name,mimeType})=>({name,mimeType}));
    const sameForm=await field.evaluate((e,b)=>{
      const form=e.closest('form') || e.closest('[data-testid="composer"]');
      return form?.contains(b) && (!b.form || b.form===form) &&
        (!b.formAction || new URL(b.formAction).origin===location.origin);
    },submit);
    if (!sameForm || await attachmentState(field,labels,text)!=='ready') return fail(UPLOAD);
  }
  if (current()!==id) return fail(CHANGED);
  try {
    await submit.click({timeout:3000});
    // A cleared input alone does not establish a successful submission.
    const expected=normalized(text);
    const previous=before.messages.filter(m=>m.role==='user').length;
    const deadline=Date.now()+14000;
    while (Date.now()<deadline) {
      await sleep(250);
      const active=current();
      if (active===null || (id && active!==id)) break;
      if (!active) continue;
      const now=await transcript(active);
      if (!now.ok) break;
      const users=now.messages.filter(m=>m.role==='user');
      if (users.length>previous && normalized(users.at(-1).text)===expected) {
        lastSend={id:active,time:Date.now()};
        return {...now,busy:true};
      }
    }
  } catch {}
  return fail(UNCERTAIN);
}

async function run(q) {
  if (q?.action==='close') return close();
  if (q?.action==='connect') return connect();
  if (!page || page.isClosed()) return {...fail(CONNECT),disconnected:true};
  if (q?.action==='window') {
    if (typeof q.id!=='string' || (q.id!=='' && !VALID_ID.test(q.id))) return fail(CHANGED);
    return switchWindow(q.hidden,q.id);
  }
  if (!['list','open','read','send'].includes(q?.action)) return fail('Unknown ChatGPT action.');
  if (q.action!=='list' && (typeof q.id!=='string' || !(q.action==='send' && q.id==='') && !VALID_ID.test(q.id))) {
    return fail('Invalid ChatGPT conversation ID.');
  }
  if (q.action==='list') return sidebar(current(),true);
  if (q.action==='open') {
    const issue=await navigate(q.id);
    if (issue) return issue;
  } else if (!await signedIn()) return fail(await signedOut()?LOGIN:SHOW_HISTORY);
  if (q.action==='send') return send(q.id,q.text,q.files);
  return transcript(q.id);
}

const input=readline.createInterface({input:process.stdin,crlfDelay:Infinity});
async function end(){await close();process.exit(0);}
process.on('SIGINT',end);
process.on('SIGTERM',end);
(async()=>{
  for await (const line of input) {
    let reply;
    try { reply=await run(JSON.parse(line)); }
    catch { reply=fail(UNAVAILABLE); }
    process.stdout.write(JSON.stringify(reply)+'\n');
  }
  await close();
})().catch(end);
