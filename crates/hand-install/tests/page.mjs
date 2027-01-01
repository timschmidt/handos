// The page Install in Chromium without a window: `cargo xtask install-page --test` makes the folder and starts this.
//
// The browser gets no serial port of this PC: Web Serial is switched off in it, and `navigator.serial` is made up here,
// in front of the simulated chip. Nothing but node and the browser is needed.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, existsSync, writeFileSync } from "node:fs";
import { join, normalize, extname } from "node:path";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";

const dir = process.argv[2];
const data = (name) => join(dir, "data", name);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- the site -------------------------------------------------------------------------------------------------------

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".json": "application/json" };
const changed = new Map(); // paths that a test answers otherwise
let late = 0; // ms that the release takes
const server = createServer(async (q, a) => {
  const path = normalize(decodeURIComponent(new URL(q.url, "http://x").pathname)).replace(/\/$/, "/index.html");
  if (path === "/favicon.ico") { a.writeHead(204).end(); return; } // the frame of the site names its icon
  if (path.endsWith(".hup")) await wait(late);
  const other = changed.get(path);
  const from = path.startsWith("/data/") ? join(dir, path) : join(dir, "www", path);
  if (other === null || (!other && !existsSync(from))) { a.writeHead(404).end(); return; }
  a.writeHead(200, { "content-type": TYPES[extname(path)] ?? "application/octet-stream" }).end(other ?? readFileSync(from));
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const site = `http://127.0.0.1:${server.address().port}`;

// ---- the browser ----------------------------------------------------------------------------------------------------

const profile = mkdtempSync(join(tmpdir(), "inst-"));
const downloads = join(profile, "downloads");
const program = ["/usr/bin/chromium-browser", "/usr/bin/chromium", "/usr/bin/google-chrome"].find(existsSync);
assert(program, "this test needs Chromium");
const browser = spawn(program, [
  "--headless=new", "--disable-blink-features=Serial", "--disable-features=WebUSB", "--no-first-run", "--disable-gpu",
  "--disable-background-networking", "--disable-component-update", "--disable-sync", "--mute-audio",
  `--user-data-dir=${profile}`, "--remote-debugging-port=0", "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });
let log = "";
const address = await new Promise((yes, no) => {
  browser.stderr.on("data", (d) => {
    log += d;
    const m = /DevTools listening on (ws:\S+)/.exec(log);
    if (m) yes(m[1]);
  });
  browser.on("exit", () => no(new Error(`Chromium ended: ${log.slice(-800)}`)));
});
const socket = new WebSocket(address);
await new Promise((r) => { socket.onopen = r; });
let count = 0;
const open = new Map();
const events = [];
socket.onmessage = ({ data: d }) => {
  const m = JSON.parse(d);
  if (m.id) { const { yes, no } = open.get(m.id); open.delete(m.id); m.error ? no(new Error(m.error.message)) : yes(m.result); }
  else events.push(m);
};
const send = (method, params = {}, sessionId) => new Promise((yes, no) => {
  count += 1;
  open.set(count, { yes, no });
  socket.send(JSON.stringify({ id: count, method, params, sessionId }));
});

/** A page of its own. `flash` is what the made-up device holds; none means a browser without Web Serial. */
class Tab {
  static async open(flash, options = {}) {
    const t = new Tab();
    const { targetId } = await send("Target.createTarget", { url: "about:blank" });
    t.target = targetId;
    t.session = (await send("Target.attachToTarget", { targetId, flatten: true })).sessionId;
    for (const d of ["Page", "Runtime", "DOM", "Log", "Accessibility"]) await t.send(`${d}.enable`);
    await send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: downloads });
    if (options.size) await t.send("Emulation.setDeviceMetricsOverride", { ...options.size, deviceScaleFactor: 1, mobile: false });
    if (options.dark) await t.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
    if (flash) await t.send("Page.addScriptToEvaluateOnNewDocument", { source: `(${made})(${JSON.stringify({ flash, ...options })})` });
    await t.send("Page.navigate", { url: `${site}/install/` });
    await t.until(`document.readyState === "complete" && document.getElementById("inst-release")`);
    if (flash) await t.until(`!document.getElementById("inst-connect").disabled`);
    return t;
  }
  send(method, params) { return send(method, params, this.session); }
  async run(expression) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true });
    if (r.exceptionDetails) throw new Error(`${expression}: ${r.exceptionDetails.exception?.description}`);
    return r.result.value;
  }
  async until(expression, seconds = 120) {
    for (let i = 0; i < seconds * 20; i += 1) {
      if (await this.run(`Boolean(${expression})`).catch(() => false)) return;
      await wait(50);
    }
    throw new Error(`waited in vain for ${expression}; the page says: ${await this.run("document.getElementById('inst-work').innerText")}`);
  }
  shown(id) { return this.run(`document.getElementById("inst-${id}").checkVisibility()`); }
  text(id) { return this.run(`document.getElementById("inst-${id}").innerText`); }
  /** Presses a button as a person can: only if it is there and not switched off. Then waits for its end. */
  async press(id) {
    assert(await this.run(`(e => e.checkVisibility() && !e.disabled)(document.getElementById("inst-${id}"))`), `${id} cannot be pressed`);
    await this.run(`document.getElementById("inst-${id}").click()`);
    await wait(30);
    await this.until(`document.getElementById("inst-bar").hidden`);
  }
  pick(name, value) { return this.run(`document.querySelector('input[name="inst-${name}"][value="${value}"]').click()`); }
  ticks(box) { return this.run(`[...document.querySelectorAll("#inst-${box} label")].filter(l => l.checkVisibility()).map(l => Number(l.dataset.yes))`); }
  tick(box) { return this.run(`document.querySelectorAll("#inst-${box} label").forEach(l => { const i = l.querySelector("input"); if (l.checkVisibility() && !i.checked) i.click(); })`); }
  can(id) { return this.run(`!document.getElementById("inst-${id}").disabled`); }
  async file(id, path) {
    const { root } = await this.send("DOM.getDocument");
    const { nodeId } = await this.send("DOM.querySelector", { nodeId: root.nodeId, selector: `#inst-${id}` });
    await this.send("DOM.setFileInputFiles", { nodeId, files: [path] });
    await this.until(`!["", "Checking…"].includes(document.getElementById("inst-${id}-says").textContent)`);
    return this.text(`${id}-says`);
  }
  async flash() {
    const b = await this.run(`(async () => { const f = chip.flash(); const h = new Uint8Array(await crypto.subtle.digest("SHA-256", f)); return [...h].join(); })()`);
    return b;
  }
  async close() {
    const bad = events.filter((e) => e.sessionId === this.session)
      .filter((e) => e.method === "Runtime.exceptionThrown" || (e.method === "Log.entryAdded" && e.params.entry.level === "error"))
      .map((e) => e.params.entry?.text ?? e.params.exceptionDetails.exception?.description);
    await send("Target.closeTarget", { targetId: this.target });
    assert.deepEqual(bad, [], "the browser complains");
  }
}

