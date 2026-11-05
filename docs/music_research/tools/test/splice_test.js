// node splice_test.js ../measure.js
// Checks whether dropped recorder blocks (the browser recorder captures 4096-sample blocks, and a
// busy tab can lose some) make the tempo finder lock onto block-multiple tempos.
// At 96 kHz a beat of 10, 11, 12 or 14 blocks is 140.6, 127.8, 117.2 or 100.4 BPM.
const fs = require("fs");
global.window = {};
global.document = { querySelector: () => null };
eval(fs.readFileSync(process.argv[2] || "../measure.js", "utf8"));

const SR = 96000, SECONDS = 120, BLOCK = 4096;
let seed = 12345;
const rand = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 4294967296);

function signal(kind) {
  const n = SR * SECONDS, L = new Float32Array(n), R = new Float32Array(n);
  let lp = 0;
  // A soft pad: low-passed noise with a slow swell. No pulse.
  for (let i = 0; i < n; i++) {
    lp += 0.02 * ((rand() * 2 - 1) - lp);
    const swell = 0.6 + 0.4 * Math.sin(2 * Math.PI * i / SR / 9);
    L[i] = R[i] = 0.3 * lp * swell;
  }
  const pluck = (t0, f, amp) => {
    const s = Math.floor(t0 * SR);
    for (let k = 0; k < SR * 0.6 && s + k < n; k++) {
      const v = amp * Math.exp(-k / (SR * 0.15)) * Math.sin(2 * Math.PI * f * k / SR);
      L[s + k] += v; R[s + k] += v;
    }
  };
  if (kind === "random_plucks") {
    for (let t = 0.3; t < SECONDS; t += 0.15 + rand() * 0.6) pluck(t, 150 + rand() * 300, 0.25);
  }
  if (kind === "soft_88") {
    const beat = 60 / 88;
    for (let t = 0.5; t < SECONDS; t += beat) pluck(t, 196, 0.2);
  }
  return [L, R];
}

function dropBlocks([L, R], share) {
  const keepL = [], keepR = [];
  for (let s = 0; s + BLOCK <= L.length; s += BLOCK) {
    if (rand() < share) continue;
    keepL.push(L.subarray(s, s + BLOCK)); keepR.push(R.subarray(s, s + BLOCK));
  }
  const join = parts => { const out = new Float32Array(parts.length * BLOCK); parts.forEach((p, i) => out.set(p, i * BLOCK)); return out; };
  return [join(keepL), join(keepR)];
}

for (const kind of ["pad_only", "random_plucks", "soft_88"]) {
  for (const share of [0, 0.02]) {
    seed = 999;
    let [L, R] = signal(kind);
    if (share) [L, R] = dropBlocks([L, R], share);
    const r = window.__meas.analyse(L, R, SR, { name: kind });
    const c = r.tempo.candidates.map(x => `${x.bpm}:${x.score}`).join(" ");
    console.log(`${kind.padEnd(14)} drops ${String(share * 100).padStart(2)} %  bpm ${r.tempo.bpm}  [${c}]`);
  }
}
