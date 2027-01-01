// The page Install. It moves bytes between the port, files and the module in pkg/, and shows what comes of it.
// What may be written, and in which order, the module alone decides: crates/hand-install.

const USB = { usbVendorId: 0x303a, usbProductId: 0x1001 };
const LOOK = 0, SAVE = 1, FIRST = 2, UPDATE = 3, SECOND = 4, BACK = 5, LEAVE = 6;
const LINES = 0, HAND = 1, SAME = 2;
const COPY_BYTES = 16 * 1024 * 1024 + 4096;

const $ = (id) => document.getElementById(`inst-${id}`);
const show = (e, on) => { e.hidden = !on; };
const pause = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- the module -----------------------------------------------------------------------------------------------------

let hi;

function give(bytes) {
  const at = hi.hi_room(bytes.length);
  view(at, bytes.length).set(bytes);
}
/** A view of the module's memory, good until the next call. Its address first: a call can move the memory. */
const view = (at, length) => new Uint8Array(hi.memory.buffer, at, length);
const taken = () => view(hi.hi_out(), hi.hi_out_len());
const said = () => JSON.parse(new TextDecoder().decode(taken()));

/** Hands a file to the module. */
function file(what, bytes) {
  give(bytes);
  const good = hi.hi_file(what) === 1;
  return { good, ...said() };
}

// ---- the port -------------------------------------------------------------------------------------------------------

class Lost extends Error {}

class Port {
  constructor(port) {
    this.port = port;
    this.queue = [];
    this.wake = () => {};
    this.lost = false;
    this.patience = 10000;
  }

  async open() {
    await this.port.open({ baudRate: 115200, bufferSize: 65536 });
    this.writer = this.port.writable.getWriter();
    this.pump = this.listen();
  }

  async listen() {
    // After an error that only cost bytes there is a new stream; when the device is gone there is none.
    while (this.port.readable && !this.lost) {
      this.reader = this.port.readable.getReader();
      try {
        for (;;) {
          const { value, done } = await this.reader.read();
          if (done) { this.lost = true; break; }
          this.queue.push(value);
          this.wake();
        }
      } catch { /* The loop looks whether there is another stream. */ } finally {
        this.reader.releaseLock();
      }
    }
    this.lost = true;
    this.wake();
  }

  async read(ms) {
    if (!this.queue.length && !this.lost) {
      let timer;
      await new Promise((r) => { this.wake = r; timer = setTimeout(r, ms); });
      clearTimeout(timer);
      this.wake = () => {};
    }
    if (this.lost && !this.queue.length) throw new Lost();
    const parts = this.queue.splice(0);
    const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    parts.reduce((at, p) => (all.set(p, at), at + p.length), 0);
    return all;
  }

  /** A write to a device that does not take it would wait for ever. */
  async inTime(what) {
    let timer;
    const late = new Promise((_, no) => { timer = setTimeout(() => no(new Lost()), this.patience); });
    try { return await Promise.race([what, late]); } finally { clearTimeout(timer); }
  }

  write(bytes) { return this.inTime(this.writer.write(bytes)); }
  lines(dtr, rts) { return this.inTime(this.port.setSignals({ dataTerminalReady: dtr, requestToSend: rts })); }

  async close() {
    this.lost = true;
    try { await this.reader?.cancel(); } catch { /* It is gone. */ }
    try { await this.pump; } catch { /* The same. */ }
    try { this.writer?.releaseLock(); } catch { /* The same. */ }
    try { await this.port.close(); } catch { /* The same. */ }
  }
}

/** Runs one task of the module to its end, and gives what it says. */
async function drive(port, way, task, model = 0, yes = 0) {
  if (task === SAVE) give(crypto.getRandomValues(new Uint8Array(16)));
  if (hi.hi_begin(way, task, model, yes) !== 1) return said();
  let answer = 0;
  let shown = 0;
  for (;;) {
    const step = hi.hi_step(answer, performance.now());
    const n = step >>> 4;
    const what = step & 15;
    if (what === 0) return said();
    const bytes = what === 1 ? taken().slice() : null;
    if (performance.now() - shown > 250) {
      shown = performance.now();
      hi.hi_progress(shown);
      progress(said(), task);
    }
    answer = 1;
    try {
      if (what === 1) await port.write(bytes);
      else if (what === 2) { give(await port.read(n)); answer = 2; }
      else if (what === 3) await port.lines((n & 1) !== 0, (n & 2) !== 0);
      else await pause(n);
      if (port.lost) answer = 3;
    } catch {
      port.lost = true;
      answer = 3;
    }
  }
}

