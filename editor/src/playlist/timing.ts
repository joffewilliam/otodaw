// Song time for the playlist and piano roll: bar positions, beats and seconds under the song's
// tempo changes (`[[tempo]]`) and time signatures (`[[signature]]`). A line-for-line copy of
// editor/model/src/timing.rs and the parts of engine/src/time.rs (TempoMap) it uses, so the
// window places things where the model and the player do. tests/timing.test.ts checks it
// against tests/timing_table.json, which editor/model/tests/timing_table.rs makes with the
// model's own code.
//
// A beat is a quarter note. Bars are 1-based (bar 1 starts at 0 s). A song with no tempo changes
// and no signatures keeps the plain formulas (a bar is 4 beats of 60 / bpm seconds). A tempo
// change with `ramp` ramps to its BPM from the start of the previous change's bar (bar 1 for the
// first), linear in BPM over beats; the seconds are the exact integral (engine/src/time.rs).

export type TempoMark = { bar: number; bpm: number; ramp?: boolean };
export type SigMark = { bar: number; num: number; den: number };
export type Marker = { bar: number; name: string };

/// The denominators a signature can have.
export const SIG_DENS = [1, 2, 4, 8, 16, 32];

/// `slope`: BPM change per beat to the next change (0: steady; not 0: the next change ramps).
type TempoSeg = { beat: number; frame: number; bpm: number; slope: number };

/// Seconds from a segment's start to `d` beats in (as engine/src/time.rs TempoSeg::secs).
const segSecs = (s: TempoSeg, d: number) => (s.slope === 0 || d <= 0 ? (d * 60.0) / s.bpm : (60.0 * Math.log1p((s.slope * d) / s.bpm)) / s.slope);
/// Beats from a segment's start to `t` seconds in (TempoSeg::beats).
const segBeats = (s: TempoSeg, t: number) => (s.slope === 0 || t <= 0 ? (t * s.bpm) / 60.0 : (s.bpm * Math.expm1((s.slope * t) / 60.0)) / s.slope);
/// BPM `d` beats into a segment (TempoSeg::bpm_in).
const segBpm = (s: TempoSeg, d: number) => (d <= 0 ? s.bpm : s.bpm + s.slope * d);
type SigSeg = { bar: number; beat: number; num: number; den: number };

const sigBeats = (s: { num: number; den: number }) => (s.num * 4) / s.den;

/// The first index whose item fails `pred` (items that pass come first): Rust's partition_point.
function partition<T>(list: T[], pred: (x: T) => boolean): number {
  let lo = 0, hi = list.length;
  while (lo < hi) {
    const m = (lo + hi) >> 1;
    if (pred(list[m])) lo = m + 1;
    else hi = m;
  }
  return lo;
}

