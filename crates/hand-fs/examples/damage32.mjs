// Runs damage32.wasm; see damage32.rs. A panic ends the instance, so each one begins a new one.
import { readFileSync } from "node:fs";

const [file, cases = "3000"] = process.argv.slice(2);
const wasm = new WebAssembly.Module(readFileSync(file));
let it, bases;
const start = () => {
  it = new WebAssembly.Instance(wasm, {}).exports;
  bases = it.setup();
};
const bad = new Map();
let mounts = 0;
const run = (what, call) => {
  try {
    mounts += call();
  } catch {
    const text = new TextDecoder().decode(new Uint8Array(it.memory.buffer, it.text(), it.text_len()));
    const place = text.split("\n")[0];
    const seen = bad.get(place) ?? { first: what, times: 0, text };
    seen.times++;
    bad.set(place, seen);
    start();
  }
};
start();
for (const first of [0xffffffff, 0xfffffffe, 0x0fffffff, 0, 1, 2, 5])
  for (const bits of [1, 11, 32, 33, 64]) run(`first ${first}, ${bits} bits`, () => it.entries(bases, first, bits));
for (let seed = 0; seed < Number(cases); seed++) run(`case ${seed}`, () => it.case(bases, seed));
console.log(`${mounts} mounts`);
for (const seen of bad.values()) console.log(seen);
process.exit(bad.size || mounts < 1000 ? 1 : 0);
