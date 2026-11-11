# Audio engine

The real-time audio engine is the `editor/engine` crate (`music-engine`, library name
`engine`). It plays a song graph on the audio thread and renders the same graph offline. An
offline render is bit-identical to playback.

Status: wave 1, 2026-11-06, branch `feat/rust-engine`. The engine is not yet wired into the app.

## The graph

The song model describes the song as a `GraphSpec`. The engine builds the spec into a `Graph` off
the audio thread, then sends it to the audio thread.

- **Nodes.** Tracks, groups, returns and the master are all nodes (`NodeSpec`). Each node has a
  stable `NodeId`. The master is `NodeId::MASTER`.
- **Inside a node.** The signal passes through these stages in order:
  1. Inputs from other nodes, with delay compensation.
  1. An optional instrument that plays the node's note clips.
  1. The node's audio clips.
  1. The insert chain.
  1. The pre-fader tap.
  1. Volume and pan, with the same pan law as `render.py`.
  1. The post-fader tap.
  1. The output (master, another node, or none) and the sends.
- **Audio clips** (`AudioClip`) have a start frame, an offset, a length, an optional loop range,
  gain, fade-in and fade-out, and reverse. Every value is sample-accurate. Where a clip cuts into
  its sample (a start that is not the sample's first frame, an end that is not its last), the
  fade is at least 0.5 ms (`MIN_FADE_S`), so a cut sound starts and ends without a step. After a
  loop's seam, the step from the loop's last frame to its first is let in over 5 ms
  (`LOOP_SEAM_S`).
- **Stretch and pitch.** `stretch::stretch(data, ratio, semitones, sr)` uses Signalsmith
  Stretch (MIT, vendored C++). It runs when the graph is built, never on the audio thread. The
  stretcher uses the default preset's 0.12 s block with twice its overlap (a 0.015 s interval).
  A stretch longer than 2x runs in passes of at most 2x each.
- **Note clips** (`NoteClip`) send note-on and note-off events to the node's instrument at the
  exact frame. After a jump, the engine starts the notes that are already held (note chase).
  Note clips also carry control points (pitch bend, CC, pressure and per-note expressions). See
  "Expression events".
- **Sends** are pre-fader or post-fader, with their own level. A return is a node that
  receives sends.
- **Sidechain.** An insert can take a key from any node's pre-fader or post-fader tap. The key
  is delay-compensated.
- **Automation** (`Lane`) targets volume, pan, a send level, or any device parameter. Curves
  have linear, hold, curve and smooth points. The engine works out the values per frame. In a
  lane that sets a gain (volume, pan, send, polarity, stereo separation), each jump in the curve
  is spread over the 2 ms before it along half a cosine (`LANE_SLEW_S`), so the new value is
  there at the jump's frame without a click.
- **The master stage** uses the engine's true-peak limiter (`engine::limiter`: 8x detection, a
  look-ahead, a 20 ms hold, then the release) and BS.1770 loudness code. `editor/core`
  re-exports both for the player. The default ceiling is −1 dBTP.
- **Delay compensation.** Each node's input delay is the largest latency among its inputs. Each
  shorter path is delayed to match. Clips and automation are read early by the latency in front
  of them, so every path lines up on the timeline. The whole graph's latency is reported, and
  offline renders and stems are trimmed by it.
- **Parallel processing.** A topological sort puts nodes into levels. The nodes in one level run
  in parallel on a lock-free worker pool. Each node reads only from earlier levels.

### Transport

The transport has play, stop, seek and loop. The tempo map (`TempoMap`) has tempo changes and
time-signature changes, and converts between frames, beats and bars. The metronome clicks on
every beat of the time signature, with a louder click on the first beat of each bar. Jumps,
loop wraps and stops crossfade over 5 ms. A play from stopped while something still sounds (a
tail, a held note) fades the output out over 5 ms first and starts on the frame after the fade,
240 frames after the call at 48 kHz. A play out of silence starts at once. Audio clips already
under way at the start frame fade in over 5 ms.

### Expression events

Instruments get these events besides notes and set values. All of them are `Copy`, arrive at
their exact frame, and never allocate.

