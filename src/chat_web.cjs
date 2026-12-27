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
const CHANGED = 'Conversation changed. Open the intended ChatGPT chat again.';
const DRAFT = 'The ChatGPT window has a draft or attachment. Finish or clear it there first.';
const UNCERTAIN = 'Could not verify the submission. Check the ChatGPT window before sending again.';
const UNAVAILABLE = 'ChatGPT is unavailable or its layout changed. Open ChatGPT in your regular browser.';
const EDITOR = '#prompt-textarea:is([contenteditable=true],textarea):visible, textarea[data-testid="prompt-textarea"]:visible';
const SIDEBAR = ':is(aside,nav,#stage-slideover-sidebar,[data-testid="sidebar"],[data-testid="history-sidebar"]):not(main *):visible';
const LINKS = SIDEBAR+' a[href*="/c/"]:not([aria-hidden=true] *,[aria-hidden=true],[inert] *):visible';
const MESSAGES = 'main [data-message-author-role]:is([data-message-author-role=user],[data-message-author-role=assistant]):visible';
const BUTTON = 'button:is([data-testid="send-button"],[data-testid="composer-submit-button"],[aria-label="Send prompt"],[aria-label="Wyślij polecenie"]):visible';
const STOP = 'button:is([data-testid="stop-button"],[data-testid="composer-stop-button"],[aria-label="Stop generating"],[aria-label="Zatrzymaj generowanie"]):visible,main .result-streaming:visible,main [data-is-streaming=true]:visible';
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

async function close() {
  const owned = browser;
  browser = page = lastSend = null;
  if (owned) await owned.close().catch(()=>{});
  return {ok:true};
}

async function connect() {
  if (page && !page.isClosed()) {
    await page.bringToFront();
    return {ok:true};
  }
  await close();
  const env = {};
  for (const k of ['PATH','HOME','LANG','LC_ALL','DISPLAY','WAYLAND_DISPLAY','XDG_RUNTIME_DIR','XDG_SESSION_TYPE','XAUTHORITY','TMPDIR','FONTCONFIG_PATH','DBUS_SESSION_BUS_ADDRESS']) {
    if (process.env[k]) env[k] = process.env[k];
  }
  for (const [engine,exe] of binaries()) {
    try {
      browser = await engine.launch({executablePath:exe,env,headless:false,timeout:14000,
        ...(engine===chromium ? {chromiumSandbox:true} : {})});
      const context = await browser.newContext({acceptDownloads:false,viewport:null});
      page = await context.newPage();
      page.setDefaultTimeout(4000);
      break;
    } catch { await close(); }
  }
  if (!page) return fail('Could not launch a separate browser. Open ChatGPT in your regular browser.');
  try {
    await page.goto(ORIGIN+'/',{waitUntil:'domcontentloaded',timeout:22000});
  } catch {
    await close();
    return fail(UNAVAILABLE);
  }
  return {ok:true};
}

async function signedIn() {
  if (current() === null) return false;
  const loggedOut = page.locator(':is([data-testid="login-button"],[data-testid="signup-button"],a[href^="/auth/login"]):visible');
  if (await loggedOut.count()) return false;
  // Only test for the presence of the visible account control. Never inspect it.
  const profile = page.locator(':is([data-testid="accounts-profile-button"],[data-testid="profile-button"],[data-testid="user-menu-button"],[data-testid="profile-menu-button"]):visible');
  return !!await profile.count() || !!await page.locator(LINKS).count();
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
  return editor.evaluate(e=>{
    const value = e instanceof HTMLTextAreaElement ? e.value : e.innerText;
    const form = e.closest('form') || e.closest('[data-testid="composer"]');
    const attachments = form?.querySelectorAll('[data-testid*="attachment-preview"],[data-testid*="file-preview"],[data-testid*="remove-file"],[data-testid*="remove-attachment"],[aria-label^="Remove file"],[aria-label^="Remove attachment"],[aria-label^="Usuń załącznik"]');
    return !!value.trim() || !!e.querySelector('img,[contenteditable=false]') ||
      Array.from(attachments||[]).some(a=>a.getClientRects().length>0);
  });
}

// Never navigate away from a draft. No command acts on a sign-in page.
async function navigate(id) {
  const old = current();
  if (old===null || !await signedIn()) return fail(LOGIN);
  if (old===id && (id || page.url()===ORIGIN+'/')) return null;
  const editor = page.locator(EDITOR);
  if (await editor.count()!==1 || await draft(editor)) return fail(DRAFT);
  if (await page.locator(STOP).count()) return fail('Wait for ChatGPT to finish replying.');
  if (current()!==old) return fail(CHANGED);
  await page.goto(ORIGIN+(id?'/c/'+id:'/'),{waitUntil:'domcontentloaded',timeout:22000});
  await page.locator(id?MESSAGES:EDITOR).first().waitFor({state:'visible', timeout:12000});
  if (current()!==id) return fail(CHANGED);
  return await signedIn()?null:fail(LOGIN);
}

const normalized = text => text.replace(/\s+/g,' ').trim();
async function send(id,text) {
  if (typeof text!=='string' || !text.trim() || text.includes('\0')) return fail('Enter a text message.');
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
  await field.fill(text);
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
  if (!['list','open','read','send'].includes(q?.action)) return fail('Unknown ChatGPT action.');
  if (q.action!=='list' && (typeof q.id!=='string' || !(q.action==='send' && q.id==='') && !VALID_ID.test(q.id))) {
    return fail('Invalid ChatGPT conversation ID.');
  }
  if (!await signedIn()) return fail(LOGIN);
  if (q.action==='list') {
    if (!await page.locator(SIDEBAR).count()) return fail('Expand the ChatGPT sidebar and refresh.');
    const data=await rows();
    return current()===null?fail(CHANGED):{ok:true,rows:data};
  }
  if (q.action==='send') return send(q.id,q.text);
  if (q.action==='open') {
    const issue=await navigate(q.id);
    if (issue) return issue;
  }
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
