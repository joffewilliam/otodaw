// node harness.js <measure.js> <raw.f32> <sampleRate> -> prints analysis JSON (summary fields).
const fs = require("fs");
const [, , measPath, rawPath, srArg, full] = process.argv;
global.window = {};
global.document = { querySelector: () => null };
eval(fs.readFileSync(measPath, "utf8"));
const buf = fs.readFileSync(rawPath);
const all = new Float32Array(buf.buffer, buf.byteOffset, buf.length / 4);
const n = all.length / 2, L = new Float32Array(n), R = new Float32Array(n);
for (let i = 0; i < n; i++) { L[i] = all[2 * i]; R[i] = all[2 * i + 1]; }
const t0 = Date.now();
const r = window.__meas.analyse(L, R, Number(srArg), { name: rawPath });
r.ms = Date.now() - t0;
if (!full) {
  for (const k of ["kick", "snare", "hat"]) { delete r.drums[k].strength_32; delete r.drums[k].hit_odds_32; delete r.drums[k].strength_16; }
  delete r.low_share_per_bar; delete r.pitch_classes; delete r.bass_pitch_classes;
}
console.log(JSON.stringify(r, null, 1));
