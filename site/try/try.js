// HandOS on the page Try: gives crates/hand-web the time, keys and fingers, and shows, plays and keeps what comes out.
// The shape of it (one loop, one store, the contents in one pack) follows site/try/app.js of the sister project
// Orpheus, MIT OR Apache-2.0.

import init, * as os from './pkg/hand_web.js';
import { Store } from './store.js';

const $ = (id) => document.getElementById(id);
const page = $('try'), screen = $('try-screen'), dialog = $('try-dialog');
const [WIDTH, HEIGHT] = [240, 320];
// So many milliseconds of a pause count at most. What is longer, the device has slept.
const STEP = 250;
const SAVE_EVERY = 1000;

let wasm, store, image, rune, sound;
// The device's clock in ms, when it was last wound, and time that it slept, in ms.
let now = 0, wound = 0, lost = 0, saved = 0, saving = null;

function say(text) { $('try-state').textContent = text; }
function state(name, text) {
  page.dataset.state = name;
  say(text);
  $('try-ways').hidden = true;
}

// -- ways out of a start that does not come to its end --

const SLOW = 8000, WITHOUT = 'handos-without';
/// A page that never gets its answer would wait for ever without a word.
const atMost = (ms, promise) => Promise.race([promise, new Promise((ok) => { setTimeout(ok, ms); })]);

/// Says so if it takes long, and what one can do. It goes on by itself if the answer comes after all.
async function patiently(what, promise) {
  const late = setTimeout(() => {
    state('slow', `Still ${what} …`);
    $('try-ways').hidden = false;
  }, SLOW);
  try {
    return await promise;
  } finally {
    clearTimeout(late);
    if (page.dataset.state === 'slow') state('loading', 'Loading HandOS …');
  }
}

/// Nothing is erased: the next time that the page is loaded, all of it is there again.
function listenToWays() {
  $('try-again').addEventListener('click', () => location.reload());
  $('try-without').addEventListener('click', () => {
    try { sessionStorage.setItem(WITHOUT, 'yes'); } catch { /* Then it keeps nothing anyway. */ }
    location.reload();
  });
}

function isWithout() {
  try {
    const is = sessionStorage.getItem(WITHOUT) !== null;
    sessionStorage.removeItem(WITHOUT);
    return is;
  } catch {
    return false;
  }
}

function stop(text) {
  state('stopped', text);
  $('try-ways').hidden = false;
}
const isRunning = () => page.dataset.state === 'running';

// -- the case --

const ROWS = [
  ['q#', 'w1', 'e2', 'r3', 't(', 'y)', 'u_', 'i-', 'o+', 'p@'],
  ['a*', 's4', 'd5', 'f6', 'g/', 'h:', 'j;', "k'", 'l"', ['backspace', '⌫', 'Backspace']],
  [['alt', 'alt'], 'z7', 'x8', 'c9', 'v?', 'b!', 'n,', 'm.', ['dollar', '$', 'Dollar, volume', 'vol'], ['enter', '⏎', 'Enter']],
  [['shift', '⇧', 'Shift'], ['mic', 'mic', 'mic', '0'], ['space', '␣', 'Space'], ['sym', 'sym'], ['shift', '⇧', 'Shift']],
];

function drawKeys() {
  ROWS.forEach((row, r) => row.forEach((k, i) => {
    const [name, face, label, small] = Array.isArray(k) ? k : [k[0], k[0].toUpperCase(), k[0], k[1]];
    const b = document.createElement('button');
    b.type = 'button';
    b.tabIndex = -1;
    b.className = 'try-key';
    b.dataset.key = name;
    b.setAttribute('aria-label', label || name);
    if (name.length > 1 && /^\w/.test(face)) b.classList.add('try-word');
    if (r === 3 && i === 0) b.classList.add('try-first');
    if (name === 'space') b.classList.add('try-space');
    if (small) b.append(Object.assign(document.createElement('small'), { textContent: small }));
    b.append(face);
    $('try-keys').append(b);
  }));
}

