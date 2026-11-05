// Measure a YouTube video's music while it plays in the browser. No audio is saved: the samples
// stay in page memory until the measurements are made, then they are dropped.
//
// Use (from the browser pane's JavaScript tool, on a youtube.com/watch page):
//   1. Run this file once in the tab. It defines window.__meas.
//   2. __meas.start("<name>", {maxSeconds: 300})  waits out ads, plays from 0:00, records, measures.
//   3. __meas.status  shows progress; __meas.results["<name>"] holds the measurements when done.
//   4. __meas.next("<videoId>", "<name>")  loads another video in the same tab and measures it.
//   5. __meas.queue([["<videoId>", "<name>"], ...])  measures a list, one after another.
// YouTube's page blocks fetching scripts from 127.0.0.1, so paste the file text in.
// The tab is silent while it records (see quiet()); the recording still gets the full sound.
// Record one tab at a time, with the browser pane showing. A background tab can stall the player;
// the recorder pauses while the video clock is stopped, and tools/save_measurement.py refuses a
// result with silent bars or a clock_ratio more than 0.5 % off.
//
// Measurements (same methods as tools/music/band_profile.py where they overlap):
//   loudness (BS.1770 integrated, short-term range, peak-to-loudness), five-band balance and
//   centroid, tempo, key, a beat grid that follows tempo drift, drum step patterns (kick / snare /
//   hat onsets on a 16- and 32-step grid), backbeat feel, swing, energy per bar, drops, stereo
//   width per band, and how the bass and mid sounds move in the loudest bars (modulation rates as
//   note values, timbre movement, whether brightness and level move together like a plain filter
//   sweep).
//
// Checked (version 2, 2026-11-05) against click tracks with known swing (0, 0.5 and 1.0 on 16ths,
// 0.6 on 8ths: read 0.55, 1.03, 0.65, straight = none) and three of our own renders at 140, 144
// and 140 BPM (read 140.08, 144.02, 140.09). On dense mixes, swing reads "can't tell" (null)
// rather than a number when off-beat onsets are scattered, and drum grids pick up other parts in
// the same band.
// Version 4 (2026-11-05): the 15 pilot tracks, downloaded and analysed with measure_local.py, match
// all 14 published BPMs within 2 % (half or double on 2).
(() => {
  if (window.__meas && window.__meas.version === 4) return "already loaded";
  const M = window.__meas = { version: 4, results: {}, status: "idle" };

  // ---------------------------------------------------------------- FFT (radix-2, in place)
  const fftCache = {};
  function fftTables(n) {
    if (fftCache[n]) return fftCache[n];
    const rev = new Uint32Array(n), bits = Math.log2(n);
    for (let i = 0; i < n; i++) {
      let r = 0;
      for (let b = 0; b < bits; b++) r |= ((i >> b) & 1) << (bits - 1 - b);
      rev[i] = r;
    }
    const cos = new Float64Array(n / 2), sin = new Float64Array(n / 2);
    for (let i = 0; i < n / 2; i++) { cos[i] = Math.cos(2 * Math.PI * i / n); sin[i] = -Math.sin(2 * Math.PI * i / n); }
    const win = new Float64Array(n);
    for (let i = 0; i < n; i++) win[i] = 0.5 - 0.5 * Math.cos(2 * Math.PI * i / n);
    return (fftCache[n] = { rev, cos, sin, win });
  }
  // Power spectrum (bins 0..n/2) of x[start .. start+n) with a Hann window.
  function power(x, start, n, out) {
    const { rev, cos, sin, win } = fftTables(n);
    const re = new Float64Array(n), im = new Float64Array(n);
    for (let i = 0; i < n; i++) re[rev[i]] = (x[start + i] || 0) * win[i];
    for (let size = 2; size <= n; size <<= 1) {
      const half = size >> 1, step = n / size;
      for (let i = 0; i < n; i += size) {
        for (let j = 0, k = 0; j < half; j++, k += step) {
          const a = i + j, b = a + half;
          const tr = re[b] * cos[k] - im[b] * sin[k], ti = re[b] * sin[k] + im[b] * cos[k];
          re[b] = re[a] - tr; im[b] = im[a] - ti; re[a] += tr; im[a] += ti;
        }
      }
    }
    for (let k = 0; k <= n / 2; k++) out[k] = re[k] * re[k] + im[k] * im[k];
    return out;
  }

  // ---------------------------------------------------------------- small helpers
  const db = v => 10 * Math.log10(v + 1e-20);
  const mean = a => a.reduce((s, v) => s + v, 0) / Math.max(1, a.length);
  const pct = (a, p) => { const s = Float64Array.from(a).sort(); return s.length ? s[Math.min(s.length - 1, Math.floor(p / 100 * s.length))] : NaN; };
  const r1 = v => Math.round(v * 10) / 10, r2 = v => Math.round(v * 100) / 100, r3 = v => Math.round(v * 1000) / 1000;
  function biquad(x, b, a) {
    const y = new Float64Array(x.length);
    let x1 = 0, x2 = 0, y1 = 0, y2 = 0;
    for (let i = 0; i < x.length; i++) {
      const v = b[0] * x[i] + b[1] * x1 + b[2] * x2 - a[1] * y1 - a[2] * y2;
      x2 = x1; x1 = x[i]; y2 = y1; y1 = v; y[i] = v;
    }
    return y;
  }
  // BS.1770 K-weighting coefficients for any sample rate (pre-filter shelf + RLB high-pass).
  function kWeight(x, sr) {
    let f0 = 1681.974450955533, G = 3.999843853973347, Q = 0.7071752369554196;
    let K = Math.tan(Math.PI * f0 / sr), Vh = Math.pow(10, G / 20), Vb = Math.pow(Vh, 0.4996667741545416);
    let a0 = 1 + K / Q + K * K;
    const sb = [(Vh + Vb * K / Q + K * K) / a0, 2 * (K * K - Vh) / a0, (Vh - Vb * K / Q + K * K) / a0];
    const sa = [1, 2 * (K * K - 1) / a0, (1 - K / Q + K * K) / a0];
    f0 = 38.13547087602444; Q = 0.5003270373238773; K = Math.tan(Math.PI * f0 / sr);
    const hb = [1, -2, 1], ha = [1, 2 * (K * K - 1) / (1 + K / Q + K * K), (1 - K / Q + K * K) / (1 + K / Q + K * K)];
    return biquad(biquad(x, sb, sa), hb, ha);
  }

  // ---------------------------------------------------------------- loudness
  function loudness(L, R, sr) {
    const kl = kWeight(L, sr), kr = kWeight(R, sr);
    const blockMs = (len, hop) => {
      const out = [];
      for (let s = 0; s + len <= kl.length; s += hop) {
        let e = 0;
        for (let i = s; i < s + len; i++) e += kl[i] * kl[i] + kr[i] * kr[i];
        out.push(e / len);
      }
      return out;
    };
    const lufs = e => -0.691 + 10 * Math.log10(e + 1e-20);
    const m = blockMs(Math.round(0.4 * sr), Math.round(0.1 * sr));
    const abs = m.filter(e => lufs(e) > -70);
    const rel = lufs(mean(abs)) - 10;
    const integrated = lufs(mean(abs.filter(e => lufs(e) > rel)));
    const st = blockMs(3 * sr, Math.round(sr)).map(lufs).filter(v => v > -70);
    const stGated = st.filter(v => v > integrated - 20);
    let peak = 0;
    for (let i = 0; i < L.length; i++) peak = Math.max(peak, Math.abs(L[i]), Math.abs(R[i]));
    const peakDb = 20 * Math.log10(peak + 1e-20);
    return {
      integrated_lufs: r1(integrated),
      short_term_range_lu: r1(pct(stGated, 95) - pct(stGated, 10)),
      short_term_max_lufs: r1(Math.max(...st)),
      momentary_max_lu_over_integrated: r1(Math.max(...m.map(lufs)) - integrated),
      sample_peak_dbfs: r1(peakDb),
      peak_to_loudness_db: r1(peakDb - integrated),
      note: "YouTube may turn videos down for loudness normalisation; peak-to-loudness and ranges don't depend on that.",
    };
  }

  // ---------------------------------------------------------------- spectrum: bands, centroid, chroma, stereo
  const BANDS = [["sub", 20, 60], ["low", 60, 250], ["mid", 250, 2000], ["presence", 2000, 6000], ["air", 6000, 16000]];
  const PROFILE_MAJ = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
  const PROFILE_MIN = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
  const NAMES = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
  function corr(a, b) {
    const ma = mean(a), mb = mean(b);
    let n = 0, da = 0, dbb = 0;
    for (let i = 0; i < a.length; i++) { n += (a[i] - ma) * (b[i] - mb); da += (a[i] - ma) ** 2; dbb += (b[i] - mb) ** 2; }
    return n / Math.sqrt(da * dbb + 1e-20);
  }
  function spectrum(L, R, mono, sr) {
    const N = scaleN(8192, sr), HOP = N / 4, freqs = new Float64Array(N / 2 + 1);
    for (let k = 0; k <= N / 2; k++) freqs[k] = k * sr / N;
    const bandOf = new Int8Array(N / 2 + 1).fill(-1);
    BANDS.forEach(([, lo, hi], b) => { for (let k = 0; k <= N / 2; k++) if (freqs[k] >= lo && freqs[k] < hi) bandOf[k] = b; });
    const pc = new Int8Array(N / 2 + 1).fill(-1);
    for (let k = 1; k <= N / 2; k++) if (freqs[k] >= 27 && freqs[k] <= 2000) pc[k] = ((Math.round(12 * Math.log2(freqs[k] / 440)) + 69) % 12 + 12) % 12;
    const shares = BANDS.map(() => 0), cents = [], chroma = new Float64Array(12), bassChroma = new Float64Array(12);
    const pM = new Float64Array(N / 2 + 1), pS = new Float64Array(N / 2 + 1);
    const mid = new Float64Array(L.length), side = new Float64Array(L.length);
    for (let i = 0; i < L.length; i++) { mid[i] = (L[i] + R[i]) / 2; side[i] = (L[i] - R[i]) / 2; }
    const midE = BANDS.map(() => 0), sideE = BANDS.map(() => 0);
    let frames = 0;
    for (let s = 0; s + N <= mono.length; s += HOP) {
      power(mid, s, N, pM);
      let tot = 0, wsum = 0;
      const b = BANDS.map(() => 0);
      for (let k = 1; k <= N / 2; k++) {
        if (bandOf[k] >= 0) b[bandOf[k]] += pM[k];
        tot += pM[k]; wsum += freqs[k] * pM[k];
        if (pc[k] >= 0) { chroma[pc[k]] += pM[k]; if (freqs[k] < 250) bassChroma[pc[k]] += pM[k]; }
      }
      const bt = b.reduce((x, y) => x + y, 0);
      if (bt <= 1e-12) continue;
      b.forEach((v, i) => { shares[i] += v / bt; midE[i] += v; });
      cents.push(wsum / tot);
      if (frames % 4 === 0) {  // stereo: every 4th frame is plenty
        power(side, s, N, pS);
        for (let k = 1; k <= N / 2; k++) if (bandOf[k] >= 0) sideE[bandOf[k]] += pS[k] * 4;
      }
      frames++;
    }
    const keyScores = [];
    for (let t = 0; t < 12; t++) {
      const rot = Array.from({ length: 12 }, (_, i) => chroma[(i + t) % 12]);
      keyScores.push({ key: NAMES[t] + " major", r: corr(rot, PROFILE_MAJ) }, { key: NAMES[t] + " minor", r: corr(rot, PROFILE_MIN) });
    }
    keyScores.sort((a, b) => b.r - a.r);
    const chromaSum = chroma.reduce((a, b) => a + b, 0), bassSum = bassChroma.reduce((a, b) => a + b, 0);
    return {
      bands_percent: Object.fromEntries(BANDS.map(([n], i) => [n, r1(shares[i] / frames * 100)])),
      centroid_hz: Math.round(pct(cents, 50)),
      key: keyScores.slice(0, 3).map(k => ({ key: k.key, r: r2(k.r) })),
      pitch_classes: Object.fromEntries(NAMES.map((n, i) => [n, r3(chroma[i] / chromaSum)])),
      bass_pitch_classes: Object.fromEntries(NAMES.map((n, i) => [n, r3(bassChroma[i] / bassSum)])),
      stereo_side_to_mid_db: Object.fromEntries(BANDS.map(([n], i) => [n, r1(db(sideE[i]) - db(midE[i]))])),
      stereo_correlation: r2(corr(L.subarray(0, Math.min(L.length, 30 * sr * 4)), R.subarray(0, Math.min(R.length, 30 * sr * 4)))),
    };
  }

  // ---------------------------------------------------------------- onsets, tempo, grid, drums, energy
  // FFT sizes are given for 48 kHz and doubled at 96 kHz, so bins keep the same width in Hz.
  const scaleN = (n, sr) => n * Math.pow(2, Math.max(0, Math.round(Math.log2(sr / 48000))));
  const DRUM_BANDS = { all: [30, 16000], kick: [30, 150], snare: [1500, 5000], hat: [7000, 16000] };
  function onsets(mono, sr) {
    // Spectral flux per band: mean rise in log power across the band's bins, about every 5 ms.
    const N = scaleN(1024, sr), HOP = N / 4, half = N / 2, fps = sr / HOP;
    const idx = Object.fromEntries(Object.entries(DRUM_BANDS).map(([k, [lo, hi]]) =>
      [k, [Math.max(1, Math.ceil(lo * N / sr)), Math.floor(hi * N / sr)]]));
    // Reference power: the mean bin power over 200 frames spread through the song.
    let cur = new Float64Array(half + 1), ref = 0, nref = 0;
    for (let f = 0; f < 200; f++) {
      const s = Math.floor((mono.length - N) * (f + 0.5) / 200);
      if (s < 0) break;
      power(mono, s, N, cur);
      for (let k = 1; k <= half; k++) ref += cur[k];
      nref += half;
    }
    ref = ref / Math.max(1, nref) * 1e-2 + 1e-20;
    const flux = Object.fromEntries(Object.keys(DRUM_BANDS).map(k => [k, []]));
    const env = Object.fromEntries(Object.keys(DRUM_BANDS).map(k => [k, []]));
    let lp = new Float64Array(half + 1), lc = new Float64Array(half + 1);
    for (let s = 0; s + N <= mono.length; s += HOP) {
      power(mono, s, N, cur);
      for (let k = 0; k <= half; k++) lc[k] = Math.log1p(cur[k] / ref);
      for (const [k, [a, b]] of Object.entries(idx)) {
        let f = 0, e = 0;
        for (let i = a; i <= b; i++) { const d = lc[i] - lp[i]; if (d > 0) f += d; e += cur[i]; }
        flux[k].push(f / (b - a + 1)); env[k].push(e);
      }
      [lp, lc] = [lc, lp];
    }
    return { fps, flux, env };
  }
  function novelty(f, fps) {
    // Flux minus its 0.5 s moving average, negative parts dropped.
    const w = Math.max(1, Math.round(0.25 * fps)), out = new Float64Array(f.length);
    const pre = new Float64Array(f.length + 1);
    for (let i = 0; i < f.length; i++) pre[i + 1] = pre[i] + f[i];
    for (let i = 0; i < f.length; i++) {
      const a = Math.max(0, i - w), b = Math.min(f.length, i + w + 1);
      out[i] = Math.max(0, f[i] - (pre[b] - pre[a]) / (b - a));
    }
    return out;
  }
  function acAt(x, lag) {
    const li = Math.floor(lag), fr = lag - li;
    let acc = 0;
    for (let i = 0; i + li + 1 < x.length; i++) acc += x[i] * ((1 - fr) * x[i + li] + fr * x[i + li + 1]);
    return acc / (x.length - lag);
  }
  function beatFourier(o, fps, bpm, a = 0, b = o.length) {
    // Strength and phase of the onset curve at the beat rate.
    const w = 2 * Math.PI * bpm / 60 / fps;
    let re = 0, im = 0, tot = 0;
    for (let i = a; i < b; i++) { re += o[i] * Math.cos(w * i); im += o[i] * Math.sin(w * i); tot += o[i]; }
    return { mag: Math.hypot(re, im) / (tot + 1e-20), phase: Math.atan2(im, re) };
  }
  function tempo(on) {
    // Autocorrelation of the onset curve, scored at 1, 2 and 4 beats and half a beat, with a mild
    // preference for tempos near 115 BPM. The winner is refined to 0.01 BPM.
    const fps = on.fps;
    const o = novelty(on.flux.all, fps);
    const cands = [];
    for (let bpm = 55; bpm <= 210; bpm += 0.5) {
      const lag = 60 / bpm * fps;
      const s = acAt(o, lag) + 0.5 * acAt(o, 2 * lag) + 0.25 * acAt(o, 4 * lag) + 0.25 * acAt(o, lag / 2);
      const prior = Math.exp(-0.5 * Math.pow(Math.log2(bpm / 115) / 0.9, 2));
      cands.push({ bpm, s: s * prior });
    }
    cands.sort((p, q) => q.s - p.s);
    const picked = [];
    for (const c of cands) {
      if (picked.every(p => Math.abs(p.bpm - c.bpm) / p.bpm > 0.03)) picked.push(c);
      if (picked.length === 4) break;
    }
    let best = picked[0].bpm, bestMag = -1;
    for (let bpm = picked[0].bpm - 1.5; bpm <= picked[0].bpm + 1.5; bpm += 0.01) {
      const m = beatFourier(o, fps, bpm).mag;
      if (m > bestMag) { bestMag = m; best = bpm; }
    }
    const top = picked[0].s;
    // Clear only if no other tempo, apart from half or double, scores close to the winner. Tracks
    // without a steady pulse (rubato orchestra, brushed bossa nova, swung lo-fi) score almost flat
    // and the winner is then just near the 115 BPM preference. 0.88 separates the 15 pilot tracks
    // checked against published BPMs (wrong ones: 0.89-0.99, right ones: 0.41-0.82) plus our three
    // renders (up to 0.87). The margin is thin; "unclear" is the safe side.
    const harmonic = p => [0.5, 2].some(k => Math.abs(p.bpm / picked[0].bpm / k - 1) < 0.03);
    const rival = Math.max(0, ...picked.slice(1).filter(p => !harmonic(p)).map(p => p.s / top));
    return { bpm: r2(best), clear: rival < 0.88, rival_score: r2(rival), candidates: picked.map(p => ({ bpm: p.bpm, score: r2(p.s / top) })), o };
  }
  function grid(on, bpm, o, durS) {
    // Beat grid that follows slow tempo drift: the beat phase is measured in 4-bar windows every
    // bar, unwrapped and smoothed. Steps are four per beat, so swing doesn't pull the grid.
    const fps = on.fps, beat = 60 / bpm, step = beat / 4;
    const nBeats = Math.floor(durS / beat);
    const win = Math.round(16 * beat * fps), hop = Math.round(4 * beat * fps);
    const centres = [], phases = [], weights = [];
    for (let c = 0; c < o.length; c += hop) {
      const a = Math.max(0, Math.floor(c - win / 2)), b = Math.min(o.length, Math.floor(c + win / 2));
      if (b - a < win / 4) continue;
      const f = beatFourier(o, fps, bpm, a, b);
      centres.push(c / fps); phases.push(f.phase); weights.push(f.mag);
    }
    // Each window's phase is taken against the whole song's phase. Windows with an unclear beat
    // (below half the median strength) keep the previous window's value. Then unwrap, so slow
    // drift in live playing is followed without jumping a whole beat.
    const whole = beatFourier(o, fps, bpm);
    const medW = pct(weights, 50);
    const dev = [];
    for (let i = 0; i < phases.length; i++) {
      let d = phases[i] - whole.phase;
      d = Math.atan2(Math.sin(d), Math.cos(d));
      if (weights[i] < 0.5 * medW) d = dev.length ? dev[dev.length - 1] : 0;
      if (dev.length) { const p = dev[dev.length - 1]; while (d - p > Math.PI) d -= 2 * Math.PI; while (d - p < -Math.PI) d += 2 * Math.PI; }
      dev.push(d);
    }
    const offs = dev.map(d => (whole.phase + d) / (2 * Math.PI) * beat);
    const sm = offs.map((_, i) => {
      let s = 0, w = 0;
      for (let j = Math.max(0, i - 1); j <= Math.min(offs.length - 1, i + 1); j++) { s += offs[j] * weights[j]; w += weights[j]; }
      return w ? s / w : offs[i];
    });
    const offAt = t => {
      if (!centres.length) return 0;
      if (t <= centres[0]) return sm[0];
      for (let i = 1; i < centres.length; i++) if (t <= centres[i]) {
        const u = (t - centres[i - 1]) / (centres[i] - centres[i - 1]);
        return sm[i - 1] * (1 - u) + sm[i] * u;
      }
      return sm[sm.length - 1];
    };
    const beatT = [];
    for (let n = -2; n <= nBeats + 2; n++) {
      const t = n * beat + offAt(n * beat);
      if (t >= 0 && t < durS && (!beatT.length || t - beatT[beatT.length - 1] > 0.5 * beat)) beatT.push(t);
    }
    const stepT = [];
    for (let i = 0; i + 1 < beatT.length; i++) for (let k = 0; k < 4; k++) stepT.push(beatT[i] + (beatT[i + 1] - beatT[i]) * k / 4);
    // Band strength at a step: the flux peak within [lo, hi] steps of it, and where the peak sits.
    const strengthAt = (f, i, lo = -0.3, hi = 0.3) => {
      const d = i + 1 < stepT.length ? stepT[i + 1] - stepT[i] : step;
      const a = Math.max(0, Math.floor((stepT[i] + lo * d) * fps)), b = Math.min(f.length - 1, Math.ceil((stepT[i] + hi * d) * fps));
      let m = 0, at = a;
      for (let j = a; j <= b; j++) if (f[j] > m) { m = f[j]; at = j; }
      return { m, dt: (at / fps - stepT[i]) / d };
    };
    const S = {};
    for (const k of ["kick", "snare", "hat", "all"]) {
      const raw = stepT.map((_, i) => strengthAt(on.flux[k], i).m);
      const ref = pct(raw, 95) || 1;
      S[k] = raw.map(v => v / ref);   // scaled so bands compare
    }
    // Downbeat: the beat (of four) where the kick is strong and the snare weak, with kick or snare
    // on the bar's middle.
    let bestOff = 0, bestScore = -Infinity;
    for (let off = 0; off < 16; off += 4) {
      let sc = 0;
      for (let i = off; i + 16 <= stepT.length; i += 16) sc += S.kick[i] - S.snare[i] + 0.3 * (S.kick[i + 8] + S.snare[i + 8]);
      if (sc > bestScore) { bestScore = sc; bestOff = off; }
    }
    const barStart = [];
    for (let i = bestOff; i < stepT.length; i += 16) barStart.push(stepT[i]);
    const bars = Math.max(0, barStart.length - 1);
    // Per bar, each step's strength is placed between the bar's median (0) and its peak (1), over
    // the bars where the band plays. A hit is a step above 0.4.
    const drums = {};
    for (const k of ["kick", "snare", "hat"]) {
      const barMax = [], barMed = [];
      for (let b = 0; b < bars; b++) {
        const v = [];
        for (let s = 0; s < 16; s++) v.push(S[k][bestOff + b * 16 + s] || 0);
        barMax.push(Math.max(...v)); barMed.push(pct(v, 50));
      }
      const gate = 0.35 * pct(barMax, 90);
      const used = [];
      for (let b = 0; b < bars; b++) if (barMax[b] > gate && barMax[b] > 1.5 * barMed[b]) used.push(b);
      const prof = len => {
        const st = new Float64Array(len), hit = new Float64Array(len), cnt = new Float64Array(len);
        for (const b of used) for (let s = 0; s < 16; s++) {
          const pos = (b % (len / 16)) * 16 + s;
          const v = Math.max(0, ((S[k][bestOff + b * 16 + s] || 0) - barMed[b]) / (barMax[b] - barMed[b]));
          st[pos] += v; hit[pos] += v > 0.4 ? 1 : 0; cnt[pos] += 1;
        }
        return {
          strength: Array.from(st, (v, i) => r2(v / Math.max(1, cnt[i]))),
          hit_odds: Array.from(hit, (v, i) => r2(v / Math.max(1, cnt[i]))),
        };
      };
      const p16 = prof(16), p32 = prof(32);
      drums[k] = {
        bars_playing: used.length,
        as_grid_16: p16.hit_odds.map(v => v >= 0.6 ? "x" : v >= 0.3 ? "g" : ".").join(""),
        hit_odds_16: p16.hit_odds, strength_16: p16.strength, hit_odds_32: p32.hit_odds, strength_32: p32.strength,
      };
    }
    drums.note = "Per bar, each step's onset strength is placed between the bar's median (0) and its peak (1); " +
      "hit_odds = share of bars above 0.4. as_grid_16: x = 0.6 or more, g = 0.3 to 0.6. Measured on the whole mix, " +
      "so other parts in a band add hits and quiet hits under loud ones in the same band can be missed.";
    const sn = drums.snare.strength_16;
    const feel = sn[8] > 1.25 * Math.max(sn[4], sn[12]) ? "half-time (snare on beat 3)"
      : Math.min(sn[4], sn[12]) > 1.1 * sn[8] ? "backbeat on 2 and 4" : "no clear backbeat";
    // Swing: how late the off-16ths and off-8ths peak, against the on-beat ones. Only off-beats with
    // a real onset count: a peak inside the window, at least 0.35 of the neighbouring on-beats.
    const late = { even16: [], odd16: [], even8: [], odd8: [] };
    const take = (i, hi, list) => {
      const r = strengthAt(on.flux.hat, i, -0.2, hi), ref = strengthAt(on.flux.hat, i - 1).m + strengthAt(on.flux.hat, i + 1).m;
      if (r.dt < hi - 0.05 && r.dt > -0.15 && r.m > 0.35 * ref / 2) list.push(r.dt);
    };
    for (let i = bestOff + 1; i < stepT.length - 2; i++) {
      const pos = (i - bestOff) % 4;
      if (pos === 0) { const r = strengthAt(on.flux.hat, i, -0.2, 0.2); late.even16.push(r.dt); late.even8.push(r.dt); }
      else if (pos === 1 || pos === 3) take(i, 0.55, late.odd16);
      else take(i, 0.9, late.odd8);
    }
    const med = a => pct(a, 50);
    // Real swing puts the off-beats in a tight spot; scattered off-beat onsets (synths, rolls,
    // fills) give a wide spread, so a spread over 0.15 steps reads as "can't tell".
    const spread = a => pct(a, 75) - pct(a, 25);
    const sw = (odd, even, full) => (odd.length >= Math.max(8, bars * 0.5) && spread(odd) <= 0.15)
      ? r2(Math.max(0, (med(odd) - med(even)) / full)) : null;
    const swing = {
      sixteenths: sw(late.odd16, late.even16, 1 / 3),
      eighths: sw(late.odd8, late.even8, 2 / 3),
      off_16ths_used: late.odd16.length, off_16ths_spread: r2(spread(late.odd16)),
      off_8ths_used: late.odd8.length, off_8ths_spread: r2(spread(late.odd8)),
      note: "From the hat band (7-16 kHz). 0 = straight, 1 = full triplet swing; null = too few off-beat hits, " +
        "or they are too scattered to tell. Spread is the off-beats' interquartile range in steps.",
    };
    const meanBpm = beatT.length > 8 ? r2(60 / ((beatT[beatT.length - 1] - beatT[0]) / (beatT.length - 1))) : bpm;
    return { step, barStart, bars, drums, feel, swing, mean_bpm_from_beats: meanBpm };
  }
  function perBar(on, g) {
    // Energy per bar (dB, relative to the loudest bar) and the low-band share per bar.
    const fps = on.fps, out = [], low = [];
    for (let b = 0; b < g.bars; b++) {
      const a = Math.round(g.barStart[b] * fps), z = Math.round(g.barStart[b + 1] * fps);
      let e = 0, k = 0;
      for (let i = a; i < z && i < on.env.all.length; i++) { e += on.env.all[i]; k += on.env.kick[i]; }
      out.push(db(e / Math.max(1, z - a))); low.push(k / (e + 1e-20));
    }
    const top = Math.max(...out);
    return { energy_db: out.map(v => Math.round(v - top)), low_share: low.map(r2) };
  }
  function sections(energy) {
    // Boundaries where the 4-bar average changes by 3 dB or more; drops where it rises by 6 dB or more.
    const avg = i => mean(energy.slice(Math.max(0, i), Math.max(0, i) + 4));
    const out = [], drops = [];
    for (let i = 4; i < energy.length - 1; i++) {
      const d = avg(i) - avg(i - 4);
      if (Math.abs(d) >= 3 && (!out.length || i - out[out.length - 1].bar >= 4)) out.push({ bar: i, change_db: r1(d) });
      if (d >= 6 && (!drops.length || i - drops[drops.length - 1] >= 8)) drops.push(i);
    }
    return { boundaries: out, drop_bars: drops };
  }

  // ---------------------------------------------------------------- how the bass and mid sounds move in the loudest bars
  function movement(mono, sr, g, energy, bpm) {
    const N = scaleN(4096, sr), HOP = N / 8, fps = sr / HOP;
    const loud = energy.map((e, i) => [e, i]).filter(([e]) => e >= -3).map(([, i]) => i);
    if (!loud.length) return null;
    const bandStats = {};
    for (const [name, lo, hi] of [["bass", 40, 250], ["growl", 250, 3000]]) {
      const a = Math.ceil(lo * N / sr), z = Math.floor(hi * N / sr);
      const cent = [], lev = [], change = [];
      let prev = null, cur = new Float64Array(N / 2 + 1), flat = [];
      const segs = [];
      for (const bar of loud) {
        const s0 = Math.round(g.barStart[bar] * sr), s1 = Math.round(g.barStart[bar + 1] * sr);
        const seg = [];
        prev = null;
        for (let s = s0; s + N <= s1 && s + N <= mono.length; s += HOP) {
          power(mono, s, N, cur);
          let e = 0, w = 0, lg = 0, nb = 0, dot = 0, n1 = 0, n2 = 0;
          for (let k = a; k <= z; k++) { e += cur[k]; w += k * sr / N * cur[k]; lg += Math.log(cur[k] + 1e-20); nb++; }
          if (prev) for (let k = a; k <= z; k++) { dot += Math.sqrt(cur[k] * prev[k]); n1 += cur[k]; n2 += prev[k]; }
          const c = w / (e + 1e-20);
          seg.push(c); cent.push(c); lev.push(db(e));
          flat.push(Math.exp(lg / nb) / (e / nb + 1e-20));
          if (prev) change.push(1 - dot / Math.sqrt(n1 * n2 + 1e-20));
          prev = Float64Array.from(cur);
        }
        segs.push(seg);
      }
      // Modulation spectrum of the centroid path inside each loud bar, averaged.
      const rates = [0.5, 0.75, 1, 1.5, 2, 3, 4, 6, 8];   // cycles per beat
      const rateNames = ["1/2", "1/2T", "1/4", "1/4T", "1/8", "1/8T", "1/16", "1/16T", "1/32"];
      const strength = rates.map(() => 0);
      for (const seg of segs) {
        if (seg.length < 32) continue;
        const m = mean(seg), x = seg.map(v => v - m);
        rates.forEach((r, ri) => {
          const f = r * bpm / 60 / fps;   // cycles per frame
          let re = 0, im = 0;
          for (let i = 0; i < x.length; i++) { re += x[i] * Math.cos(2 * Math.PI * f * i); im += x[i] * Math.sin(2 * Math.PI * f * i); }
          strength[ri] += Math.sqrt(re * re + im * im) / x.length;
        });
      }
      const tot = strength.reduce((s, v) => s + v, 0) || 1;
      const ranked = rates.map((r, i) => ({ rate: rateNames[i], share: r2(strength[i] / tot) })).sort((p, q) => q.share - p.share);
      bandStats[name] = {
        centroid_hz: { p10: Math.round(pct(cent, 10)), p50: Math.round(pct(cent, 50)), p90: Math.round(pct(cent, 90)) },
        timbre_change: r3(mean(change)),          // 0 = the spectrum shape holds still, 1 = changes completely frame to frame
        flatness: r3(mean(flat)),                 // 0 = clean tones, 1 = noise
        brightness_level_corr: r2(corr(cent, lev)),  // near 1 = brighter only when louder (plain filter sweep)
        modulation_rates: ranked.slice(0, 4),
      };
    }
    return { loud_bars: loud.length, ...bandStats };
  }

  // ---------------------------------------------------------------- analyse a recording
  function analyse(L, R, sr, meta) {
    const mono = new Float64Array(L.length);
    for (let i = 0; i < L.length; i++) mono[i] = (L[i] + R[i]) / 2;
    const durS = mono.length / sr;
    const out = { ...meta, seconds: r1(durS), sample_rate: sr, measure_version: 4 };
    out.loudness = loudness(L, R, sr);
    Object.assign(out, spectrum(L, R, mono, sr));
    const on = onsets(mono, sr);
    const tp = tempo(on);
    out.tempo = { bpm: tp.bpm, clear: tp.clear, rival_score: tp.rival_score, candidates: tp.candidates };
    const g = grid(on, tp.bpm, tp.o, durS);
    out.grid = { bars: g.bars, first_bar_s: r2(g.barStart[0] || 0), mean_bpm_from_beats: g.mean_bpm_from_beats, feel: g.feel };
    out.drums = g.drums;
    out.swing = g.swing;
    const pb = perBar(on, g);
    out.energy_per_bar_db = pb.energy_db;
    out.low_share_per_bar = pb.low_share;
    out.sections = sections(pb.energy_db);
    out.movement_in_loud_bars = movement(mono, sr, g, pb.energy_db, tp.bpm);
    return out;
  }
  M.analyse = analyse;

  // ---------------------------------------------------------------- record from the page's video
  // MediaRecorder on the video's own audio track records in real time with no lost audio. An
  // earlier ScriptProcessor recorder lost 0.3-1.4 % of its blocks, which read tempos fast.
  // Opus at 510 kbps reads the same loudness as PCM within 0.01 dB and needs about 20 MB for
  // 5 minutes (PCM came out as 8 channels at 3 MB/s). Decoding resamples to 48 kHz.
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const player = () => document.querySelector("#movie_player");
  const adShowing = () => !!player()?.classList.contains("ad-showing");
  const contentTime = video => player()?.getCurrentTime ? player().getCurrentTime() : video.currentTime;
  // Silence the tab for the person watching: the video's sound goes into a Web Audio graph that ends
  // at zero gain. captureStream still gets the full signal, so the recording is unaffected. A video
  // can be attached to only one graph, so this fails harmlessly if the page already did it.
  async function quiet(video) {
    if (M.quiet) return M.quiet.ctx.resume();
    const ctx = new AudioContext(), src = ctx.createMediaElementSource(video), gain = ctx.createGain();
    gain.gain.value = 0;
    src.connect(gain); gain.connect(ctx.destination);
    M.quiet = { ctx, src, gain };
    return ctx.resume();
  }
  M.start = async (name, opts = {}) => {
    const maxS = opts.maxSeconds || 300;
    const video = document.querySelector("video");
    await quiet(video).catch(() => {});
    M.status = "waiting for ads";
    video.muted = false;
    if (video.paused) await video.play().catch(() => {});
    for (let i = 0; i < 240 && adShowing(); i++) {
      document.querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button-modern")?.click();
      await sleep(1000);
    }
    const title = document.querySelector("h1.ytd-watch-metadata, h1.title")?.textContent.trim() || document.title;
    const channel = document.querySelector("ytd-watch-metadata ytd-channel-name a, #owner #channel-name a")?.textContent.trim() || "";
    const meta = { name, title, channel, url: location.href.split("&")[0], measured: new Date().toISOString() };
    video.volume = 1;
    video.currentTime = 0;
    await video.play().catch(() => {});
    for (let i = 0; i < 40 && (video.seeking || video.readyState < 3); i++) await sleep(250);

    const track = video.captureStream().getAudioTracks()[0];
    if (!track) { M.status = `failed ${name}: the video has no audio track`; return M.status; }
    const chunks = [], rec = new MediaRecorder(new MediaStream([track]),
      { mimeType: "audio/webm;codecs=opus", audioBitsPerSecond: 510000 });
    rec.ondataavailable = e => { if (e.data.size) chunks.push(e.data); };
    const stopped = new Promise(ok => rec.onstop = ok);
    // Record only while the song plays. A buffering or background tab can stop the video clock
    // without pausing the video; the clock check pauses the recorder for those stretches too.
    let recordedVideoS = 0, lastT = contentTime(video), pauses = 0;
    const playing = () => !video.paused && !video.seeking && video.readyState >= 3 && !adShowing();
    rec.start(1000);
    const stopAt = Math.min(maxS, (video.duration || maxS) - 0.5);
    while (true) {
      await sleep(100);
      if (video.volume !== 1) video.volume = 1;
      if (video.paused && !video.ended && !adShowing()) video.play().catch(() => {});
      const t = contentTime(video), moved = t > lastT && t - lastT < 1;
      if (playing() && moved) {
        // Count only stretches the recorder was running for from start to end.
        if (rec.state === "recording") recordedVideoS += t - lastT; else rec.resume();
      } else if (rec.state === "recording" && !moved) {
        rec.pause(); pauses++;
      }
      lastT = t;
      M.status = `recording ${name}: ${t.toFixed(0)} / ${stopAt.toFixed(0)} s`;
      if (t >= stopAt || video.ended) break;
    }
    rec.stop(); await stopped;
    video.pause();
    M.status = `measuring ${name}`;
    try {
      const blob = new Blob(chunks, { type: "audio/webm" });
      chunks.length = 0;
      const buf = await new OfflineAudioContext(2, 48000, 48000).decodeAudioData(await blob.arrayBuffer());
      // Recorded time against video time: 1.0 means no audio was lost or added.
      meta.clock_ratio = Math.round(buf.duration / Math.max(1e-3, recordedVideoS) * 10000) / 10000;
      meta.recorder_pauses = pauses;
      M.results[name] = analyse(buf.getChannelData(0), buf.getChannelData(Math.min(1, buf.numberOfChannels - 1)), buf.sampleRate, meta);
      M.status = `done ${name}`;
    } catch (err) {
      M.status = `failed ${name}: ${err && err.stack || err}`;
    }
    return M.status;
  };
  M.next = async (videoId, name, opts = {}) => {
    const player = document.querySelector("#movie_player");
    M.status = `loading ${videoId}`;
    player.loadVideoById(videoId);
    for (let i = 0; i < 60; i++) { await sleep(500); if (player.getVideoData && player.getVideoData().video_id === videoId) break; }
    await sleep(1500);
    return M.start(name, opts);
  };
  M.queue = async list => {
    M.log = [];
    for (const [id, name] of list) M.log.push(await M.next(id, name, { maxSeconds: 300 }));
    M.status = "queue finished";
  };
  return "loaded";
})();