// ---- what is shown --------------------------------------------------------------------------------------------------

const STAGES = {
  connect: "Connecting",
  look: "Looking at what is on the device",
  read: "Reading. Nothing on the device is changed",
  compare: "Comparing",
  write: "Writing. Leave the cable in",
  switch: "Setting what starts",
};

let heard = "";
/** For screen readers: each stage, and every tenth part of it. */
function hear(text) {
  if (text !== heard) $("heard").textContent = heard = text;
}

function minutes(s) {
  if (s < 50) return `about ${Math.max(5, Math.ceil(s / 10) * 10)} seconds left`;
  const m = Math.round(s / 60) || 1;
  return `about ${m} ${m === 1 ? "minute" : "minutes"} left`;
}

function progress(p, task) {
  const stage = task === LEAVE ? "Starting the device" : STAGES[p.stage];
  const bar = $("progress");
  $("doing").textContent = `${stage}.`;
  if (p.total > 0) {
    const part = Math.floor((100 * p.done) / p.total);
    bar.value = part;
    const left = p.left === null ? "" : `, ${minutes(p.left)}`;
    $("left").textContent = `${part} %${left}`;
    hear(`${stage}, ${Math.floor(part / 10) * 10} per cent${part >= 10 ? left : ""}`);
  } else {
    bar.removeAttribute("value");
    $("left").textContent = "";
    hear(stage);
  }
}

function stopped(text) {
  const box = $("stop");
  box.replaceChildren(Object.assign(document.createElement("p"), { textContent: text }));
  show(box, text !== "");
  if (text) box.focus();
}

function named(i) {
  if (!i) return "nothing that starts";
  const build = i.build ? `, build ${i.build}` : "";
  if (i.name === "handos-fw") return `HandOS ${i.version}${build}`;
  return i.name ? `${i.name} ${i.version}`.trim() : "a firmware without a name";
}

function found(look) {
  const lines = [];
  if (look.kind === "handos" || look.kind === "trial") {
    lines.push(`${named(look.slots[look.running])} runs on it, from place ${look.running + 1} of 2.`);
    lines.push(`In the other place: ${named(look.slots[1 - look.running])}.`);
    if (look.kind === "trial") lines.push("This version is still on trial. Start the device and let it run for two minutes before you install another one.");
    if (look.second) lines.push("The part for Rune, which runs your own apps, is still missing. You can install it below.");
  } else if (look.kind === "other") {
    lines.push(look.other.name === "handos-fw"
      ? `${named(look.other)} is on it, with an older division of the memory. This page can only replace all of it.`
      : `Another firmware is on it, perhaps the maker's. It calls itself: ${named(look.other)}.`);
  } else if (look.kind === "unsure") {
    lines.push("The memory is divided as HandOS does it, but it cannot be told what starts. An installation may have broken off.");
  } else {
    lines.push("There is nothing on it that starts. An installation may have broken off, or it is empty.");
  }
  $("found").replaceChildren(...lines.map((l) => Object.assign(document.createElement("p"), { textContent: l })));
}

// ---- the state of the page ------------------------------------------------------------------------------------------

const state = { port: null, look: null, release: null, own: false, stored: false, copy: false, back: null, busy: false, asked: 0, ready: false };

const chosen = (name) => Number(document.querySelector(`input[name="inst-${name}"]:checked`)?.value ?? 0);
const labels = (box) => [...$(box).querySelectorAll("label")];
const ticked = (box) => labels(box).filter((l) => !l.hidden && l.querySelector("input").checked)
  .reduce((all, l) => all | Number(l.dataset.yes), 0);
const complete = (box) => labels(box).every((l) => l.hidden || l.querySelector("input").checked);

