// The page Try in a browser without a window: `cargo xtask web test [chromium|firefox] [--update] [--pictures FOLDER]`.
//
// It goes through the page as a visitor does, with real keys and a real mouse, and compares the canvas with the
// pictures in ../golden. `--update` writes those anew: look at each before you commit it. `--pictures` also keeps the
// whole page as it was seen on a desktop and on a phone. Node 22 or later, no packages; everything stays on 127.0.0.1.
//
// How the two browsers are started and spoken to follows tests/web/try.mjs of the sister project Orpheus, MIT OR
// Apache-2.0.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '../../..');
const TARGET = resolve(ROOT, process.env.CARGO_TARGET_DIR ?? 'target');
const GOLDEN = join(HERE, '../golden');
const args = process.argv.slice(2);
const isUpdate = args.includes('--update');
const pictures = args.includes('--pictures') ? resolve(args[args.indexOf('--pictures') + 1]) : null;
const browser = args.find((a) => a === 'chromium' || a === 'firefox') ?? 'chromium';

if (!existsSync(join(TARGET, 'site/try/pkg/hand_web_bg.wasm'))) {
  console.error('target/site/try/pkg is missing: run `cargo xtask web` first');
  process.exit(2);
}

// -- the server: the page in a small frame, with the rules of the site's --

const RULES = "default-src 'none'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self'; " +
  "script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; connect-src 'self'; base-uri 'none'; form-action 'none'";
const TYPES = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png',
  '.wasm': 'application/wasm' };
const PLACES = [
  ['/try/pkg/', join(TARGET, 'site/try/pkg')], ['/try/', join(ROOT, 'site/try')], ['/golden/', GOLDEN],
  ['/', join(ROOT, 'site')],
];
const frame = () => `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Try it</title>
<meta name="viewport" content="width=device-width, initial-scale=1"><link rel="icon" href="data:,">
<link rel="stylesheet" href="../style.css"><link rel="stylesheet" href="try.css">
<script type="module" src="try.js"></script></head><body><main>${readFileSync(join(ROOT, 'site/try/try.html'), 'utf8')}
</main></body></html>`;

const server = createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (stalled && path.endsWith(stalled.name)) {
    if (stalled.isHalf) return res.writeHead(200, { 'content-type': TYPES[extname(path)] }).write(Buffer.alloc(9999));
    return void stalled.waits.push(() => answer(req, res));
  }
  return answer(req, res);
});
/// What the server does not answer for now, or only half, and what has asked for it.
let stalled = null;
function answer(req, res) {
  const path = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  const head = { 'content-security-policy': RULES, 'cache-control': 'no-store' };
  if (path === '/try/') return res.writeHead(200, { ...head, 'content-type': TYPES['.html'] }).end(frame());
  const [start, folder] = PLACES.find(([p]) => path.startsWith(p));
  const file = normalize(join(folder, path.slice(start.length)));
  if (!file.startsWith(folder) || !existsSync(file) || !extname(file)) return res.writeHead(404, head).end();
  return res.writeHead(200, { ...head, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' })
    .end(readFileSync(file));
}
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const URL_OF_PAGE = `http://127.0.0.1:${server.address().port}/try/`;

// -- the browsers --

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const profile = mkdtempSync(join(tmpdir(), 'hand-web-'));
// The same day and the same minute each time, or so many hours later. The clock still goes. And what a browser may do
// at a bad moment: its store never answers, or a page that one cannot see has HandOS open.
const CLOCK = `{
  let test = {};
  try { test = JSON.parse(localStorage.getItem('test') ?? '{}'); } catch { /* Not on this page. */ }
  const base = Date.UTC(2026, 5, 15, 9, 41, 0) + (test.hours ?? 0) * 3600e3;
  Date.now = () => base + Math.floor(performance.now());
  if (test.store === 'silent') IDBFactory.prototype.open = () => ({});
  if (test.lock) navigator.locks.request('handos-try', () => new Promise((ok) => { window.testLetGo = ok; }));
}`;
const complaints = [];
/// What a page beside this one says once it has made up its mind.
const STATE = "document.getElementById('try-state')?.textContent ?? ''";
async function settled(ask) {
  for (let i = 0; ; i++) {
    const result = await ask();
    if (i > 100 || (result.value && !result.value.startsWith('Loading'))) return result;
    await sleep(100);
  }
}

function find(names) {
  const folders = (process.env.PATH ?? '').split(':');
  const all = names.flatMap((n) => folders.map((f) => join(f, n)));
  const found = process.env.BROWSER_BIN ?? all.find((p) => existsSync(p));
  if (!found) throw new Error(`no ${names[0]} here`);
  return found;
}

async function line(url) {
  const ws = new WebSocket(url);
  await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = () => bad(new Error(`no connection to ${url}`)); });
  let last = 0;
  const open = new Map(), hears = [];
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data), p = open.get(m.id);
    if (!p) return hears.forEach((h) => h(m));
    open.delete(m.id);
    if (m.error) p.bad(new Error(`${p.method}: ${JSON.stringify(m.error)} ${m.message ?? ''}`)); else p.ok(m.result);
  };
  return {
    call: (method, params = {}) => new Promise((ok, bad) => {
      open.set(++last, { ok, bad, method });
      ws.send(JSON.stringify({ id: last, method, params }));
    }),
    hear: (h) => hears.push(h),
    close: () => ws.close(),
  };
}