/// engine::time::TempoMap at sample rate 1 (frames are seconds), bars from 0.
class TempoMap {
  tempo: TempoSeg[] = [];
  sig: SigSeg[] = [];
  constructor(tempo: { beat: number; bpm: number; ramp?: boolean }[], sig: { bar: number; num: number; den: number }[]) {
    for (const t of tempo) {
      const p = this.tempo[this.tempo.length - 1];
      if (p && t.ramp) p.slope = (t.bpm - p.bpm) / (t.beat - p.beat);
      const frame = p ? p.frame + segSecs(p, t.beat - p.beat) * 1.0 : 0.0;
      this.tempo.push({ beat: t.beat, frame, bpm: t.bpm, slope: 0 });
    }
    for (const s of sig) {
      const p = this.sig[this.sig.length - 1];
      const beat = p ? p.beat + (s.bar - p.bar) * sigBeats(p) : 0.0;
      this.sig.push({ bar: s.bar, beat, num: s.num, den: s.den });
    }
  }
  private tempoAtBeat(beat: number): TempoSeg {
    return this.tempo[Math.max(1, partition(this.tempo, (s) => s.beat <= beat)) - 1];
  }
  private tempoAtFrame(frame: number): TempoSeg {
    return this.tempo[Math.max(1, partition(this.tempo, (s) => s.frame <= frame)) - 1];
  }
  frameOfBeat(beat: number): number {
    const s = this.tempoAtBeat(beat);
    return s.frame + segSecs(s, beat - s.beat) * 1.0;
  }
  beatOfFrame(frame: number): number {
    const s = this.tempoAtFrame(frame);
    return s.beat + segBeats(s, (frame - s.frame) / 1.0);
  }
  tempoBeats(): number[] {
    return this.tempo.map((t) => t.beat);
  }
  /// The ramps as [start beat, end beat].
  ramps(): [number, number][] {
    const out: [number, number][] = [];
    this.tempo.forEach((s, i) => {
      if (s.slope !== 0 && i + 1 < this.tempo.length) out.push([s.beat, this.tempo[i + 1].beat]);
    });
    return out;
  }
  bpmAtFrame(frame: number): number {
    const s = this.tempoAtFrame(frame);
    return s.slope === 0 ? s.bpm : segBpm(s, segBeats(s, (frame - s.frame) / 1.0));
  }
  bpmAtBeat(beat: number): number {
    const s = this.tempoAtBeat(beat);
    return segBpm(s, beat - s.beat);
  }
  private sigAtBar(bar: number): SigSeg {
    return this.sig[Math.max(1, partition(this.sig, (s) => s.bar <= bar)) - 1];
  }
  private sigAtBeatSeg(beat: number): SigSeg {
    return this.sig[Math.max(1, partition(this.sig, (s) => s.beat <= beat)) - 1];
  }
  beatOfBar(bar: number): number {
    const s = this.sigAtBar(bar);
    return s.beat + (bar - s.bar) * sigBeats(s);
  }
  barOfBeat(beat: number): [number, number] {
    const s = this.sigAtBeatSeg(beat);
    const k = Math.floor((beat - s.beat) / sigBeats(s));
    return [s.bar + k, beat - (s.beat + k * sigBeats(s))];
  }
  sigAtBeat(beat: number): [number, number] {
    const s = this.sigAtBeatSeg(beat);
    return [s.num, s.den];
  }
}

/// The song's timing, built once and asked many times (music_model::timing::Timing).
export class Timing {
  readonly bpm: number;
  private map: TempoMap | null;
  /// `tempos` and `sigs` sorted by bar, as the song file has them (the model checked them).
  constructor(bpm: number, tempos: TempoMark[] = [], sigs: SigMark[] = []) {
    this.bpm = bpm;
    if (!tempos.length && !sigs.length) {
      this.map = null;
      return;
    }
    const sc = [{ bar: 0, num: 4, den: 4 }];
    for (const s of sigs) {
      const c = { bar: s.bar - 1, num: s.num, den: s.den };
      if (c.bar === 0) sc[0] = c;
      else sc.push(c);
    }
    // beats of the tempo marks: from the signatures alone
    const beats = new TempoMap([{ beat: 0.0, bpm }], sc);
    const tc: { beat: number; bpm: number; ramp?: boolean }[] = [{ beat: 0.0, bpm }];
    for (const t of tempos) tc.push({ beat: beats.beatOfBar(t.bar - 1), bpm: t.bpm, ramp: !!t.ramp });
    this.map = new TempoMap(tc, sc);
  }
  /// One tempo and 4/4 throughout.
  get steady(): boolean {
    return this.map == null;
  }
  /// Seconds of one beat at the song tempo.
  beatS(): number {
    return 60.0 / this.bpm;
  }
  /// Seconds of one bar at the song tempo in 4/4.
  barS(): number {
    return 4.0 * this.beatS();
  }
  /// Quarter-note beats in bar `bar` (1-based, whole).
  barBeats(bar: number): number {
    const m = this.map;
    return m ? m.beatOfBar(bar) - m.beatOfBar(bar - 1) : 4.0;
  }
  /// Time signature of bar `bar` (1-based, whole).
  sigAtBar(bar: number): [number, number] {
    const m = this.map;
    return m ? m.sigAtBeat(m.beatOfBar(bar - 1)) : [4, 4];
  }
  /// Beats from the song start to bar position `bar` (1.0 = song start, 9.5 = half way through
  /// bar 9).
  beatAt(bar: number): number {
    const m = this.map;
    if (!m) return (bar - 1.0) * 4.0;
    const b = Math.floor(bar);
    const at = m.beatOfBar(b - 1);
    return at + (bar - b) * (m.beatOfBar(b) - at);
  }
  /// Bar position (1-based, fractional) of a beat.
  barAtBeat(beat: number): number {
    const m = this.map;
    if (!m) return beat / 4.0 + 1.0;
    const [bar, inBar] = m.barOfBeat(beat);
    const len = m.beatOfBar(bar + 1) - m.beatOfBar(bar);
    return bar + 1 + inBar / len;
  }
  /// Seconds from the song start to a beat.
  beatTime(beat: number): number {
    return this.map ? this.map.frameOfBeat(beat) : beat * this.beatS();
  }
  /// Beat at a time in seconds.
  timeBeat(t: number): number {
    return this.map ? this.map.beatOfFrame(t) : t / this.beatS();
  }
  /// Seconds from the song start to bar position `bar` (1.0 = song start).
  barTime(bar: number): number {
    return this.map ? this.beatTime(this.beatAt(bar)) : (bar - 1.0) * this.barS();
  }
  /// Bar position (1-based, fractional) at a time in seconds.
  timeBar(t: number): number {
    return this.map ? this.barAtBeat(this.timeBeat(t)) : t / this.barS() + 1.0;
  }
  /// Tempo at a beat.
  bpmAtBeat(beat: number): number {
    const m = this.map;
    return m ? m.bpmAtBeat(beat) : this.bpm;
  }

