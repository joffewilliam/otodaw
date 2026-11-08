// The eq's graph in the effect's pop-up (docs/editor.md, "The eq graph"): the response curve from
// 20 Hz to 20 kHz on a log axis, a handle per band, and the selected band's type, slope, on switch
// and remove button. A drag is one command line when it ends (one undo step); while automation
// record is on and the song plays, a dragged handle writes its lanes instead. The logic is in
// eq_model.ts.
import { invoke } from "@tauri-apps/api/core";
import { showError } from "../shell";
import { alpha, C } from "../theme";
import { touch } from "./autorec";
import { fxLane } from "./autorec_model";
import {
  BANDS, F_HI, F_LO, G_HI, G_LO, GRID_DB, GRID_HZ, MODES, MODE_LABEL, SLOPES, analyserFloor, analyserPlace, bandKey, bandText, bandsOf,
  curvePoints, dragTo, eqLine, freeBand, handle, hasGain, hasQ, hit, isCut, newBand, view, wheelQ, xOf, yOf,
  type Mode,
} from "./eq_model";
import { spectrumPoints, type EffectParam } from "./knobs_model";

const W = 400;
const H = 180;

type Edit = (lines: string[]) => Promise<boolean>;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

/** The eq at `place` on `track`: its graph and its band controls. `state.band` is the selected band
 *  (kept when the panel is made again after a change); `again` makes the panel again from the song. */