function refresh() {
  const { look, busy } = state;
  const there = look !== null;
  for (const id of ["device", "saving", "installing", "back", "leaving"]) show($(id), there);
  $("connect").disabled = busy || !state.ready || !("serial" in navigator);
  $("by-hand").disabled = $("connect").disabled;
  $("connect").textContent = there ? "Connect again" : "Connect";
  // Not while something is under way: a file or an answer that changes then would count for something else.
  for (const e of $("work").querySelectorAll("section:not(:first-child) :is(input, button)")) e.disabled = busy;

  const canUpdate = look?.kind === "handos";
  show($("way-update"), canUpdate);
  const update = canUpdate && chosen("way") === UPDATE;
  const something = state.own || state.release !== null;
  show($("nothing"), !something);
  show($("ways"), something);
  const model = chosen("model");
  const there_ = look?.slots?.[look.running ?? 0]?.build ?? 0;
  const newer = !state.own && state.release && there_ > 0 && state.release.build > there_;
  const need = !something || !there ? 0
    : (state.own ? 16 : 0) | (model !== 1 ? 4 : 0) | (update ? (newer ? 0 : 8) : 1) | state.asked;
  for (const l of labels("ticks")) show(l, (need & Number(l.dataset.yes)) !== 0);
  const ready = something && there && look.kind !== "trial" && (update || (chosen("way") === FIRST && state.stored));
  $("install").disabled = busy || !ready || !complete("ticks");
  $("install").textContent = update ? "Update" : "Replace everything and install";
  show($("first-store"), something && there && !update && !state.stored);
  show($("second"), Boolean(look?.second));

  show($("download"), $("download").href !== "");
  show($("saved"), $("download").href !== "");
  $("save").textContent = state.copy ? "Save again" : "Save";

  const back = state.back === null ? 0 : 1 | (state.back === "this" ? 0 : 32);
  for (const l of labels("back-ticks")) show(l, (back & Number(l.dataset.yes)) !== 0);
  $("bring").disabled = busy || state.back === null || !complete("back-ticks");
}

function untick(box) {
  for (const l of labels(box)) l.querySelector("input").checked = false;
}

function warn(e) { e.preventDefault(); e.returnValue = ""; }

/** One thing at a time, with a bar, and a question before the page goes. */
async function busy(what) {
  if (state.busy) return;
  state.busy = true;
  stopped("");
  show($("bar"), true);
  progress({ stage: "connect", total: 0 }, null);
  refresh();
  addEventListener("beforeunload", warn);
  let lock;
  try { lock = await navigator.wakeLock?.request("screen"); } catch { /* It is only to keep the screen on. */ }
  try {
    await what();
  } catch (e) {
    stopped(e instanceof Error && e.message ? `The browser says: ${e.message}` : "That did not work.");
  } finally {
    try { await lock?.release(); } catch { /* The same. */ }
    removeEventListener("beforeunload", warn);
    state.busy = false;
    show($("bar"), false);
    refresh();
  }
}

/** Runs a task and shows why it stopped, if it did. Gives what it found, or null. */
async function task(way, what, yes = 0) {
  const r = await drive(state.port, way, what, chosen("model"), yes);
  if (!r.stop) return r;
  state.asked |= r.needs;
  if (r.stop === "Lost" || state.port.lost) await leave();
  hear("Stopped");
  stopped(r.text);
  return null;
}

/** Closes the port. What is on the page about the device is no longer sure. */
async function leave() {
  await state.port?.close();
  state.port = null;
  state.look = null;
}

function looked(r) {
  state.look = r.look;
  state.asked = 0;
  found(r.look);
  const way = r.look.kind === "handos" ? UPDATE : FIRST;
  document.querySelector(`input[name="inst-way"][value="${way}"]`).checked = true;
}

/** With the restart into the loader the device can vanish from USB for a moment, and be another port to the browser. */
async function comesBack() {
  for (let i = 0; i < 25; i += 1) {
    await pause(200);
    const same = (await navigator.serial.getPorts()).filter((p) => {
      const { usbVendorId, usbProductId } = p.getInfo();
      return usbVendorId === USB.usbVendorId && usbProductId === USB.usbProductId;
    });
    // With several of them the visitor has to say which.
    if (same.length > 1) return null;
    if (same.length === 1) {
      const port = new Port(same[0]);
      try { await port.open(); return port; } catch { await port.close(); }
    }
  }
  return null;
}