// Dots of the panel are whole dots of the screen, so that none is wider than its neighbour.
function measure() {
  const dots = window.devicePixelRatio || 1;
  const wide = Math.min(document.documentElement.clientWidth - 44, 560);
  const high = window.innerHeight * 0.72;
  const n = Math.max(1, Math.floor(Math.min(wide / WIDTH, high / HEIGHT) * dots));
  page.style.setProperty('--try-width', `${(n * WIDTH) / dots}px`);
}

// -- the picture --

const GHOSTS = 'handos-ghosts';
/// The browser keeps the choice, also when everything of HandOS is erased.
function listenToGhosts() {
  const box = $('try-ghosts');
  try { box.checked = localStorage.getItem(GHOSTS) !== 'no'; } catch { /* Then it is asked each time. */ }
  box.addEventListener('change', () => {
    try { localStorage.setItem(GHOSTS, box.checked ? 'yes' : 'no'); } catch { /* As above. */ }
    if (isRunning()) os.ghosts(box.checked);
  });
}

// -- keys and fingers --

const down = new Map(); // what holds a key of the device down, and which

function cap(name, isDown) {
  if (isRunning()) os.key(time(), name, isDown);
  for (const b of page.querySelectorAll(`[data-key="${name}"]`)) b.classList.toggle('try-down', isDown);
}

function hold(by, name) {
  touched();
  if (down.has(by)) return;
  down.set(by, name);
  cap(name, true);
}

function letGo(by) {
  const name = down.get(by);
  if (name === undefined) return;
  down.delete(by);
  if (![...down.values()].includes(name)) cap(name, false);
}

function tap(...names) {
  touched();
  for (const n of names) { cap(n, true); cap(n, false); }
}

const fingers = new Map();
function point(e) {
  const r = screen.getBoundingClientRect();
  return [((e.clientX - r.left) * WIDTH) / r.width, ((e.clientY - r.top) * HEIGHT) / r.height].map(Math.floor);
}
function sendFingers() {
  if (isRunning()) os.fingers(time(), new Int32Array([...fingers.values()].flat()));
}

function listenToPointers() {
  screen.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    touched();
    screen.focus({ preventScroll: true });
    e.preventDefault();
    screen.setPointerCapture(e.pointerId);
    fingers.set(e.pointerId, point(e));
    sendFingers();
  });
  screen.addEventListener('pointermove', (e) => {
    if (!fingers.has(e.pointerId)) return;
    isUsed = true;
    fingers.set(e.pointerId, point(e));
    sendFingers();
  });
  for (const end of ['pointerup', 'pointercancel', 'lostpointercapture']) {
    screen.addEventListener(end, (e) => { if (fingers.delete(e.pointerId)) sendFingers(); });
  }
  screen.addEventListener('wheel', (e) => {
    // With Ctrl it makes the page larger.
    if (!isRunning() || e.ctrlKey) return;
    e.preventDefault();
    isUsed = true;
    // One notch is some 100 pixels, or three lines: on the device that is one row of Home.
    const one = [1, 33, 300][e.deltaMode] * Math.max(0.66, WIDTH / screen.getBoundingClientRect().width);
    os.wheel(time(), ...point(e), e.deltaX * one, e.deltaY * one);
  }, { passive: false });
  for (const b of page.querySelectorAll('[data-key]')) {
    b.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      b.setPointerCapture(e.pointerId);
      hold(`p${e.pointerId}`, b.dataset.key);
    });
    for (const end of ['pointerup', 'pointercancel', 'lostpointercapture']) {
      b.addEventListener(end, (e) => letGo(`p${e.pointerId}`));
    }
    // A screen reader presses without a pointer.
    b.addEventListener('click', (e) => { if (e.detail === 0) tap(b.dataset.key); });
  }
  $('try-body').addEventListener('contextmenu', (e) => e.preventDefault());
}

