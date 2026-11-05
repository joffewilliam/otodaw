// node analyse_file.js <measure.js> <raw.f32> <sampleRate> <meta.json>
// Runs measure.js's analysis on interleaved stereo float32 and prints the full result as JSON.
// measure_local.py calls it; the meta file holds the fields the browser recorder would add.
const fs = require("fs");
const [, , measPath, rawPath, srArg, metaPath] = process.argv;
global.window = {};
global.document = { querySelector: () => null };
eval(fs.readFileSync(measPath, "utf8"));
const buf = fs.readFileSync(rawPath);
const all = new Float32Array(buf.buffer, buf.byteOffset, buf.length / 4);
const n = all.length / 2, L = new Float32Array(n), R = new Float32Array(n);
for (let i = 0; i < n; i++) { L[i] = all[2 * i]; R[i] = all[2 * i + 1]; }
const meta = JSON.parse(fs.readFileSync(metaPath, "utf8"));
process.stdout.write(JSON.stringify(window.__meas.analyse(L, R, Number(srArg), meta)));