async function connect(way) {
  let chosenPort;
  try {
    // Before anything else: the browser asks only straight after a press.
    chosenPort = await navigator.serial.requestPort({ filters: [USB] });
  } catch (e) {
    if (e.name !== "NotFoundError") throw e;
    stopped("No port was chosen. If the device is not in the list, open “No port in the list, or no answer”.");
    return;
  }
  await leave();
  state.port = new Port(chosenPort);
  try {
    await state.port.open();
  } catch {
    state.port = null;
    stopped("The port cannot be opened. Another program may be using it, or another tab. On Linux you may lack the right to use it.");
    return;
  }
  let r;
  let isThere = true;
  // Seen on a device, once in some fifteen times: after the restart it takes nothing for ten seconds, until its own
  // watchdog restarts it. Another restart helps.
  for (let i = 0; i < 3; i += 1) {
    state.port.patience = 2500;
    r = await drive(state.port, way, LOOK);
    if (r.stop === "Lost" && way === LINES) {
      await state.port.close();
      const port = await comesBack();
      isThere = Boolean(port);
      if (!port) break;
      state.port = port;
      port.patience = 2500;
      r = await drive(port, SAME, LOOK);
    }
    if (way !== LINES || (r.stop !== "Lost" && r.stop !== "Silent")) break;
    if (state.port.lost) {
      await state.port.close();
      const port = await comesBack();
      isThere = Boolean(port);
      if (!port) break;
      state.port = port;
    }
  }
  state.port.patience = 10000;
  if (r.stop) {
    await leave();
    hear("Stopped");
    // Its port is there, and it takes nothing: that is no broken cable.
    const isDeaf = r.stop === "Lost" && isThere && way === LINES;
    stopped(isDeaf ? "The device does not answer. Bring it into its loader by hand, as described below, and connect again." : r.text);
    return;
  }
  looked(r);
  refresh();
  $("h-device").focus();
}

async function save() {
  if (!await task(SAME, SAVE)) return;
  state.copy = true;
  state.stored = false;
  $("check").value = "";
  $("check-says").textContent = "";
  const link = $("download");
  if (link.href) URL.revokeObjectURL(link.href);
  const data = view(hi.hi_copy(), hi.hi_copy_len());
  link.href = URL.createObjectURL(new Blob([data], { type: "application/octet-stream" }));
  link.download = `t-deck-pro-copy-${new Date().toISOString().slice(0, 10)}.bin`;
  untick("ticks");
  hear("The copy is whole. Store the file now, and choose it here.");
}

/** The boot loader is needed for a first installation only. The module knows the one that it takes. */
async function loader() {
  const r = await fetch("loader.bin");
  if (!r.ok) throw new Error("the file loader.bin is not on this site");
  file(2, new Uint8Array(await r.arrayBuffer()));
}

async function install() {
  const what = chosen("way");
  const yes = ticked("ticks");
  if (what === FIRST) await loader();
  const r = await task(SAME, what, yes);
  untick("ticks");
  if (!r) return;
  looked(r);
  hear("Installed");
  $("found").prepend(Object.assign(document.createElement("p"), {
    textContent: what === FIRST
      ? "HandOS is installed. Press “Start the device”."
      : "The new version is installed. Press “Start the device” and let it run for two minutes. If it does not start well three times, the one before comes back.",
  }));
  refresh();
  $("h-device").focus();
}

async function second() {
  const r = await task(SAME, SECOND);
  if (r) looked(r);
}

async function bringBack() {
  const r = await task(SAME, BACK, ticked("back-ticks"));
  untick("back-ticks");
  if (!r) return;
  const again = await task(SAME, LOOK);
  if (!again) return;
  looked(again);
  $("found").prepend(Object.assign(document.createElement("p"), { textContent: "The copy is back on the device." }));
  hear("The copy is back on the device.");
  refresh();
  $("h-device").focus();
}

async function start() {
  const r = await task(SAME, LEAVE);
  // It takes a moment, and a restart by its watchdog needs the port no longer.
  await pause(300);
  await leave();
  if (r) hear("The device starts");
}

