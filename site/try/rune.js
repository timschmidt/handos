// The worker that runs Rune, crates/hand-web/rune. Rune waits in the middle of its work; the browser suspends it there
// (JavaScript Promise Integration), and this worker hears its messages meanwhile.
//
// A message is one Uint8Array: its kind in two bytes, the lower one first, then its bytes.

let rune, memory;
const waiting = [];
let goOn = null, timer = 0;

/// Gives Rune what waits for it, as long as there is room. True if it got something.
function fill() {
  let some = false;
  while (waiting.length) {
    const m = waiting[0], bytes = m.subarray(2);
    memory(bytes.length).set(bytes);
    if (!rune.put(m[0] | (m[1] << 8), bytes.length)) break;
    waiting.shift();
    some = true;
  }
  return some;
}

/// Sends what Rune has said.
function fetchAll() {
  for (let head; (head = rune.take()) >= 0n;) {
    const kind = Number(head >> 32n), length = Number(head & 0xffffffffn);
    const m = new Uint8Array(length + 2);
    m[0] = kind & 0xff;
    m[1] = kind >> 8;
    m.set(memory(length), 2);
    postMessage(m, [m.buffer]);
  }
}

function pause(ms) {
  fetchAll();
  if (fill() && ms > 0) return undefined;
  return new Promise((ok) => {
    goOn = ok;
    timer = setTimeout(wakeUp, Math.min(ms, 60_000));
  });
}

function wakeUp() {
  clearTimeout(timer);
  const f = goOn;
  goOn = null;
  f?.();
}

onmessage = ({ data }) => {
  waiting.push(data);
  if (goOn && fill()) wakeUp();
};

try {
  const page = { now: () => performance.now(), pause: new WebAssembly.Suspending(pause), wake: fetchAll };
  const answer = await fetch(new URL('./pkg/rune.wasm', import.meta.url));
  if (!answer.ok) throw new Error(`rune.wasm: ${answer.status}`);
  const { instance } = await WebAssembly.instantiate(await answer.arrayBuffer(), { page });
  rune = instance.exports;
  // The memory grows, and its old view is empty then.
  memory = (length) => new Uint8Array(rune.memory.buffer, rune.buffer(), length);
  if (!rune.begin()) throw new Error('no memory');
  const served = WebAssembly.promising(rune.serve)();
  postMessage('ready');
  await served;
  postMessage('it has ended');
} catch (e) {
  if (rune) try { fetchAll(); } catch { /* Its last words, if there are any. */ }
  postMessage(String(e));
}
