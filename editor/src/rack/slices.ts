// The sampler's slice editor in the instrument panel (docs/editor.md, "Slice editor"): the sample's
// waveform with a line where each slice starts. Drag a line to move it, double-click to add one,
// right-click a line (or Delete on the picked one) to remove it, click a slice to hear it. Each
// change is one `slice` command through `edit`, so one undo step. The math is in slices_model.ts.
import { assetOf, onPeaks, peaksFor } from "../waveform";
import { forgetSamples, playSample } from "../pianoroll/audition";
import { waveColumns } from "../waveform_model";
import {
  GAIN_RANGE, MIN_GAP_S, PITCH_RANGE, addLine, autoLine, canAdd, clampMove, fieldValue, frameToX, isRepeatPress, lineAt, moveLine, removeLine, setLine, sliceAt,
  startsOf, valuesOf, type SliceSetting, type SliceValues,
} from "./slices_model";
import { C, alpha, ink } from "../theme";
import { commandFor } from "../shortcuts";

type Edit = (lines: string[]) => Promise<boolean>;

const W = 356, H = 96;
/** Starts shown after a change until the new peaks (with the new slices) come in. */
const shown = new Map<string, { id: string; starts: number[] }>();
/** The slice whose pitch, gain and reverse show, per sample (the panel is built again after a change). */
const selected = new Map<string, number>();

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

/** The slice editor for song sample `sample`: `edit` runs a command batch, `refresh` redraws the
 *  panel after it. Call `close` when the panel closes or redraws. */