/** Lets the visitor choose a file for the module, and says next to it what came of that. */
function chooser(id, what, most, then) {
  $(id).addEventListener("change", async () => {
    const says = $(`${id}-says`);
    const f = $(id).files[0];
    says.textContent = "";
    let r = null;
    if (f && f.size > most) r = { good: false, text: "This file is too large to be one of these." };
    else if (f) {
      says.textContent = "Checking…";
      await pause(30);
      r = file(what, new Uint8Array(await f.arrayBuffer()));
    }
    says.textContent = then(r) ?? r?.text ?? "";
    refresh();
  });
}

// ---- the release ----------------------------------------------------------------------------------------------------

/** release.json is a signpost: version, build, name, size and hash of one signed file. What counts is that file's own
    signed beginning, which the module checks; both have to say the same. */
async function release() {
  if (!hi.hi_has_key()) return null;
  const r = await fetch("release/release.json", { cache: "no-cache" });
  if (r.status === 404) return null;
  const wrong = new Error("The release on this site is damaged. Nothing can be installed from here now.");
  const m = r.ok ? await r.json().catch(() => null) : null;
  if (!m || !/^[A-Za-z0-9._-]+$/.test(m.file) || !(m.bytes > 0 && m.bytes < 9e6)) throw wrong;
  const f = await fetch(`release/${m.file}`);
  if (!f.ok) throw wrong;
  const bytes = new Uint8Array(await f.arrayBuffer());
  const hash = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map((b) => b.toString(16).padStart(2, "0"));
  if (bytes.length !== m.bytes || hash.join("") !== m.sha256) throw wrong;
  const is = file(0, bytes);
  if (!is.good) throw new Error(is.text);
  if (is.version !== m.version || is.build !== m.build) throw wrong;
  return is;
}

function releaseSays(...parts) {
  const p = document.createElement("p");
  p.append(Object.assign(document.createElement("b"), { textContent: parts[0] }), ` ${parts[1]}`);
  $("release").replaceChildren(p);
}

// ---- the beginning --------------------------------------------------------------------------------------------------

async function begin() {
  const none = [...$("release").childNodes];
  show($("unable"), !("serial" in navigator));
  $("connect").addEventListener("click", () => busy(() => connect(LINES)));
  $("by-hand").addEventListener("click", () => busy(() => connect(HAND)));
  $("save").addEventListener("click", () => busy(save));
  $("install").addEventListener("click", () => busy(install));
  $("second").addEventListener("click", () => busy(second));
  $("bring").addEventListener("click", () => busy(bringBack));
  $("leave").addEventListener("click", () => busy(start));
  $("work").addEventListener("change", refresh);
  chooser("check", 5, COPY_BYTES, (r) => {
    if (r?.good) state.stored = true;
    return r?.good ? "The stored file is the same as the copy." : r && "This file is not the copy, or it is damaged. Store it again.";
  });
  chooser("old-copy", 4, COPY_BYTES, (r) => {
    if (r?.good) state.copy = state.stored = true;
    return r?.good ? "The file is whole and from this device. Whether it will do, the installation checks." : r?.stop === "OtherDevice" ? "This file is not from this device, or it does not say so." : null;
  });
  chooser("own", 1, 0x4F0000, (r) => {
    state.own = Boolean(r?.good);
    untick("ticks");
    return r?.good ? "This is a firmware for this device. It is used instead of a release." : null;
  });
  chooser("copy", 3, COPY_BYTES, (r) => {
    state.back = r?.good ? r.from : null;
    untick("back-ticks");
    return { this: "The file is whole and from this device.", another: "The file is whole, but from another device.", unknown: "The file has the right length and holds a firmware. It does not say which device it is from, nor whether it is whole." }[r?.from] ?? null;
  });

  const got = await fetch("pkg/hand_install.wasm");
  if (!got.ok) throw new Error("The program of this page is not in this copy of the site.");
  hi = (await WebAssembly.instantiate(await got.arrayBuffer(), {})).instance.exports;
  if (hi.hi_has_key()) releaseSays("Looking for the release.", "A moment.");
  try {
    state.release = await release();
    if (!state.release) $("release").replaceChildren(...none);
    else releaseSays(`HandOS ${state.release.version}, build ${state.release.build}.`, "Its signatures are right.");
  } catch (e) {
    releaseSays("No release can be offered.", e.message);
  }
  // Only now: the module takes no file while it works with a device.
  state.ready = true;
  refresh();
}

begin().catch((e) => stopped(e.message));