| Event | Values | Meaning |
|---|---|---|
| `PitchBend { channel, value }` | −1 to 1 | Channel pitch bend. The instrument's bend range applies. |
| `ClipBend { channel, semis }` | −96 to 96 semitones | A note clip's bend for the built-in synth and sampler: the semitones as written, whatever their `Bend range` is. It adds to `PitchBend`. A plugin ignores it (a clip reaches a plugin as `PitchBend`). |
| `Cc { channel, cc, value }` | 0 to 1 | Control change. `engine::cc` names the common ones: mod wheel 1, volume 7, expression 11, sustain 64 (down at 0.5 and above), brightness 74, all sound off 120, all notes off 123. |
| `ChannelPressure { channel, value }` | 0 to 1 | Channel aftertouch. |
| `PolyPressure { key, channel, id, value }` | 0 to 1 | Aftertouch of one note. |
| `NoteExpression { key, channel, id, kind, value }` | per kind | One note's tuning (semitones, −120 to 120), volume (linear gain, 0 to 4), pan (−1 to 1), brightness, vibrato or expression (0 to 1). This is the CLAP set; MPE maps onto it. |

Per-note events name the note by its `id` (the note-on's id), with the key and channel too.

At one frame, events come in this order: all notes off, note offs, set values, channel events
(bend, CC, pressure), note ons, then per-note events. A per-note event at a note's first frame
therefore finds the note started.

- **Control points.** `NoteClip::with_controls(Vec<Control>)` adds points at frames from the clip
  start. A per-note point names its note by index into the clip's sorted notes, and it is sent
  only while that note sounds. Points past the clip end are not sent. `Engine::submit` and
  `render` refuse a spec with unsorted points, bad note indexes, channels over 15, or values
  that are out of range or not a number.
- **Chase.** After a jump, each channel that the clip has control points for starts from rest:
  bend 0, pressure 0, mod wheel 0, sustain up. Then the engine sends the newest value of every
  controller before the jump point, and the newest per-note values of the notes that the chase
  started. The scan is bounded and doesn't allocate.
- **Live events.** `Engine::send_event(device, event)` sends any event to a playing device at
  the start of the next block, for example from a MIDI keyboard. Values are clamped, and a
  value that is not a number becomes neutral.

### Graph switches

`Engine::submit(spec)` builds the new graph and sends it to the audio thread. The switch
happens at the next bar line at least 100 ms ahead. When the transport is stopped, it happens at
once.

- A slot marked `DeviceSlot::keep(id)` takes the playing device with that id, with all its
  state. Delay tails ring on, and nothing crossfades.
- A slot with a new device under an old id crossfades from the old device to the new one over
  5 ms.
- An insert that is new, or whose bypass went off, fades in from the dry signal over 5 ms. An
  insert that is bypassed or removed fades out to the dry signal over 5 ms. The engine keeps a
  removed insert for that fade (`NodeSpec::leaving`), then lets it go.
- A new device with latency puts out its first sound that many frames late. Its side of the
  crossfade starts there, at weight 0, so its start isn't heard; the crossfade runs on for
  those frames. A removed insert right before a new one, where either has latency, fades out
  beside the new one in its slot, so both sides come out of the same point in time.
- A switch that changes a latency moves the paths around it by the change. A delay line whose
  delay changed takes what the old one held and fades in as the old one, still running, fades
  out. A node whose input delay moved crossfades its audio clips and lanes from where they
  were. Its notes go on from where they were sent up to: none twice, none left out.
- When a node's clips change, the old clips crossfade to the new clips. Held notes get note-off
  events, and the new notes are chased.
- When a volume, pan, send, polarity or stereo separation lane is added, edited or removed, the
  gain crossfades from the old one to the new one over 5 ms. A device parameter's edited lane
  crossfades its values. A new send comes in from silence.
- A removed node fades out over 5 ms.
- If a newer graph arrives while one is waiting to switch in, the newer one replaces it.
- The engine sends old graphs and devices back to the control thread to be freed there.
- `Engine::has_device(id)` tells the model whether a device id can be kept.
- The engine reads a device's latency when it builds a graph. When a playing device's latency
  changes, call `Engine::set_device_latency(id, frames)` and submit the spec again, keeping the
  device. Delay compensation follows at the switch. `Shared::live_latency` is the playing
  graph's latency.
- Faders, sends, master gain and device parameters can also change without a new graph.
  Use `set_fader`, `set_send`, `set_master_gain` and `set_param`. Each change is smoothed. A
  fader, pan, send level or master gain glides in a straight line to each new value over twice
  the time since the value last changed, and never under 30 ms (`smooth::Glide`). Levels glide
  in dB, down to -72 dB and then to the target. Mute ramps over 5 ms.

### Offline render

`engine::render(spec, &RenderOptions)` runs the same code as playback, in the same fixed
internal blocks, so the output is bit-identical. `RenderOptions::bars(tempo, first, last,
preroll_bars, tail_s)` renders a bar range. List node ids in `stems` to get each node's
post-fader audio, aligned to the master. The result includes LUFS and true peak.
`RenderResult::write_wav` writes 32-bit float WAV files.

## The Device trait

```rust
pub trait Device: Send {
    fn info(&self) -> DeviceInfo;              // name, Instrument or Effect, takes a sidechain
    fn params(&self) -> Vec<ParamInfo>;        // id, name, unit, min, max, default, steps
    fn prepare(&mut self, sample_rate: f64, max_block: usize);
    fn latency(&self) -> u32 { 0 }             // frames, for delay compensation
    fn tail(&self) -> Tail { Tail::None }      // None, Frames(n) or Infinite
    fn process(&mut self, ctx: ProcessCtx<'_>);
    fn reset(&mut self);
    fn param(&self, id: u32) -> f64;
    fn set_param(&mut self, id: u32, value: f64);
    fn save_state(&self) -> Vec<u8>;
    fn load_state(&mut self, data: &[u8]) -> Result<(), String>;
}

pub struct ProcessCtx<'a> {
    pub frames: usize,
    pub input: [&'a [f32]; 2],
    pub output: [&'a mut [f32]; 2],
    pub sidechain: Option<[&'a [f32]; 2]>,
    pub events: &'a [Event],                   // notes, set values and expression, sorted by frame offset
    pub automation: &'a [ParamLane<'a>],       // per-frame values for automated parameters
    pub transport: &'a Transport,
}
```

`prepare`, `params`, `info`, `save_state` and `load_state` run off the audio thread. `process`,
`param`, `set_param` and `reset` run on it, and must not allocate, lock or do I/O. When a
parameter is automated, its per-frame values arrive in `automation`, and the device applies them
frame by frame. A device's output must not depend on how frames are split into blocks.
Offline-equals-playback relies on that.

Built-in devices for tests and the example are in `engine::devices`: `Gain`, `Filter` (TPT state
variable filter), `Delay`, `LatencyDelay`, `Ducker` (sidechain), `TestSynth` (sine and saw) and
`Sampler`. The full device library is wave 3 (`editor/dsp`).

Hosted VST3 and CLAP plugins are `plugdev::PluginDevice`s, from the `editor/plugdev` crate. See
"The engine adapter" in `docs/plughost.md`.

## Real-time rules

- The audio thread never allocates, frees, locks, waits or does I/O. Graphs are built and freed
  on the control side. The two sides talk through lock-free ring buffers (`rtrb`).
- All buffers, event lists, note lists and delay lines are sized when the graph is built.
- Worker threads spin briefly, then park. They run at time-critical priority on Windows.
- The engine renders in fixed internal blocks through a small FIFO, so the device callback size
  doesn't change the output.

**Proof.** `tests/rt_alloc.rs`, with feature `rt-check`, installs a counting global allocator
that counts heap calls made inside audio-thread code (the callback and the worker jobs). The test
runs the following at 96 kHz with 3 worker threads and odd callback sizes (1 to 1024 frames):

- Playback with the metronome and a loop.
- Graph switches with kept and replaced devices and a removed node.
- Parameter, fader and master gain changes.
- A seek, a stop, and play again.
- The 30-track graph.

It asserts zero allocations and zero frees. A second test checks that the counter catches an
allocation. An allocation injected into the node code made the test fail ("allocated 3 times and
freed 3 times").

Run the tests:

```
cd editor
cargo test -p music-engine --features rt-check
```

## Measured performance

Measured with `cargo run --release -p music-engine --example perf -- 20`, on 2026-11-06, on the
user's PC (24 logical cores). Other jobs had the CPU at about 80% load during the run, so treat
these numbers as upper limits.

The test graph has 30 tracks with 4 inserts each:

- A third of the tracks play audio clips, a third a saw synth playing chords, and a third the
  sampler.
- The inserts are a filter with automated cutoff, a sidechain ducker, a delay and a gain.
- There are also 3 groups, 2 delay returns and the master limiter.

The audio runs at 96 kHz in 256-frame blocks, so each block has a 2667 µs budget.

| Workers | Mean µs | Median | 99% | Max | Share of budget | Blocks over budget |
|---|---|---|---|---|---|---|
| 0 (audio thread only) | 1084 | 1119 | 1321 | 3415 | 40.7% | 1 of 7500 |
| 1 | 590 | 594 | 770 | 882 | 22.1% | 0 |
| 2 | 493 | 485 | 629 | 803 | 18.5% | 0 |
| 4 | 325 | 319 | 422 | 673 | 12.2% | 0 |
| 8 | 255 | 236 | 401 | 2540 | 9.6% | 0 |

- Every worker count gives the same output, bit for bit. The example checks this.
- With no inserts, the same graph takes 254 to 286 µs per block on one thread. Most of the cost
  is in the test devices, not in the engine.
- Offline render speed for 20 s of this graph, including loudness and true peak, is 2.6x real
  time with no workers and 8.6x with 4 workers.
- In the song example on the default device (SteelSeries Sonar, 96 kHz, about 963 frames per
  callback), the slowest callback took 688 µs. None ran past its own length. One earlier run
  logged one block of 288 ms that didn't come back in later runs. It was most likely the thread
  being paused under load.

## Example

```
cd editor
cargo run --release -p music-engine --example song
```

The example builds a small song: drums from samples, a bass note clip into the sampler with an
automated filter and sidechain ducking, and a send to a delay return. It plays 3 seconds on the
default output at −20 dBFS or lower, then renders the song offline to
`editor/target/engine/song.wav`. Add `--no-play` to skip playback.

## What the model mapping needs

The song model (`editor/model`) turns the song into a `GraphSpec`:

- **Stable ids.** Use the same `NodeId` per track, group and return, and the same `DeviceId` per
  device, for the life of the song. Ids are how the engine knows what to keep.
- **Keep or new.** For a device whose settings didn't change, use `DeviceSlot::keep(id)` when
  `engine.has_device(id)` is true. Otherwise, build a new device and load its saved state.
- **Frames.** Clip starts, lengths and automation points are timeline frames. Convert beats and
  bars with the spec's `TempoMap`.
- **Notes.** Write patterns and repeats out as notes in `NoteClip`s. The engine doesn't repeat
  patterns. Pitch bend, CC and pressure lanes and per-note expression go in the clip's control
  points (`with_controls`).
- **Stretched clips.** Call `stretch::stretch` when building the spec, and reuse the result
  while the clip doesn't change. Pass the same `Arc<AudioData>` for an unchanged clip. Clips
  compare by pointer, so an unchanged `Arc` means no crossfade.
- **Samples** must be at the engine's sample rate. Use `AudioData::read_wav` and then
  `resample_to` (a Kaiser-windowed sinc, beta 12, 64 zero crossings each side: over 100 dB down
  from the lower Nyquist, flat to 0.88 of it).
- **Solo** maps to `mute` on the other tracks.
- **Live edits.** Send fader, send, master gain and parameter moves with the `set_*` calls,
  not a new graph.
- Call `engine.poll()` often, for example on the UI timer.

## What's left

- Saving the state of a built-in device that is playing. The control side only keeps values
  set through `set_param`, through `param_set`. Getting a playing device's full state needs a
  request-and-reply message to the audio thread. Plugin devices don't need it:
  `PluginHandle::save_state` asks the plugin host.
- A change in a device's latency takes a new graph (`set_device_latency`, then `submit`). Until
  that graph switches in at the next bar line, the device's track is off by the change.
- A switch happens at block time on the bar line. A node behind latency hears the change up
  to that latency early (a few ms at most).
- A removed node fades out through its old output and through those of its sends whose
  targets still exist. If its output node was removed too, it fades out into the master. Its
  automation stops at the switch.
- No recording and no MIDI device input yet. A MIDI input layer would convert messages to
  events and call `Engine::send_event`.
- The sampler has no glide, and the test devices are simple. The real devices are wave 3.