/** Runs in the page, before all else: a port that is none, in front of the simulated chip. */
function made(options) {
  let sim;
  const ready = (async () => {
    const w = await (await fetch("/install/sim.wasm")).arrayBuffer();
    sim = (await WebAssembly.instantiate(w, {})).instance.exports;
    const flash = new Uint8Array(await (await fetch(`/data/${options.flash}`)).arrayBuffer());
    give(flash);
    sim.sim_new();
  })();
  const give = (b) => {
    const at = sim.hi_room(b.length); // may move the memory
    new Uint8Array(sim.memory.buffer, at, b.length).set(b);
  };
  const out = () => new Uint8Array(sim.memory.buffer, sim.hi_out(), sim.hi_out_len()).slice();
  let port;
  let resets = 0;
  let hangs = options.hangs ?? 0;
  class Port {
    getInfo() { return { usbVendorId: 0x303a, usbProductId: 0x1001 }; }
    async open() {
      if (this.isOpen) throw new DOMException("open already", "InvalidStateError");
      this.isOpen = true;
      this.lines = [false, false];
      this.readable = new ReadableStream({ start: (c) => { this.to = c; } });
      this.writable = new WritableStream({ write: (b) => this.take(b) });
    }
    gone() {
      if (!this.isOpen) return;
      this.readable = null;
      this.to.error(new DOMException("The device has been lost.", "NetworkError"));
      throw new DOMException("The device has been lost.", "NetworkError");
    }
    async take(b) {
      // A chip that hangs takes nothing, and the write waits.
      if (this.hangs) await new Promise(() => {});
      if (options.slow) await new Promise((r) => setTimeout(r, 1));
      give(b);
      if (sim.sim_write() === 0) this.gone();
      this.fetch();
    }
    fetch() {
      for (;;) {
        if (sim.sim_read() === 0) this.gone();
        const b = out();
        if (!b.length) return;
        this.to.enqueue(b);
      }
    }
    async setSignals({ dataTerminalReady: d, requestToSend: r }) {
      if (!this.isOpen) throw new DOMException("not open", "InvalidStateError");
      const restarts = r && !d && this.lines.join() !== "false,true";
      this.lines = [d, r];
      if (restarts) this.hangs = hangs-- > 0;
      if (sim.sim_lines(Number(d), Number(r)) === 0) this.gone();
      if (restarts && options.vanishes && resets++ === 0) {
        // The device comes back as another port, as if it had been plugged in anew.
        const old = port;
        port = null;
        setTimeout(() => { port = new Port(); }, 500);
        old.gone();
      }
      this.fetch();
    }
    async close() { this.isOpen = false; this.readable = null; this.writable = null; }
  }
  port = new Port();
  const serial = {
    async requestPort({ filters }) {
      await ready;
      if (options.none) throw new DOMException("No port selected by the user.", "NotFoundError");
      if (filters[0].usbVendorId !== 0x303a) throw new Error("any port would do");
      return port;
    },
    async getPorts() { return port ? [port] : []; },
  };
  Object.defineProperty(navigator, "serial", { value: serial });
  window.chip = {
    cut: (n) => sim.sim_cut(n),
    flash: () => { sim.sim_flash(); return out(); },
    starts: () => sim.sim_starts(),
    isInLoader: () => sim.sim_is_in_loader() === 1,
  };
}