const CAPS = {
  ' ': 'space', Enter: 'enter', Backspace: 'backspace', F2: 'sym', ContextMenu: 'sym', F4: 'dollar', $: 'dollar', F8: 'side',
};
const WAITING = { Shift: 'shift', Alt: 'alt', Control: 'mic' };
const DIRECT = ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'PageUp', 'PageDown', 'Home', 'End', 'Delete'];
// With Ctrl these belong to the browser: reload, a new tab or window, closing, its address, its size.
const BROWSERS = ['r', 't', 'w', 'n', 'l', 'q', '+', '-', '0'];

function listenToKeys() {
  // Shift, Alt and Ctrl go to the device only with a key that needs them, or when they were tapped alone: with them
  // a keyboard also writes signs that the device types otherwise.
  const waits = new Set();
  screen.addEventListener('keydown', (e) => {
    if (e.key === 'Tab' || e.metaKey || e.isComposing) return;
    const letter = /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : null;
    if (WAITING[e.key]) {
      e.preventDefault();
      if (!e.repeat) waits.add(e.key);
      return;
    }
    if (e.ctrlKey && !e.altKey && (e.shiftKey || BROWSERS.includes(letter ?? e.key))) {
      waits.clear();
      return;
    }
    const name = letter ?? CAPS[e.key];
    if (e.key === 'Escape') {
      e.preventDefault();
      if (!e.repeat) tap('sym', 'backspace');
    } else if (name) {
      e.preventDefault();
      // The sign itself needs no Shift on the device.
      if (e.key !== '$') for (const w of waits) hold(w, WAITING[w]);
      waits.clear();
      // The device repeats by itself.
      if (!e.repeat) hold(e.code || e.key, name);
    } else if (DIRECT.includes(e.key) || [...e.key].length === 1) {
      e.preventDefault();
      waits.clear();
      touched();
      if (isRunning()) os.press(time(), e.key);
    }
  });
  screen.addEventListener('keyup', (e) => {
    if (waits.delete(e.key)) tap(WAITING[e.key]);
    letGo(e.key);
    letGo(e.code || e.key);
  });
  screen.addEventListener('blur', () => {
    waits.clear();
    [...down.keys()].forEach(letGo);
  });
}

// -- sound --

// Pieces of a tenth of a second, one after the other, a little ahead of what is heard.
class Sound {
  constructor(rate) {
    this.context = new AudioContext({ sampleRate: rate });
    this.next = 0;
    // For the tests: so many seconds were given to the browser.
    this.played = 0;
  }

  play(pairs) {
    const c = this.context;
    if (c.state !== 'running') return;
    const n = pairs.length / 2;
    const b = c.createBuffer(2, n, c.sampleRate);
    for (const side of [0, 1]) {
      const to = b.getChannelData(side);
      for (let i = 0; i < n; i++) to[i] = pairs[2 * i + side] / 32768;
    }
    const s = new AudioBufferSourceNode(c, { buffer: b });
    s.connect(c.destination);
    if (this.next < c.currentTime + 0.02) this.next = c.currentTime + 0.15;
    // The two clocks do not run alike.
    if (this.next > c.currentTime + 0.8) {
      page.dataset.dropped = Number(page.dataset.dropped ?? 0) + 1;
      return;
    }
    s.start(this.next);
    this.next += n / c.sampleRate;
    this.played += n / c.sampleRate;
    page.dataset.played = this.played.toFixed(1);
  }
}

// Ever, and since the last time that everything was written.
let wasTouched = false, isUsed = false;
function touched() {
  isUsed = true;
  wasTouched = true;
  if (page.dataset.state === 'off') location.reload();
  if (sound?.context.state === 'suspended') sound.context.resume();
}

function hear() {
  const all = os.sound();
  if (!all.length || !wasTouched) return;
  if (sound?.context.sampleRate !== all[0]) {
    sound?.context.close();
    sound = new Sound(all[0]);
  }
  sound.play(all.subarray(1));
}

// -- the loop --