export function sliceEditor(
  sample: string, edit: Edit, refresh: () => Promise<void>, settings: () => SliceSetting[] | undefined = () => undefined,
): { box: HTMLElement; close: () => void } {
  const box = el("div", "sl-box");
  const cv = el("canvas", "sl-wave");
  cv.tabIndex = 0;
  const dpr = window.devicePixelRatio || 1;
  cv.width = W * dpr;
  cv.height = H * dpr;
  cv.style.width = `${W}px`;
  cv.style.height = `${H}px`;
  const bar = el("div", "sl-buttons");
  const btn = (label: string, line: () => string) => {
    const b = el("button", "sl-btn", label);
    b.addEventListener("click", () => void change([line()]));
    bar.append(b);
  };
  btn("Transients", () => autoLine(sample, "onsets"));
  btn("8 slices", () => autoLine(sample, 8));
  btn("16 slices", () => autoLine(sample, 16));
  const row = el("div", "sl-set");
  box.append(cv, bar, row);
  const field = (label: string, range: [number, number], first: number, step: string, send: (v: number) => void) => {
    let value = first;
    const l = el("label", "sl-field");
    const input = el("input", "sl-num");
    input.type = "number";
    input.min = String(range[0]);
    input.max = String(range[1]);
    input.step = step;
    input.value = String(value);
    input.addEventListener("change", () => {
      const v = fieldValue(input.value, range);
      if (v === null) input.value = String(value);
      else if (v !== value) {
        value = v;
        send(v);
      }
    });
    l.append(el("span", "sl-label", label), input);
    return l;
  };
  /** The controls of the picked slice (none while no slice is picked or the sample has no slices). */
  const fillRow = () => {
    row.replaceChildren();
    const i = selected.get(sample);
    if (i === undefined || i >= starts().length) return;
    // what this slice plays now: each change goes on from the last one sent, so a second change
    // in the open panel keeps the first (the song's values only come back after the refresh)
    let v = valuesOf(settings(), i);
    const save = (n: Partial<SliceValues>) => {
      v = { ...v, ...n };
      rev.setAttribute("aria-pressed", String(v.reverse));
      void change([setLine(sample, i, v)]);
    };
    const rev = el("button", "sl-btn", "Reverse");
    rev.setAttribute("aria-pressed", String(v.reverse));
    rev.addEventListener("click", () => save({ reverse: !v.reverse }));
    row.append(
      field("Pitch", PITCH_RANGE, v.pitch, "1", (x) => save({ pitch: x })),
      field("Gain", GAIN_RANGE, v.gain, "0.5", (x) => save({ gain: x })),
      rev,
    );
  };

  let picked = -1;
  let drag: { i: number; f: number; moved: boolean } | null = null;
  let stopSound: (() => void) | null = null;

  const starts = (): number[] => {
    const a = assetOf(sample);
    if (!a) return [0];
    const s = shown.get(sample);
    if (s && s.id === a.id) return s.starts;
    shown.delete(sample);
    return startsOf(a.slices);
  };

  const change = async (lines: string[], next?: number[]) => {
    const a = assetOf(sample);
    if (a && next) shown.set(sample, { id: a.id, starts: next });
    draw();
    const ok = await edit(lines);
    if (!ok) shown.delete(sample);
    // the slices' audio changed: build them again when previewed
    forgetSamples();
    await refresh();
  };

  const draw = () => {
    const ctx = cv.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);
    const st = getComputedStyle(cv);
    const bg = st.getPropertyValue("--sl-bg").trim() || C.page;
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, W, H);
    const mark = ink(bg, [C.onClip, C.fg0]);
    const a = assetOf(sample);
    if (!a) return;
    const pk = peaksFor(sample, a.frames / W);
    const sec = a.frames / a.sr;
    if (pk) {
      const cols = new Float32Array(W * 2);
      waveColumns(pk, { start: 0, loop: false, reverse: false, gainDb: 0, fadeInMs: 0, fadeOutMs: 0 }, sec, 0, sec / W, W, cols);
      ctx.fillStyle = st.getPropertyValue("--sl-wave").trim() || C.accentHi;
      const mid = H / 2, half = H / 2 - 1;
      for (let x = 0; x < W; x++) {
        const lo = cols[2 * x], hi = cols[2 * x + 1];
        const top = mid - Math.min(1, hi) * half, bot = mid - Math.max(-1, lo) * half;
        ctx.fillRect(x, top, 1, Math.max(1, bot - top));
      }
    }
    const s = drag ? s0(drag) : starts();
    const sel = selected.get(sample);
    if (sel !== undefined && sel < s.length) {
      ctx.fillStyle = alpha(C.hl, 0.18);
      const x0 = frameToX(s[sel], a.frames, W);
      ctx.fillRect(x0, 0, (sel + 1 < s.length ? frameToX(s[sel + 1], a.frames, W) : W) - x0, H);
    }
    for (let i = 1; i < s.length; i++) {
      const x = Math.round(frameToX(s[i], a.frames, W)) + 0.5;
      ctx.fillStyle = i === picked ? C.hl : mark;
      ctx.fillRect(x - 0.5, 0, 1, H);
    }
    ctx.fillStyle = mark;
    ctx.font = "10px sans-serif";
    for (let i = 0; i < s.length; i++) ctx.fillText(String(i), frameToX(s[i], a.frames, W) + 3, 11);
  };
  const s0 = (d: { i: number; f: number }) => {
    const s = starts().slice();
    s[d.i] = d.f;
    return s;
  };

  let lastPress: { t: number; x: number } | null = null;
  const xOf = (e: MouseEvent) => e.clientX - cv.getBoundingClientRect().left;
  cv.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const a = assetOf(sample);
    if (!a) return;
    cv.focus();
    const s = starts();
    const i = lineAt(s, a.frames, W, xOf(e));
    if (i > 0) {
      picked = i;
      drag = { i, f: s[i], moved: false };
      cv.setPointerCapture(e.pointerId);
    } else {
      picked = -1;
      // hear the slice, once: the second press of a double-click (which adds a line) stays quiet
      const repeat = isRepeatPress(lastPress, e.timeStamp, xOf(e));
      lastPress = repeat ? null : { t: e.timeStamp, x: xOf(e) };
      if (!repeat) {
        stopSound?.();
        const n = sliceAt(s, a.frames, W, xOf(e));
        selected.set(sample, n);
        fillRow();
        stopSound = playSample(s.length > 1 ? `${sample}.${n}` : sample);
      }
    }
    draw();
  });
  cv.addEventListener("pointermove", (e) => {
    const a = assetOf(sample);
    if (!drag || !a) {
      if (a) cv.style.cursor = lineAt(starts(), a.frames, W, xOf(e)) > 0 ? "ew-resize" : "default";
      return;
    }
    const gap = Math.round(MIN_GAP_S * a.sr);
    drag.f = clampMove(starts(), drag.i, Math.round((Math.max(0, Math.min(W, xOf(e))) / W) * a.frames), a.frames, gap);
    drag.moved = true;
    draw();
  });
  const endDrag = () => {
    const d = drag, a = assetOf(sample);
    drag = null;
    if (!d || !a || !d.moved || d.f === starts()[d.i]) return draw();
    void change([moveLine(sample, d.i, d.f, a.sr)], s0(d));
  };
  cv.addEventListener("pointerup", endDrag);
  cv.addEventListener("pointercancel", () => {
    drag = null;
    draw();
  });
  cv.addEventListener("dblclick", (e) => {
    const a = assetOf(sample);
    if (!a) return;
    const s = starts();
    if (lineAt(s, a.frames, W, xOf(e)) > 0) return;
    const f = Math.round((Math.max(0, Math.min(W, xOf(e))) / W) * a.frames);
    if (!canAdd(s, f, a.frames, Math.round(MIN_GAP_S * a.sr))) return;
    stopSound?.(); // the first press's preview ends
    void change([addLine(sample, f, a.sr)], [...s, f].sort((x, y) => x - y));
  });
  const remove = (i: number) => {
    const s = starts();
    if (i <= 0 || i >= s.length) return;
    picked = -1;
    void change([removeLine(sample, i)], s.filter((_, k) => k !== i));
  };
  cv.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const a = assetOf(sample);
    if (a) remove(lineAt(starts(), a.frames, W, xOf(e)));
  });
  cv.addEventListener("keydown", (e) => {
    const id = commandFor(e, "slices");
    if ((id === "edit.delete" || id === "slices.delete") && picked > 0) {
      e.preventDefault();
      e.stopPropagation();
      remove(picked);
    }
  });
  const unwatch = onPeaks(draw);
  // a new theme or accent: the lines and numbers take the new colours
  window.addEventListener("themechange", draw);
  draw();
  fillRow();
  return {
    box,
    close: () => {
      unwatch();
      window.removeEventListener("themechange", draw);
      stopSound?.();
    },
  };
}