/// Starts it, and waits until it says where it listens.
async function begin(bin, options, sign) {
  const child = spawn(bin, options, { stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, TZ: 'Europe/London' } });
  const address = await new Promise((ok, bad) => {
    let text = '';
    for (const s of [child.stdout, child.stderr]) {
      s.on('data', (d) => {
        text += d;
        const m = text.match(sign);
        if (m) ok(m[1]);
      });
    }
    child.on('exit', (c) => bad(new Error(`${bin} ended (${c}): ${text.slice(-500)}`)));
  });
  return { child, address };
}

const KEYS = { Enter: 13, Escape: 27, Backspace: 8, ArrowUp: 38, ArrowDown: 40, ' ': 32, F2: 113, F8: 119 };

async function chromium() {
  const { child, address } = await begin(find(['chromium-browser', 'chromium', 'google-chrome']), [
    '--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run', '--mute-audio',
    '--window-size=1280,1000', ...(process.env.CI ? ['--no-sandbox'] : []), 'about:blank',
  ], /DevTools listening on (ws:\S+)/);
  const list = await (await fetch(`http://${new URL(address).host}/json/list`)).json();
  const c = await line(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  c.hear(({ method, params: p }) => {
    if (method === 'Runtime.exceptionThrown') complaints.push(p.exceptionDetails.exception?.description ?? 'an exception');
    if (method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(p.type)) {
      complaints.push(p.args.map((a) => a.value ?? a.description).join(' '));
    }
    if (method === 'Log.entryAdded' && p.entry.level === 'error') complaints.push(`${p.entry.text} ${p.entry.url ?? ''}`);
  });
  for (const d of ['Runtime', 'Page', 'Log', 'DOM']) await c.call(`${d}.enable`);
  await c.call('Page.addScriptToEvaluateOnNewDocument', { source: CLOCK });
  const mouse = (type, x, y, buttons) =>
    c.call('Input.dispatchMouseEvent', { type, x, y, button: type === 'mouseMoved' ? 'none' : 'left', buttons, clickCount: 1 });
  return {
    name: (await c.call('Browser.getVersion')).product,
    go: (url) => c.call('Page.navigate', { url }),
    async eval(text) {
      const r = await c.call('Runtime.evaluate', { expression: text, returnByValue: true, awaitPromise: true });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
      return r.result.value;
    },
    async key(k) {
      const letter = [...k].length === 1;
      const code = /^[a-z]$/.test(k) ? `Key${k.toUpperCase()}` : k === ' ' ? 'Space' : k;
      const what = { key: k, code, windowsVirtualKeyCode: KEYS[k] ?? k.toUpperCase().charCodeAt(0) };
      await c.call('Input.dispatchKeyEvent', { type: 'keyDown', ...what, ...(letter ? { text: k } : {}) });
      await c.call('Input.dispatchKeyEvent', { type: 'keyUp', ...what });
    },
    async drag(from, to, pause = 0) {
      await mouse('mousePressed', ...from, 1);
      for (let i = 1; to && i <= 4; i++) {
        await mouse('mouseMoved', from[0] + ((to[0] - from[0]) * i) / 4, from[1] + ((to[1] - from[1]) * i) / 4, 1);
        await sleep(pause);
      }
      if (!to) await sleep(40);
      await mouse('mouseReleased', ...(to ?? from), 0);
    },
    wheel: ([x, y], deltaY) => c.call('Input.dispatchMouseEvent', { type: 'mouseWheel', x, y, deltaX: 0, deltaY }),
    async files(selector, files) {
      const { root } = await c.call('DOM.getDocument');
      const { nodeId } = await c.call('DOM.querySelector', { nodeId: root.nodeId, selector });
      await c.call('DOM.setFileInputFiles', { nodeId, files });
    },
    preload: (source) => c.call('Page.addScriptToEvaluateOnNewDocument', { source }),
    async beside(url) {
      const { targetId } = await c.call('Target.createTarget', { url });
      const other = await line(`ws://${new URL(address).host}/devtools/page/${targetId}`);
      const result = await settled(async () => (await other.call('Runtime.evaluate', { expression: STATE })).result);
      other.close();
      await c.call('Target.closeTarget', { targetId });
      return result.value;
    },
    size: (width, height, dots, mobile) =>
      c.call('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: dots, mobile }),
    shot: async () => (await c.call('Page.captureScreenshot', { format: 'png' })).data,
    end: () => { c.close(); child.kill(); },
  };
}

async function firefox() {
  writeFileSync(join(profile, 'user.js'), [
    'user_pref("browser.shell.checkDefaultBrowser", false);', 'user_pref("datareporting.policy.dataSubmissionEnabled", false);',
    'user_pref("media.volume_scale", "0.0");', 'user_pref("app.update.enabled", false);',
    'user_pref("network.captive-portal-service.enabled", false);', 'user_pref("network.connectivity-service.enabled", false);',
  ].join('\n'));
  const { child, address } = await begin(find(['firefox']), [
    '--headless', '--no-remote', '--profile', profile, '--remote-debugging-port=0', '--width=1280', '--height=1000', 'about:blank',
  ], /WebDriver BiDi listening on (ws:\S+)/);
  const c = await line(`${address}/session`);
  const { capabilities } = await c.call('session.new', { capabilities: {} });
  await c.call('session.subscribe', { events: ['log.entryAdded'] });
  c.hear((m) => { if (m.method === 'log.entryAdded' && ['error', 'warn'].includes(m.params.level)) complaints.push(m.params.text); });
  const { context } = (await c.call('browsingContext.getTree')).contexts[0];
  await c.call('script.addPreloadScript', { functionDeclaration: `() => ${CLOCK}` });
  const act = (id, type, actions) => c.call('input.performActions', { context, actions: [{ type, id, actions }] });
  const CODES = { Enter: '\uE007', Escape: '\uE00C', Backspace: '\uE003', ArrowUp: '\uE013', ArrowDown: '\uE015', F2: '\uE032', F8: '\uE038' };
  return {
    name: `Firefox/${capabilities.browserVersion}`,
    go: (url) => c.call('browsingContext.navigate', { context, url, wait: 'interactive' }),
    async eval(text) {
      const wrapped = `(async () => JSON.stringify((await (${text})) ?? null))()`;
      const r = await c.call('script.evaluate', { expression: wrapped, target: { context }, awaitPromise: true });
      if (r.type === 'exception') throw new Error(r.exceptionDetails.text);
      return JSON.parse(r.result.value);
    },
    key: (k) => act('keys', 'key', [{ type: 'keyDown', value: CODES[k] ?? k }, { type: 'keyUp', value: CODES[k] ?? k }]),
    drag: (from, to, pause = 0) => {
      const move = ([x, y], duration) => ({ type: 'pointerMove', x: Math.round(x), y: Math.round(y), duration });
      return act('mouse', 'pointer', [move(from, 0), { type: 'pointerDown', button: 0 },
        to ? move(to, 100 + 4 * pause) : { type: 'pause', duration: 40 }, { type: 'pause', duration: pause },
        { type: 'pointerUp', button: 0 }]);
    },
    wheel: ([x, y], deltaY) => act('wheel', 'wheel',
      [{ type: 'scroll', x: Math.round(x), y: Math.round(y), deltaX: 0, deltaY, duration: 0 }]),
    async files(selector, files) {
      const expression = `document.querySelector(${JSON.stringify(selector)})`;
      const { result } = await c.call('script.evaluate', { expression, target: { context }, awaitPromise: false });
      await c.call('input.setFiles', { context, element: { sharedId: result.sharedId }, files });
    },
    preload: (source) => c.call('script.addPreloadScript', { functionDeclaration: `() => { ${source} }` }),
    async beside(url) {
      const other = (await c.call('browsingContext.create', { type: 'tab', background: true })).context;
      await c.call('browsingContext.navigate', { context: other, url, wait: 'complete' });
      const result = await settled(async () =>
        (await c.call('script.evaluate', { expression: STATE, target: { context: other }, awaitPromise: false })).result);
      await c.call('browsingContext.close', { context: other });
      return result.value;
    },
    size: (width, height, dots) =>
      c.call('browsingContext.setViewport', { context, viewport: { width, height }, devicePixelRatio: dots }),
    shot: async () => (await c.call('browsingContext.captureScreenshot', { context })).data,
    end: () => { c.close(); child.kill(); },
  };
}

// -- what a visitor does --

const b = await (browser === 'firefox' ? firefox() : chromium());
let bad = 0;
function check(what, is, more = '') {
  if (!is) bad++;
  console.log(`${is ? 'ok  ' : 'BAD '} ${what}${more ? `: ${more}` : ''}`);
}
const os = (call) => b.eval(`import('/try/pkg/hand_web.js').then((os) => os.${call})`);
const data = (name) => b.eval(`document.getElementById('try')?.dataset.${name} ?? ''`).catch(() => '');
async function until(what, is, seconds = 20) {
  for (let i = 0; i < seconds * 20; i++) {
    if (await is()) {
      if (!what.startsWith('(')) check(what, true);
      return true;
    }
    await sleep(50);
  }
  check(what, false, `not within ${seconds} s`);
  return false;
}
const calm = () => until('(nothing moves any more)', () => os('is_calm()'));
async function type(text) { for (const k of text) await b.key(k); }
/// Where a dot of the device lies on the page.
async function place(x, y) {
  const r = await b.eval("(({ left, top, width }) => ({ left, top, width }))(document.getElementById('try-screen').getBoundingClientRect())");
  return [r.left + ((x + 0.5) * r.width) / 240, r.top + ((y + 0.5) * r.width) / 240];
}
async function click(selector) {
  const [x, y] = await b.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.scrollIntoView({ block: 'center', behavior: 'instant' });
    const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
  await b.drag([x, y]);
}

/// The canvas against its picture. What was there before shines through, more or less by how quickly the keys came:
/// so the panel is cleaned first, as the device does it at a start.
async function compare(name) {
  await sleep(150);
  await calm();
  await os('clean()');
  await sleep(100);
  const r = await b.eval(`(async () => {
    const [w, h] = [240, 320], canvas = document.getElementById('try-screen');
    if (${isUpdate}) return { url: canvas.toDataURL('image/png') };
    const picture = await fetch('/golden/${name}.png');
    if (!picture.ok) return { differ: -1 };
    const x = Object.assign(document.createElement('canvas'), { width: w, height: h }).getContext('2d');
    x.drawImage(await createImageBitmap(await picture.blob()), 0, 0);
    const dots = (c) => new Uint32Array(c.getImageData(0, 0, w, h).data.buffer);
    const now = dots(canvas.getContext('2d')), then = dots(x);
    const all = [...now.keys()].filter((i) => now[i] !== then[i]);
    const ends = (f) => all.map(f).reduce(([a, b], v) => [Math.min(a, v), Math.max(b, v)], [999, 0]).join(' to ');
    return { differ: all.length, where: 'x ' + ends((i) => i % w) + ', y ' + ends((i) => Math.floor(i / w)) };
  })()`);
  if (r.url) {
    mkdirSync(GOLDEN, { recursive: true });
    writeFileSync(join(GOLDEN, `${name}.png`), Buffer.from(r.url.split(',')[1], 'base64'));
    console.log(`new  ${name}.png`);
    return;
  }
  check(`the page looks as ${name}.png`, r.differ === 0, r.differ < 0 ? 'there is no such picture' : `${r.differ} dots differ, ${r.where}`);
}
async function keep(name) {
  if (!pictures) return;
  mkdirSync(pictures, { recursive: true });
  writeFileSync(join(pictures, `${browser}-${name}.png`), Buffer.from(await b.shot(), 'base64'));
}
const running = () => until('HandOS runs', async () => (await data('state')) === 'running');
/// A click on the title bar, which gives the screen the keys. It opens a menu, and Escape closes that.
async function focus() {
  await b.eval("scrollTo({ top: 0, behavior: 'instant' })");
  await b.drag(await place(30, 10));
  await sleep(300);
  await b.key('Escape');
  await sleep(200);
}
/// What the next pages find: see CLOCK.
const next = (test) => b.eval(`localStorage.setItem('test', ${JSON.stringify(JSON.stringify(test))})`);
const words = () => b.eval("document.getElementById('try-state')?.textContent ?? ''");
const areWaysShown = () => b.eval("document.getElementById('try-ways')?.getClientRects().length > 0");
async function canvas() {
  await sleep(300);
  await calm();
  await os('clean()');
  await sleep(100);
  return b.eval("document.getElementById('try-screen').toDataURL()");
}
/// A finger that takes its time: no swipe.
async function pull(from, to) {
  await b.drag(from, to, 200);
  await sleep(300);
}
const said = () => b.eval("document.getElementById('try-said').textContent");
/// Opens an app as an owner does: Home, its first letters, Enter.
async function open(app) {
  // This Home overtakes keys that still wait for the panel, which those of a visitor do not. The end of an Enter
  // would then open the first app in Home.
  await until('(every key was heard)', () => os('has_heard_all()'));
  await os("script('key home')");
  await sleep(200);
  await type(app);
  await sleep(200);
  await b.key('Enter');
  await sleep(300);
}

try {
  console.log(b.name);
  await b.size(1280, 1000, 1, false);
  await b.go(URL_OF_PAGE);
  await running();
  const ms = Number(await data('ms'));
  check('the first screen within 3 s', ms > 0 && ms < 3000, `${ms} ms`);
  await until('the files of the card are there', async () => (await data('card')) === 'full', 60);
  await until('Rune runs', async () => ['running', 'absent'].includes(await data('rune')), 60);
  check('Rune runs in this browser', (await data('rune')) === 'running');
  // Its apps are in the list only then, and the bar at the side says how long that is.
  await compare('home');

  await focus();
  await open('calendar');
  await compare('calendar');
  await b.drag(await place(200, 180), await place(30, 180));
  await sleep(300);
  await compare('calendar-tomorrow');
  await open('contacts');
  await compare('contacts');
  check('the screen reader hears the page', (await said()).includes('Bright, Sam'));
  await open('maps');
  await compare('maps');
  await open('files');
  await compare('files');
  await keep('desktop');

  await open('terminal');
  await b.key('Enter');
  await sleep(800);
  await type('ls');
  await b.key('Enter');
  await sleep(500);
  await compare('terminal');

  await open('habits');
  await sleep(1500);
  await compare('rune-habits');

  await open('maps');
  await b.drag(await place(51, 304));
  await sleep(400);
  await type('vaduz');
  await sleep(1000);
  await b.key('Enter');
  await sleep(1500);
  await compare('maps-vaduz');

  await open('music');
  await b.key('Enter');
  await sleep(500);
  await compare('music-library');
  await b.key('Enter');
  await sleep(500);
  await b.key('Enter');
  // Firefox does not play on a machine without any output, such as those of GitHub. Its own clock tells, not our page.
  const canPlay = await b.eval(`(async () => {
    const c = new AudioContext(), wait = (ms) => new Promise((r) => setTimeout(r, ms));
    await Promise.race([c.resume(), wait(3000)]);
    const then = c.currentTime;
    await wait(500);
    const is = c.currentTime > then;
    c.close();
    return is;
  })()`);
  if (canPlay) {
    await until('sound comes out', async () => Number(await data('played')) > 4, 15);
    check('no piece of it was left out', (await data('dropped')) === '', await data('dropped'));
  } else {
    console.log('--   the music was not tried: this browser has no sound here');
  }
  await keep('music');
  await b.key(' ');

  await open('notes');
  await b.key('F2');
  await b.key('n');
  await sleep(300);
  await type('kept by the browser');
  await compare('note');
  // At once: the page has to keep it while it goes.
  await b.go(URL_OF_PAGE);
  await running();
  await focus();
  await open('notes');
  await until('the note is there after a new start', async () => (await said()).includes('kept by the browser'), 5);
  await keep('notes');

  const own = join(profile, 'my own.txt');
  writeFileSync(own, 'A file of the visitor.\n');
  await b.files('#try-files', [own]);
  await until('an own file is on the card', async () => (await os('files()')).some((f) => f.endsWith('/Books/my own.txt')), 5);
  check('and comes back as it was', (await os("file('/Books/my own.txt')")) !== null);

  // An app that never ends, brought along as a file. HandOS stops it, and the page goes on meanwhile.
  const loop = join(profile, 'Endless.rn');
  writeFileSync(loop, '// HandOS app 1\n// id: endless\n// name: Endless\n// category: Tools\n// version: 1\n\n' +
    'pub fn start() { #{ n: 0 } }\n\npub fn view(s) { loop { s.n += 1; } }\n');
  await b.files('#try-files', [loop]);
  await until('an app is in its folder', async () => (await os('files()')).some((f) => f.endsWith('/Apps/Endless.rn')), 5);
  await focus();
  await open('files');
  await b.key('Enter');
  await sleep(500);
  await b.key('Enter');
  await sleep(1000);
  // “Keep”; the first button is “Read it”.
  await b.drag(await place(96, 304));
  await sleep(1000);
  await open('rune');
  await type('endless');
  await sleep(200);
  await b.key('Enter');
  await sleep(500);
  // The arrow that starts it.
  await b.drag(await place(222, 304));
  await sleep(500);
  const slowest = await b.eval(`new Promise((ok) => { let last = performance.now(), worst = 0, n = 0;
    const f = () => { const t = performance.now(); worst = Math.max(worst, t - last); last = t; if (++n < 60) requestAnimationFrame(f); else ok(worst); };
    requestAnimationFrame(f); })`);
  check('the page goes on while an app runs in circles', slowest < 250, `the longest pause was ${Math.round(slowest)} ms`);
  await until('HandOS asks whether to stop it', async () => (await said()).includes('Endless does not answer'), 15);
  await b.drag(await place(122, 233));
  await sleep(500);
  await open('habits');
  await until('another app runs after it', async () => (await said()).includes('No habits yet'), 10);

  // Home has more rows than fit here.
  await os("script('key home')");
  await b.wheel(await place(120, 200), 100);
  await sleep(400);
  await b.wheel(await place(120, 200), -1000);
  const top = await canvas();
  await b.wheel(await place(120, 200), 100);
  const lower = await canvas();
  check('the wheel moves Home', lower !== top);
  await compare('home-lower');
  check('and not the page', (await b.eval('scrollY')) === 0);
  await b.wheel(await place(120, 200), -100);
  check('and back', (await canvas()) === top);
  await pull(await place(120, 250), await place(120, 190));
  check('a finger moves Home', (await canvas()) === lower);
  await pull(await place(120, 100), await place(120, 160));
  check('and back again', (await canvas()) === top);
  check('nothing was opened by it', (await os('screen()')) === 'Launcher', await os('screen()'));

  // Ghosting is a choice, and the browser remembers it.
  const colours = () => b.eval(`(() => { const c = document.getElementById('try-screen');
    return new Set(new Uint32Array(c.getContext('2d').getImageData(0, 0, 240, 320).data.buffer)).size; })()`);
  const isOn = () => b.eval("document.getElementById('try-ghosts').checked");
  const most = async () => {
    let n = 0;
    for (const app of ['contacts', 'settings', 'calendar', 'launcher']) {
      await os(`script('open ${app}')`);
      for (let i = 0; i < 50; i++) { await sleep(25); n = Math.max(n, await colours()); }
    }
    return n;
  };
  check('old pictures shine through at first', (await isOn()) && (await most()) > 2);
  await click('#try-ghosts');
  await sleep(200);
  check('and not any more when that is switched off', !(await isOn()) && (await most()) === 2);
  await b.go(URL_OF_PAGE);
  await running();
  check('also at the next visit', !(await isOn()) && (await most()) === 2);
  await keep('no-ghosts');
  await click('#try-ghosts');
  await sleep(200);
  check('until it is switched on again', (await isOn()) && (await most()) > 2);

  // Impatient: loaded anew at any moment of its start.
  for (let i = 0; i < 12; i++) {
    await b.go(URL_OF_PAGE);
    await sleep(60 * i);
  }
  await running();
  await focus();
  await open('notes');
  await until('and nothing is lost by that', async () => (await said()).includes('kept by the browser'), 5);

  await next({ store: 'silent' });
  await b.go(URL_OF_PAGE);
  // On a busy computer another step can be slow before it, and is told as well.
  const isTold = async () => (await words()).startsWith('Still reading what this browser has kept');
  await until('a store that never answers is told in words', isTold, 30);
  check('with ways out of it', await areWaysShown());
  await click('#try-without');
  await running();
  check('it starts without it', (await words()).includes('without your changes'), await words());
  await next({});
  await b.go(URL_OF_PAGE);
  await running();
  await focus();
  await open('notes');
  await until('and then all of it is there again', async () => (await said()).includes('kept by the browser'), 5);

  stalled = { name: '/hand_web_bg.wasm', waits: [] };
  await b.go(URL_OF_PAGE);
  await until('a program that does not arrive is told', areWaysShown, 12);
  const { waits } = stalled;
  stalled = null;
  waits.forEach((go) => go());
  await running();
  check('and it goes on by itself when it comes', !(await areWaysShown()));

  await next({ lock: true });
  await b.go(URL_OF_PAGE);
  await until('another page that has HandOS open is told', async () => (await words()).includes('is open on another page'), 5);
  await next({});
  await b.eval('testLetGo()');
  await sleep(500);
  await running();

  const second = await b.beside(URL_OF_PAGE);
  check('a second page keeps away from the first', second.includes('is open on another page'), second);

  await next({ hours: 199 * 24 });
  await click('#try-erase');
  await sleep(300);
  await click('#try-dialog button[value="erase"]');
  await until('it begins anew', async () => (await data('state')) === 'running' && !(await os('files()')).some((f) => f.includes('my own')), 20);
  await focus();
  await open('notes');
  await until('Notes are open', async () => (await said()).includes('Antenna lengths'), 5);
  check('nothing of the visitor is left', !(await said()).includes('kept by the browser'));

  // Somebody whose first visit is on 31 December, and who comes again when reminders of the made-up owner have fallen
  // due. All of them rang at once then, and whoever stopped one was on the page of the start, which leads nowhere:
  // only to erase everything helped. In June, where the clock of these tests stands, nothing of it was to be seen.
  for (const hours of [0, 0.3, 1, 5, 9, 26, 24 * 9]) {
    await next({ hours: 199 * 24 + hours });
    await b.go(URL_OF_PAGE);
    await until('(it runs)', async () => (await data('state')) === 'running');
    await sleep(1500);
    check(`${hours} hours later it is in Home`, (await os('screen()')) === 'Launcher', await os('screen()'));
    await focus();
    await b.key('Enter');
    await sleep(500);
    check('and can be used', !['Boot', 'Alarm', 'Launcher'].includes(await os('screen()')), await os('screen()'));
  }
  await next({});

  // Who leaves while the program is still on its way is no error, whatever the browser says of it: see the end.
  stalled = { name: 'hand_web_bg.wasm', isHalf: true };
  await b.go(URL_OF_PAGE);
  await sleep(700);
  stalled = null;

  await b.size(390, 800, 3, true);
  await b.go(URL_OF_PAGE);
  await running();
  await calm();
  check('a phone shows the whole width', await b.eval('document.documentElement.scrollWidth <= innerWidth'));
  await click('.try-key[data-key="c"]');
  await click('.try-key[data-key="enter"]');
  await sleep(500);
  check('the keys of the page work', (await os('screen()')) !== 'Home', await os('screen()'));
  await b.eval("scrollTo({ top: 0, behavior: 'instant' })");
  await keep('phone');

  await b.preload('delete WebAssembly.Suspending;');
  await b.go(URL_OF_PAGE);
  await running();
  await until('without its promises, the page does without Rune', async () => (await data('rune')) === 'absent', 5);
  await focus();
  await sleep(500);
  check('and Home does not offer it', !(await said()).includes('Rune') && !(await b.eval("document.getElementById('try-rune').textContent")).startsWith('Open Rune'));

  for (const c of new Set(complaints)) check('the browser has nothing to say', false, c);
} catch (e) {
  check('the test went to its end', false, e.stack);
  for (const c of new Set(complaints)) console.log('     ', c);
} finally {
  await keep('last');
  b.end();
  server.close();
  server.closeAllConnections();
  await sleep(500);
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
}
console.log(bad ? `${bad} bad` : 'all good');
process.exit(bad ? 1 : 0);
