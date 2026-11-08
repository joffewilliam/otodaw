// Click a key (or draw a note) to hear it: the clip's sample after its edits, pitched like the
// note clip instrument does it (render.py play_notes: resampled from the sample's root note).
// Rust builds the sample once through the model's audition seam (src-tauri/src/audition.rs);
// the page keeps it decoded and plays it with Web Audio, so a key plays at once.
//
// Level: every sample plays with its peak at AUDITION_PEAK_DB at full velocity, so a quiet or a
// loud sample sounds about the same and a key never plays loud. -27 dBFS leaves room for the
// fade of the note before it (a quick second key), so the two together stay under -20 dBFS.
import { invoke } from "@tauri-apps/api/core";

export const AUDITION_PEAK_DB = -27;

type Built = { buf: AudioBuffer; root: number; norm: number };

/** The gain that puts a buffer's peak at `db` dBFS (1 for silence). */
export function peakGain(chans: Float32Array[], db: number): number {
  let peak = 0;
  for (const c of chans) for (let i = 0; i < c.length; i++) peak = Math.max(peak, Math.abs(c[i]));
  return peak > 0 ? 10 ** (db / 20) / peak : 1;
}

let ctx: AudioContext | null = null;
let mutedAsk: Promise<boolean> | null = null;

/** Whether the window is muted (MUSIC_EDITOR_MUTE: agents and tests running the app). Asked
 *  once. If the ask fails the page stays silent rather than risk a sound. */
export function isMuted(): Promise<boolean> {
  mutedAsk ??= invoke<boolean>("audio_muted").catch(() => true);
  return mutedAsk;
}

/** Send `node` to the speakers, unless muted: then it plays into nothing. Everything else
 *  about the preview (nodes, start, stop) stays the same. */
export function toSpeakers(node: AudioNode, destination: AudioNode, muted: boolean) {
  if (!muted) node.connect(destination);
}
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
      const chans = Array.from({ length: buf.numberOfChannels }, (_, i) => buf.getChannelData(i));
      return { buf, root, norm: peakGain(chans, AUDITION_PEAK_DB) };
    })();
    p.catch(() => cache.delete(sample));
    cache.set(sample, p);
  }
  return p;
}

/** Play `midi` on the instrument of `track` in the live engine (a built-in instrument or a
 *  plugin) at a velocity (1-127); call the result to let go. It plays through the track's
 *  fader, as the song does. */
export function playKey(track: string, midi: number, vel = 127): () => void {
  const send = (on: boolean) =>
    invoke<boolean>("audition_key", { track, key: midi, velocity: Math.round(vel), on }).then((ok) => {
      if (!ok && on) console.info(`piano roll: ${track} has no instrument playing yet`);
    });
  const started = send(true).catch((err) => console.error(err));
  let done = false;
  return () => {
    if (done) return;
    done = true;
    started.then(() => send(false)).catch((err) => console.error(err));
  };
}

/** Play a song sample or slice (`loop.3`) once at its own speed, at the audition level; call the
 *  result to stop it. */
export function playSample(sample: string): () => void {
  let stop: (() => void) | null = null;
  let stopped = false;
  Promise.all([built(sample), isMuted()])
    .then(([b, muted]) => {
      if (!b || !ctx || stopped) return;
      if (ctx.state === "suspended") ctx.resume();
      const src = ctx.createBufferSource();
      src.buffer = b.buf;
      const g = ctx.createGain();
      g.gain.value = b.norm;
      src.connect(g);
      toSpeakers(g, ctx.destination, muted);
      src.start();
      stop = () => {
        const t = ctx!.currentTime;
        g.gain.setTargetAtTime(0, t, 0.01);
        src.stop(t + 0.08);
      };
    })
    .catch((err) => console.error(err));
  return () => {
    stopped = true;
    stop?.();
  };
}

/** Play `midi` on the clip's sample at a velocity (1-127); call the result to let go. */
export function playNote(sample: string, midi: number, vel = 127): () => void {
  let stop: (() => void) | null = null;
  let released = false;
  Promise.all([built(sample), isMuted()])
    .then(([b, muted]) => {
      if (!b || !ctx || released) return;
      if (ctx.state === "suspended") ctx.resume();
      const src = ctx.createBufferSource();
      src.buffer = b.buf;
      src.playbackRate.value = 2 ** ((midi - b.root) / 12);
      const g = ctx.createGain();
      g.gain.value = (vel / 127) * b.norm;
      src.connect(g);
      toSpeakers(g, ctx.destination, muted);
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