/// The device's clock. After a pause it goes on where it was.
function time() {
  const t = performance.now();
  const by = Math.min(t - wound, STEP);
  lost += t - wound - by;
  wound = t;
  now += by;
  return Math.floor(now);
}

function draw() {
  // The module's memory moves when it grows.
  image.data.set(new Uint8Array(wasm.memory.buffer, os.picture(), image.data.length));
  screen.getContext('2d').putImageData(image, 0, 0);
}

function step() {
  const ms = time();
  if (lost >= 1000) {
    os.slept(Math.floor(lost / 1000));
    lost %= 1000;
  }
  const news = os.run(ms);
  if (news & 1) draw();
  if (news & 2) return restart();
  if (news & 4) return turnOff();
  if (news & 8) startRune();
  hear();
  const words = os.said();
  if (words) $('try-said').textContent = words;
  if (rune?.isReady) {
    for (let f; (f = os.rune_frame());) rune.worker.postMessage(f, [f.buffer]);
  }
  if (!saving && performance.now() - saved > SAVE_EVERY) {
    // The device waits longer, to spare its flash. Here a page can be closed at any moment.
    if (isUsed) os.hurry();
    isUsed = false;
    save();
  }
}

function loop() {
  if (!isRunning()) return;
  try {
    step();
  } catch (e) {
    return fail(e);
  }
  requestAnimationFrame(loop);
}

/// Everything that has changed, in one transaction: never one half of it. The browser does them in their order.
function save() {
  saved = performance.now();
  if (!store) return saving;
  const all = os.changes();
  if (!all.length) return saving;
  const mine = store.keep(all).then(null, () => {
    // What was not kept now is lost: better nothing at all from here on.
    store = null;
    say('This browser has no room to keep your changes. They last until you leave the page.');
  }).finally(() => { if (saving === mine) saving = null; });
  saving = mine;
  return saving;
}

/// Also what waits for a quiet moment. The page may be gone right after.
function saveAll() {
  os.hurry();
  return save();
}

async function restart() {
  state('restarting', 'HandOS starts again …');
  await atMost(SLOW, saveAll());
  location.reload();
}

async function turnOff() {
  state('off', 'HandOS is off. Press a key on it, or tap its screen, to switch it on.');
  sound?.context.suspend();
  await saveAll();
}

function fail(e) {
  // The browser breaks off a download when somebody leaves the page or presses Stop. Nothing of ours is wrong then,
  // and who has stayed is told below all the same.
  if (e?.name === 'AbortError') console.info(e); else console.error(e);
  rune?.worker.terminate();
  stop('HandOS has stopped by an error. Try again. If that does not help, start without your changes: they are not erased.');
}

// -- Rune --

/// Its own module in a worker, as it needs another compiler: crates/hand-web/rune.
function startRune() {
  rune?.worker.terminate();
  rune = null;
  if (!('Suspending' in WebAssembly)) {
    $('try-rune').textContent = 'Rune, the programming language of HandOS, needs a newer browser than this one: ' +
      'its programs wait in the middle of their work (JavaScript Promise Integration).';
    return lackRune();
  }
  const one = { worker: new Worker(new URL('./rune.js', import.meta.url), { type: 'module' }), isReady: false };
  one.worker.onmessage = ({ data }) => {
    if (one !== rune || !isRunning()) return;
    if (data instanceof Uint8Array) {
      os.rune_says(data);
    } else if (data === 'ready') {
      const bad = os.use_rune(true);
      if (bad) console.error(bad);
      one.isReady = true;
      page.dataset.rune = 'running';
    } else {
      endRune(one, data);
    }
  };
  one.worker.onerror = (e) => endRune(one, e.message);
  rune = one;
}

function lackRune() {
  page.dataset.rune = 'absent';
  const bad = os.use_rune(false);
  if (bad) console.error(bad);
}

function endRune(one, why) {
  console.warn('Rune:', why);
  if (one !== rune) return;
  one.worker.terminate();
  if (one.isReady) {
    // HandOS notices, and asks for another one.
    one.isReady = false;
    os.rune_ended();
  } else {
    // It did not even start: another one would not either.
    rune = null;
    $('try-rune').textContent = 'Rune, the programming language of HandOS, did not start here.';
    lackRune();
  }
}