  /// The tempo ramps as [start beat, end beat] (page only).
  ramps(): [number, number][] {
    return this.map ? this.map.ramps() : [];
  }

  /// The beats strictly between `a` and `b` where the tempo changes (page only; the model has no
  /// need of it).
  tempoBreaks(a: number, b: number): number[] {
    const m = this.map;
    if (!m) return [];
    return m.tempoBeats().filter((x) => x > a + 1e-9 && x < b - 1e-9);
  }
  // ---------------------------------------------------------------- window helpers
  /// The bar a beat is in (1-based, whole) and the beat in it (1-based), rounded to a millionth
  /// of a beat: the model's `at` (commands/cmds.rs), which writes `bar:beat` places.
  at(p: number): [number, number] {
    p = round6(p);
    if (!this.map) {
      const bar = Math.floor(p / 4.0 + 1e-9) + 1;
      return [bar, round6(p - (bar - 1) * 4.0 + 1.0)];
    }
    const bar = Math.floor(this.barAtBeat(p + 1e-9));
    return [bar, round6(p - this.beatAt(bar) + 1.0)];
  }
  /// Sample frame of a beat at sample rate `sr`, as the player counts them.
  frameOfBeat(p: number, sr: number): number {
    // a steady song: the playlist's old formula, to the bit
    if (!this.map) return Math.round((p / 4) * ((240 / this.bpm) * sr));
    return Math.round(this.beatTime(p) * sr);
  }
  /// Beat at a sample frame.
  beatOfFrame(f: number, sr: number): number {
    if (!this.map) return (f / ((240 / this.bpm) * sr)) * 4;
    return this.timeBeat(f / sr);
  }
}

const round6 = (x: number) => Math.round(x * 1e6) / 1e6;

/// A song as far as its timing goes (playlist/model.ts Song has these fields).
export type Timed = { song: { bpm: number }; tempo?: TempoMark[]; signature?: SigMark[] };

const cache = new WeakMap<object, Timing>();
/// The song's timing (made once per song object). A song with no BPM yet plays at 120.
export function timingOf(s: Timed): Timing {
  let t = cache.get(s);
  if (!t) {
    t = new Timing(s.song.bpm || 120, s.tempo || [], s.signature || []);
    cache.set(s, t);
  }
  return t;
}

/// Plain 4/4 at 120: for places alone (bars and beats) in a song with no changes.
export const PLAIN = new Timing(120);