const { createHash } = await import("node:crypto");
const hash = (path) => [...createHash("sha256").update(readFileSync(path)).digest()].join();
const copyFile = () => join(downloads, readdirSync(downloads).find((f) => f.endsWith(".bin")));

// ---- what is tried --------------------------------------------------------------------------------------------------

const tests = {
  async "a browser that cannot, and none of this PC's ports"() {
    const t = await Tab.open(null);
    assert.equal(await t.run(`"serial" in navigator`), false, "Web Serial is on: stop, or a real port could be reached");
    await t.until(`document.getElementById("inst-unable").checkVisibility()`);
    assert.equal(await t.can("connect"), false);
    await t.close();
  },

  async "as published today: no key, no release, but a copy and back"() {
    changed.set("/install/pkg/hand_install.wasm", readFileSync(join(dir, "without-key.wasm")));
    const t = await Tab.open("maker.bin");
    assert.match(await t.text("release"), /There is no release yet/);
    await t.press("connect");
    assert.match(await t.text("found"), /factory_<b>test 1\.1/);
    assert.match(await t.text("nothing"), /nothing to offer/);
    assert.equal(await t.can("install"), false);
    assert.equal(await t.shown("ways"), false);
    // A file of one's own is possible, behind its word.
    assert.match(await t.run(`document.querySelector("#inst-own").closest("details").open = true, ""`) + await t.file("own", data("no-guard.bin")), /charger/);
    assert.equal(await t.shown("ways"), false);
    assert.match(await t.file("own", data("own.bin")), /for this device/);
    assert.deepEqual(await t.ticks("ticks"), [16, 4, 1]);
    await t.close();
  },

  async "save, store, compare, first installation, start, and back again"() {
    const t = await Tab.open("maker.bin");
    assert.match(await t.text("release"), /HandOS 0\.9, build 5/);
    await t.press("connect");
    assert.equal(await t.run("document.activeElement.id"), "inst-h-device");
    await t.pick("model", 1);
    await t.tick("ticks");
    assert.equal(await t.can("install"), false, "without a copy");
    await t.press("save");
    assert.equal(await t.flash(), hash(data("maker.bin")));
    await t.run(`document.getElementById("inst-download").click()`);
    for (let i = 0; i < 200 && !(existsSync(downloads) && readdirSync(downloads).some((f) => f.endsWith(".bin"))); i += 1) await wait(50);
    await wait(200);
    const copy = copyFile();
    assert.match(copy, /t-deck-pro-copy-\d{4}-\d\d-\d\d\.bin$/);
    assert.equal(statSync(copy).size, 16 * 1024 * 1024 + 4096);
    assert(readFileSync(copy).subarray(0, 1 << 24).equals(readFileSync(data("maker.bin"))));
    await t.tick("ticks");
    assert.equal(await t.can("install"), false, "nobody has seen the stored file");
    assert.match(await t.file("check", data("maker.bin")), /not the copy/);
    assert.equal(await t.can("install"), false, "another file than the copy");
    assert(await t.shown("first-store"));
    assert.match(await t.file("check", copy), /same as the copy/);
    assert.equal(await t.shown("first-store"), false);

    assert.deepEqual(await t.ticks("ticks"), [1]);
    await t.run(`document.querySelectorAll("#inst-ticks input").forEach(i => { if (i.checked) i.click(); })`);
    assert.equal(await t.can("install"), false, "without a word");
    await t.tick("ticks");
    await t.press("install");
    assert.equal(await t.text("stop"), "");
    assert.match(await t.text("found"), /HandOS is installed/);
    assert.equal(await t.flash(), hash(data("installed.bin")), "other bytes than by the rules");
    await t.press("leave");
    assert.equal(await t.run("chip.isInLoader()"), false);
    assert.equal(await t.run("chip.starts()"), 0x10000);
    assert.equal(await t.shown("device"), false);

    await t.press("connect");
    assert.match(await t.file("copy", copy), /from this device/);
    assert.deepEqual(await t.ticks("back-ticks"), [1]);
    assert.equal(await t.can("bring"), false);
    await t.tick("back-ticks");
    await t.press("bring");
    assert.match(await t.text("found"), /copy is back/);
    assert.equal(await t.flash(), hash(data("maker.bin")));
    await t.close();
  },

  async "a device that hangs after the restart is restarted again"() {
    const t = await Tab.open("handos.bin", { hangs: 1 });
    await t.press("connect");
    assert.match(await t.text("found"), /runs on it/);
    await t.close();
    const u = await Tab.open("handos.bin", { hangs: 9 });
    await u.press("connect");
    assert.match(await u.text("work"), /does not answer/);
    assert(await u.can("connect"));
    await u.close();
  },

  async "an update, on a device that vanishes with the restart"() {
    const t = await Tab.open("handos.bin", { vanishes: true });
    await t.press("connect");
    assert.match(await t.text("found"), /HandOS 0\.8, build 4 runs on it, from place 1 of 2/);
    assert.deepEqual(await t.ticks("ticks"), [4], "nobody said which model it is");
    await t.pick("model", 1);
    assert.deepEqual(await t.ticks("ticks"), []);
    await t.press("install");
    assert.equal(await t.text("stop"), "");
    assert.match(await t.text("found"), /still on trial/);
    assert.equal(await t.can("install"), false);
    assert.equal(await t.run("chip.starts()"), 0x510000);
    await t.close();
  },

  async "a cable that comes out"() {
    const t = await Tab.open("handos.bin");
    await t.press("connect");
    await t.pick("model", 1);
    await t.run("chip.cut(60)");
    await t.press("install");
    assert.match(await t.text("stop"), /connection broke/);
    assert.equal(await t.run("document.activeElement.id"), "inst-stop");
    assert.equal(await t.shown("device"), false);
    assert.equal(await t.run("chip.starts()"), 0x10000);
    await t.run("chip.cut(0)");
    await t.press("connect");
    await t.press("install");
    assert.equal(await t.run("chip.starts()"), 0x510000);
    await t.close();
  },

  async "a question before the page goes, and only while it works"() {
    const t = await Tab.open("handos.bin", { slow: true });
    const asks = () => t.run(`!window.dispatchEvent(new Event("beforeunload", { cancelable: true }))`);
    await t.press("connect");
    assert.equal(await asks(), false);
    await t.run(`document.getElementById("inst-save").click()`);
    await wait(100);
    assert.equal(await asks(), true);
    assert.equal(await t.can("save"), false);
    await t.until(`/per cent/.test(document.getElementById("inst-heard").textContent)`);
    await t.until(`/% *, about \\d+ (seconds|minutes?) left/.test(document.getElementById("inst-left").textContent)`);
    await t.until(`document.getElementById("inst-bar").hidden`);
    assert.equal(await asks(), false);
    await t.close();
  },

  async "a release that is damaged, or says something else"() {
    const about = JSON.parse(readFileSync(join(dir, "www/install/release/release.json")));
    const bytes = readFileSync(join(dir, "www/install/release", about.file));
    const sum = (b) => createHash("sha256").update(b).digest("hex");
    const at = `/install/release/${about.file}`;
    const damaged = Buffer.from(bytes);
    damaged[9000] ^= 1;
    const forged = Buffer.from(bytes);
    forged[300] ^= 1;
    const cases = [
      [{ [at]: damaged }, /damaged/],
      [{ [at]: damaged, about: { sha256: sum(damaged) } }, /damaged/],
      [{ [at]: forged, about: { sha256: sum(forged) } }, /not signed/],
      [{ about: { build: 6 } }, /damaged/],
      [{ about: { version: "1.0" } }, /damaged/],
      [{ about: { file: "../../data/own.bin" } }, /damaged/],
      [{ "/install/release/release.json": Buffer.from("<html>") }, /damaged/],
    ];
    for (const [change, says] of cases) {
      changed.clear();
      for (const [k, v] of Object.entries(change)) {
        if (k === "about") changed.set("/install/release/release.json", Buffer.from(JSON.stringify({ ...about, ...v })));
        else changed.set(k, v);
      }
      const t = await Tab.open("handos.bin");
      await t.until(`!/no release yet/.test(document.getElementById("inst-release").textContent)`);
      assert.match(await t.text("release"), says);
      await t.press("connect");
      assert.equal(await t.can("install"), false);
      await t.close();
    }
  },

  async "a release that takes its time"() {
    late = 1500;
    const t = await Tab.open(null);
    await t.close();
    const u = await Tab.open("handos.bin");
    late = 0;
    // Connect waited for it.
    assert.match(await u.text("release"), /HandOS 0\.9, build 5/);
    await u.close();
  },

  async "nobody chose a port"() {
    const t = await Tab.open("handos.bin", { none: true });
    await t.press("connect");
    assert.match(await t.text("stop"), /No port was chosen/);
    await t.close();
  },

  async "small and large, light and dark: nothing wider than the page, all named"() {
    for (const [width, dark] of [[360, false], [768, true], [1280, false]]) {
      const t = await Tab.open("handos.bin", { dark, size: { width, height: 900 } });
      await t.press("connect");
      assert(await t.run(`document.documentElement.scrollWidth <= innerWidth`), `${width} px`);
      const { nodes } = await t.send("Accessibility.getFullAXTree");
      for (const n of nodes.filter((n) => !n.ignored && ["button", "checkbox", "radio", "progressbar", "link"].includes(n.role?.value))) {
        assert(n.name?.value, `a ${n.role.value} without a name`);
      }
      const small = await t.run(`[...document.querySelectorAll("#inst button, #inst-work label, #inst summary")].filter(e => e.checkVisibility() && e.getBoundingClientRect().height < 43.5).map(e => e.textContent)`);
      assert.deepEqual(small, []);
      if (process.env.INST_PICTURES) {
        const { data: png } = await t.send("Page.captureScreenshot", { captureBeyondViewport: true, format: "png" });
        writeFileSync(join(process.env.INST_PICTURES, `install-${width}.png`), Buffer.from(png, "base64"));
      }
      await t.close();
    }
  },
};

let bad = 0;
try {
  for (const [name, test] of Object.entries(tests)) {
    changed.clear();
    const from = Date.now();
    try {
      await test();
      console.log(`ok      ${name} (${((Date.now() - from) / 1000).toFixed(1)} s)`);
    } catch (e) {
      bad += 1;
      console.log(`FAILED  ${name}\n${e.stack}`);
      // Without its first test the rest must not run.
      if (bad === 1 && name.startsWith("a browser that cannot")) break;
    }
  }
} finally {
  browser.removeAllListeners("exit");
  const ended = new Promise((r) => browser.on("exit", r));
  await Promise.race([send("Browser.close").catch(() => {}), wait(3000)]);
  await Promise.race([ended, wait(5000)]);
  if (browser.exitCode === null) browser.kill();
  server.close();
  await wait(300);
  rmSync(profile, { recursive: true, force: true });
}
console.log(bad ? `${bad} failed` : `${Object.keys(tests).length} passed`);
process.exit(bad ? 1 : 0);