// -- files --

const FOLDERS = [
  [/\.(jpe?g|png|bmp|gif|qoi)$/i, '/Pictures/'], [/\.(mp3|flac|ogg|opus|wav|m3u8?)$/i, '/Music/'],
  [/\.(epub|txt|md|fb2)$/i, '/Books/'], [/\.rn$/i, '/Apps/'], [/\.hmap$/i, '/Maps/'],
];
const ROOM = 60e6;

async function put(files) {
  if (!isRunning() || !files.length) return;
  const refused = [];
  let last = '';
  for (const f of files) {
    const name = f.name.replace(/[\\/:*?"<>|\u0000-\u001f]/g, '_').slice(-120);
    const path = (FOLDERS.find(([kind]) => kind.test(name))?.[1] ?? '/') + name;
    const done = f.size <= ROOM && os.put_file(path, new Uint8Array(await f.arrayBuffer()));
    if (done) last = path; else refused.push(name);
  }
  const count = files.length - refused.length;
  say([
    count === 1 ? `On the card: ${last}` : count ? `${count} files are on the card now.` : '',
    refused.length ? `No room for ${refused.join(', ')}.` : '',
  ].join(' ').trim());
  list();
}

function list() {
  if (!$('try-card').open || !isRunning()) return;
  $('try-list').replaceChildren(...os.files().map((line) => {
    const [size, path] = line.split('\t');
    const row = document.createElement('li');
    const b = Object.assign(document.createElement('button'), { type: 'button', textContent: path.slice(1) });
    b.setAttribute('aria-label', `Download ${path.slice(1)}`);
    b.addEventListener('click', () => download(path));
    const long = size < 1e3 ? `${size} bytes` : size < 1e6 ? `${Math.ceil(size / 1e3)} KB` : `${(size / 1e6).toFixed(1)} MB`;
    row.append(b, Object.assign(document.createElement('span'), { textContent: long }));
    return row;
  }));
}

function download(path) {
  const bytes = os.file(path);
  if (!bytes) return;
  const url = URL.createObjectURL(new Blob([bytes]));
  Object.assign(document.createElement('a'), { href: url, download: path.split('/').pop() }).click();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function listenToFiles() {
  $('try-choose').addEventListener('click', () => $('try-files').click());
  $('try-files').addEventListener('change', async (e) => {
    await put([...e.target.files]);
    e.target.value = '';
  });
  $('try-card').addEventListener('toggle', list);
  let over = 0;
  const mark = () => page.classList.toggle('try-drop', over > 0);
  const hasFiles = (e) => [...(e.dataTransfer?.types ?? [])].includes('Files');
  addEventListener('dragenter', (e) => { if (hasFiles(e)) { over++; mark(); } });
  addEventListener('dragleave', (e) => { if (hasFiles(e)) { over = Math.max(0, over - 1); mark(); } });
  addEventListener('dragover', (e) => { if (hasFiles(e)) e.preventDefault(); });
  addEventListener('drop', (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    over = 0;
    mark();
    put([...e.dataTransfer.files]);
  });
}

/// The card's contents come after the first screen: they are larger than most of the rest.
async function fillCard() {
  const answer = await fetch(new URL('./pkg/card.pack', import.meta.url));
  if (!answer.ok) throw new Error(`card.pack: ${answer.status}`);
  let bytes = new Uint8Array(await answer.arrayBuffer());
  // Some servers have unpacked it already.
  if (bytes[0] === 0x1f && bytes[1] === 0x8b) {
    const plain = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
    bytes = new Uint8Array(await new Response(plain).arrayBuffer());
  }
  const view = new DataView(bytes.buffer);
  for (let at = 0; at < bytes.length;) {
    const [name, size] = [view.getUint32(at, true), view.getUint32(at + 4, true)];
    const path = new TextDecoder().decode(bytes.subarray(at + 8, at + 8 + name));
    at += 8 + name;
    if (!isRunning() || !os.put_file(path, bytes.subarray(at, at + size))) return;
    at += size;
    // The device stays quick meanwhile.
    await new Promise((r) => setTimeout(r));
  }
  await saveAll();
  await store?.mark('card');
  page.dataset.card = 'full';
  list();
}

// -- the start --

/// Only one page may write to the store.
async function isAlone() {
  if (!navigator.locks) return true;
  const ask = () => new Promise((ok) => {
    navigator.locks.request('handos-try', { ifAvailable: true }, (lock) => {
      ok(!!lock);
      // Kept for as long as the page is there.
      return lock ? new Promise(() => {}) : undefined;
    }).catch(() => ok(true));
  });
  // The page that was here before may still be on its way out.
  for (let i = 0; i < 10; i++) {
    if (await ask()) return true;
    await new Promise((r) => { setTimeout(r, 100); });
  }
  return false;
}

function listenToErase() {
  $('try-erase').addEventListener('click', () => {
    dialog.returnValue = '';
    dialog.showModal();
  });
  dialog.addEventListener('close', async () => {
    if (dialog.returnValue !== 'erase') return;
    state('restarting', 'Erasing …');
    rune?.worker.terminate();
    await atMost(SLOW, saving);
    store?.close();
    try {
      await Store.erase();
      location.reload();
    } catch {
      state('stopped', 'The browser did not erase everything. Close other pages with HandOS, and try again.');
    }
  });
}

async function start() {
  drawKeys();
  measure();
  addEventListener('resize', measure);
  listenToPointers();
  listenToKeys();
  listenToFiles();
  listenToErase();
  listenToWays();
  listenToGhosts();
  if (!('WebAssembly' in window)) return state('stopped', 'HandOS needs a browser with WebAssembly.');
  const isBare = isWithout();
  const program = init();
  // It is looked at only after the rest.
  program.catch(() => {});
  let kept = null;
  if (!isBare) {
    if (!(await patiently('asking whether HandOS is open on another page', isAlone()))) {
      stop('HandOS is open on another page of this browser. Close that one, and it starts here by itself.');
      // Who leaves this page ends the wait, which is no error.
      return navigator.locks.request('handos-try', () => location.reload()).catch(() => {});
    }
    kept = await patiently('reading what this browser has kept', Store.open().then(async (s) => {
      const all = await s.read();
      store = s;
      return all;
    }).catch((e) => console.info('Nothing can be kept:', e)));
  }
  wasm = await patiently('loading the program of HandOS', program);
  for (const [part, piece, bytes] of kept?.pieces ?? []) os.restore(part, piece, bytes);
  const hasCard = !!kept?.marks.includes('card');
  image = new ImageData(WIDTH, HEIGHT);
  wound = performance.now();
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone ?? '';
  const bad = os.start(now, Math.floor(Date.now() / 1000), zone);
  if (bad) {
    console.error(bad);
    return stop('HandOS cannot read what this browser has kept for it. Start without it, or choose “Erase everything” to begin anew.');
  }
  os.ghosts($('try-ghosts').checked);
  state('running', store ? 'Your changes stay in this browser.' : isBare ?
    'HandOS runs without your changes, and keeps nothing now. Load the page again to have them back.' : 'This browser keeps nothing: your changes last until you leave the page.');
  step();
  page.dataset.ms = Math.round(performance.now());
  requestAnimationFrame(loop);
  startRune();
  if (hasCard) page.dataset.card = 'full';
  else fillCard().catch((e) => console.warn('The files of the card did not arrive:', e));
  document.addEventListener('visibilitychange', () => {
    if (!isRunning()) return;
    if (document.hidden) {
      saveAll();
      sound?.context.suspend();
    } else if (wasTouched) {
      sound?.context.resume();
    }
  });
  addEventListener('pagehide', () => { if (isRunning()) saveAll(); });
}

start().catch(fail);