export function eqPanel(track: string, place: number, params: EffectParam[], edit: Edit, state: { band?: number }, again: () => void): HTMLElement {
  const box = el("div", "eq-box");
  let bands = bandsOf(params);
  if (state.band == null || !bands[state.band - 1]?.used) state.band = bands.find((b) => b.used)?.n;
  const v = view(W, H);
  const dpr = window.devicePixelRatio || 1;
  const canvas = el("canvas", "eq-graph");
  canvas.width = W * dpr;
  canvas.height = H * dpr;
  canvas.style.width = `${W}px`;
  canvas.style.height = `${H}px`;
  canvas.tabIndex = 0;
  const bar = el("div", "eq-bar");
  const readout = el("div", "eq-text");
  box.append(canvas, bar, readout);

  // the analyser's bands behind the curve, when the track has a spectrum effect
  let spec: number[] | null = null;
  let floor = -90;

  const draw = () => {
    const g = canvas.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.fillStyle = C.page;
    g.fillRect(0, 0, W, H);
    g.lineWidth = 1;
    g.font = "9px sans-serif";
    g.fillStyle = C.fg4;
    g.strokeStyle = C.line;
    for (const db of GRID_DB) {
      const y = Math.round(yOf(db, v)) + 0.5;
      g.beginPath();
      g.moveTo(0, y);
      g.lineTo(W, y);
      g.stroke();
      g.fillText(db > 0 ? `+${db}` : String(db), 2, y - 2);
    }
    for (const f of GRID_HZ) {
      const x = Math.round(xOf(f, v)) + 0.5;
      g.beginPath();
      g.moveTo(x, 0);
      g.lineTo(x, H);
      g.stroke();
      g.fillText(f >= 1000 ? `${f / 1000}k` : String(f), x + 2, H - 3);
    }
    if (spec) {
      const pts = spectrumPoints(spec, floor, W, H);
      g.beginPath();
      g.moveTo(0, H);
      for (const [x, y] of pts) g.lineTo(x, y);
      g.lineTo(W, H);
      g.closePath();
      g.fillStyle = alpha(C.fg4, 0.35);
      g.fill();
    }
    // the curve, filled to the 0 dB line
    const pts = curvePoints(bands, v);
    const zero = yOf(0, v);
    g.beginPath();
    g.moveTo(pts[0][0], zero);
    for (const [x, y] of pts) g.lineTo(x, y);
    g.lineTo(pts[pts.length - 1][0], zero);
    g.closePath();
    g.fillStyle = alpha(C.accent, 0.25);
    g.fill();
    g.beginPath();
    pts.forEach(([x, y], i) => (i ? g.lineTo(x, y) : g.moveTo(x, y)));
    g.strokeStyle = C.accentHi;
    g.lineWidth = 2;
    g.stroke();
    // the handles
    g.font = "bold 9px sans-serif";
    g.textAlign = "center";
    g.textBaseline = "middle";
    for (const b of bands) {
      if (!b.used) continue;
      const [x, y] = handle(b, v);
      g.beginPath();
      g.arc(x, y, 8, 0, Math.PI * 2);
      g.fillStyle = b.on > 0 ? C.accent : C.panel;
      g.fill();
      g.lineWidth = b.n === state.band ? 2.5 : 1.5;
      g.strokeStyle = b.n === state.band ? C.hl : b.on > 0 ? C.fgMax : C.fg4;
      g.stroke();
      g.fillStyle = b.on > 0 ? C.onAccent : C.fg3;
      g.fillText(String(b.n), x, y + 0.5);
    }
    g.textAlign = "start";
    g.textBaseline = "alphabetic";
  };

  const selected = () => bands.find((b) => b.n === state.band && b.used);

  const controls = () => {
    bar.replaceChildren();
    const b = selected();
    if (!b) {
      readout.textContent = "";
      return;
    }
    const type = el("select", "kn-choice");
    for (const m of MODES) {
      const o = el("option", "", MODE_LABEL[m]);
      o.value = m;
      if (m === b.mode) o.selected = true;
      type.append(o);
    }
    type.title = "Type";
    type.addEventListener("change", () => void run([eqLine.mode(track, place, b.n, type.value as Mode)]));
    bar.append(type);
    if (isCut(b.mode)) {
      const slope = el("select", "kn-choice");
      for (const s of SLOPES.includes(b.slope) ? SLOPES : [...SLOPES, b.slope].sort((x, y) => x - y)) {
        const o = el("option", "", `${s} dB/oct`);
        o.value = String(s);
        if (s === b.slope) o.selected = true;
        slope.append(o);
      }
      slope.title = "Slope";
      slope.addEventListener("change", () => void run([eqLine.slope(track, place, b.n, Number(slope.value))]));
      bar.append(slope);
    }
    const on = el("button", "kn-window", b.on > 0 ? "On" : "Off");
    on.title = "Switch the band on or off";
    on.addEventListener("click", () => void run([eqLine.on(track, place, b.n, b.on <= 0)]));
    const del = el("button", "kn-window", "Remove");
    del.addEventListener("click", () => void run([eqLine.remove(track, place, b.n)]));
    bar.append(on, del);
    readout.textContent = bandText(b);
  };

  const run = async (lines: string[]) => {
    await edit(lines);
    again();
  };

  const redraw = () => {
    draw();
    controls();
  };

  const at = (e: PointerEvent | WheelEvent): [number, number] => {
    const r = canvas.getBoundingClientRect();
    return [((e.clientX - r.left) / r.width) * W, ((e.clientY - r.top) / r.height) * H];
  };

  canvas.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    canvas.focus();
    const [x0, y0] = at(e);
    const n = hit(bands, x0, y0, v);
    if (n == null) {
      // empty space: a click adds a band there
      const free = freeBand(bands);
      const onUp = (ev: PointerEvent) => {
        canvas.removeEventListener("pointerup", onUp);
        const [x, y] = at(ev);
        if (Math.hypot(x - x0, y - y0) > 4) return;
        if (free == null) {
          showError(`All ${BANDS} bands are in use`);
          return;
        }
        state.band = free;
        void run([eqLine.add(track, place, newBand(x0, y0, v))]);
      };
      canvas.addEventListener("pointerup", onUp);
      return;
    }
    state.band = n;
    const start = bands.find((b) => b.n === n)!;
    redraw();
    const place0 = { freq: start.freq, gain: start.gain };
    const recFreq = touch(fxLane(track, bandKey(n, "freq"), place), start.freq, F_LO, F_HI);
    const recGain = hasGain(start.mode) ? touch(fxLane(track, bandKey(n, "gain"), place), start.gain, G_LO, G_HI) : null;
    let last: { freq: number; gain?: number } | null = null;
    canvas.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      const [x, y] = at(ev);
      const d = dragTo(start, x, y, v);
      last = d;
      bands = bands.map((b) => (b.n === n ? { ...b, freq: d.freq, gain: d.gain ?? b.gain } : b));
      recFreq.move(d.freq);
      if (d.gain != null) recGain?.move(d.gain);
      redraw();
    };
    const up = () => {
      canvas.removeEventListener("pointermove", move);
      canvas.removeEventListener("pointerup", up);
      canvas.removeEventListener("pointercancel", up);
      void (async () => {
        const wrote = (await Promise.all([recFreq.release(), recGain ? recGain.release() : Promise.resolve(false)])).some(Boolean);
        if (wrote) return again();
        if (last && (last.freq !== place0.freq || (last.gain != null && last.gain !== place0.gain))) await run([eqLine.move(track, place, n, last)]);
      })();
    };
    canvas.addEventListener("pointermove", move);
    canvas.addEventListener("pointerup", up);
    canvas.addEventListener("pointercancel", up);
  });

  // the wheel sets Q of the band under the pointer, else of the selected one; one undo step when it stops
  let wheelTimer: number | undefined;
  let wheelBand = 0;
  canvas.addEventListener("wheel", (e) => {
    const [x, y] = at(e);
    const n = hit(bands, x, y, v) ?? state.band;
    const b = bands.find((q) => q.n === n && q.used);
    if (!b || !hasQ(b.mode)) return;
    e.preventDefault();
    state.band = b.n;
    if (wheelBand && wheelBand !== b.n) flushWheel();
    wheelBand = b.n;
    const q = wheelQ(b.q, e.deltaY);
    bands = bands.map((o) => (o.n === b.n ? { ...o, q } : o));
    redraw();
    window.clearTimeout(wheelTimer);
    wheelTimer = window.setTimeout(flushWheel, 300);
  }, { passive: false });
  function flushWheel() {
    window.clearTimeout(wheelTimer);
    const b = bands.find((o) => o.n === wheelBand);
    wheelBand = 0;
    if (b) void run([eqLine.q(track, place, b.n, b.q)]);
  }

  canvas.addEventListener("keydown", (e) => {
    if ((e.key === "Delete" || e.key === "Backspace") && state.band != null && selected()) {
      e.preventDefault();
      void run([eqLine.remove(track, place, state.band)]);
    }
  });

  window.addEventListener("themechange", draw);
  redraw();

  // the analyser behind the curve: read the way the spectrum effect's own display is
  void (async () => {
    try {
      const r = await invoke<{ song: { tracks: { name: string; fx?: string[] }[] } | null }>("song");
      const fx = r.song?.tracks.find((t) => t.name === track)?.fx;
      const a = analyserPlace(fx);
      if (a == null || !fx) return;
      floor = analyserFloor(fx[a - 1]);
      let last = -1;
      let busy = false;
      const timer = window.setInterval(() => void (async () => {
        if (!canvas.isConnected) {
          clearInterval(timer);
          window.removeEventListener("themechange", draw);
          return;
        }
        if (busy) return;
        busy = true;
        try {
          const s = await invoke<{ bands: number[]; count: number } | null>("spectrum", { track, fx: String(a) });
          if (s && s.count !== last) {
            last = s.count;
            spec = s.bands;
            draw();
          }
        } catch {
          // no sound engine: the graph stays without it
        } finally {
          busy = false;
        }
      })(), 50);
    } catch {
      // the song can't be read: no analyser
    }
  })();

  return box;
}
