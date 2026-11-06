// Click a key (or draw a note) to hear it: the clip's sample after its edits, pitched like the
// note clip instrument does it (render.py play_notes: resampled from the sample's root note).
// Rust builds the sample once through the model's audition seam (src-tauri/src/audition.rs);
// the page keeps it decoded and plays it with Web Audio, so a key plays at once.
import { invoke } from "@tauri-apps/api/core";

type Built = { buf: AudioBuffer; root: number };

let ctx: AudioContext | null = null;
const cache = new Map<string, Promise<Built | null>>();

/** Forget the built samples (another song, or the song's samples changed). */
export function forgetSamples() {
  cache.clear();
}

/** Build `sample` now so the first key plays at once; resolves to how long it took in ms. */
export async function prepare(sample: string): Promise<number> {
  const t0 = performance.now();
  await built(sample);
  return performance.now() - t0;
}

function built(sample: string): Promise<Built | null> {
  let p = cache.get(sample);
  if (!p) {
    p = (async () => {
      const bytes = await invoke<ArrayBuffer>("audition_sample", { sample });
      const root = new DataView(bytes, 0, 8).getFloat64(0, true);
      if (!Number.isFinite(root)) return null;
      ctx ??= new AudioContext({ latencyHint: "interactive" });
      const buf = await ctx.decodeAudioData(bytes.slice(8));
      return { buf, root };
    })();
    p.catch(() => cache.delete(sample));
    cache.set(sample, p);
  }
  return p;
}

/** Play `midi` on the clip's sample at a velocity (1-127); call the result to let go. */
export function playNote(sample: string, midi: number, vel = 127): () => void {
  let stop: (() => void) | null = null;
  let released = false;
  built(sample)
    .then((b) => {
      if (!b || !ctx || released) return;
      if (ctx.state === "suspended") ctx.resume();
      const src = ctx.createBufferSource();
      src.buffer = b.buf;
      src.playbackRate.value = 2 ** ((midi - b.root) / 12);
      const g = ctx.createGain();
      g.gain.value = (vel / 127) * 0.8;
      src.connect(g).connect(ctx.destination);
      src.start();
      stop = () => {
        const t = ctx!.currentTime;
        g.gain.setTargetAtTime(0, t, 0.01);
        src.stop(t + 0.08);
      };
    })
    .catch((err) => console.error(err));
  return () => {
    released = true;
    stop?.();
  };
}
