# Plugin host

The plugin host runs third-party VST3 and CLAP plugins in a separate process, so a plugin that
crashes or hangs can't take the app down. The crate is `editor/plughost`. It builds the
`music-plughost.exe` host and the `plughost` client library. `editor/plugdev` wraps the client
as engine devices (see [The engine adapter](#the-engine-adapter)).

## Processes

- By default, each plugin gets its own host process (`Plugin::launch`). To save memory, several
  plugins can share one process (`HostProcess::spawn` plus `Plugin::load`). If one of them
  crashes, all of them stop.
- The client finds the host next to its own exe, or at the path in `MUSIC_PLUGHOST_EXE`.
- The host's main thread is the plugins' UI thread. It runs a Win32 message loop, handles every
  control request, and calls each plugin's idle work every 15 ms.
- Each prepared plugin gets its own audio thread in the host, at MMCSS Pro Audio priority.
- The host is in a job object that is closed with the client, and it watches the client's process
  ID. If the client exits or crashes, the host exits too. A host that no client connects to within
  20 s exits. Windows crash dialogs are off in the host.
- The host's stdout and stderr (plugins print) go to `HostProcess::log_tail`. Set
  `MUSIC_PLUGHOST_LOG=1` to echo them.

## Protocol

Control and audio use separate channels.

**Control** goes through two one-way named pipes (`<base>-in`, `<base>-out`). Each frame is
`u32 json length, u32 binary length, JSON, binary`. Requests carry an ID, and replies echo it.
The host also sends notices without an ID: latency changed, parameters changed, editor resized,
restart requested. Each call has a time limit (load 120 s, other calls 20 s). If a call runs out of
time, the client kills the host and returns `Error::Timeout`.

**Audio** uses one shared-memory block for each prepared plugin, created by the client:

- A header with atomics: request and done sequence numbers, frame count, event count, transport,
  the time the plugin took, error flag, latency, tail, and the parameter-change ring indexes.
- Up to 2048 events for each block (note on, note off, parameter, reset, pitch bend, CC,
  channel pressure, poly pressure, note expression), sorted by sample offset. Protocol
  version 3.
- A ring of 4096 plugin-side parameter changes (begin, value, end), from host to client.
- Planar `f32` input and output channels.

For each block, the client writes inputs and events, bumps the request sequence number, and
signals an auto-reset event. The host's audio thread runs the plugin and signals back. The client
spins for 20 µs, then waits on the done event, the host process handle, and a high-resolution
timer set to the deadline.

The client side of `process` doesn't allocate or take locks. If a block misses its deadline:

- The block outputs silence, and `Stats::missed` goes up.
- The block's events are kept and sent with the next block, at offset 0.
- Until the host finishes the late block, new blocks return `Status::Missed` at once.

`Deadline::Offline` waits up to 30 s (`Plugin::offline_limit`) for each block.

## Formats

**VST3** uses the `vst3` crate (SDK 3.8 bindings, MIT or Apache-2.0). The host supports a single
or separate controller, connection points, `IComponentHandler` edits, and restart flags. It also
supports `IPlugFrame` resizing, units as parameter groups, and zero-sample process calls that
pass queued parameter changes to the plugin before a state save. The saved state is
`MPV3` + component state + controller state.

Some plugins built with JUCE, like Surge XT, apply a loaded state on the audio thread and then
report new values. For these, the host hands the component state to the controller once more, so
the controller shows the loaded values.

**CLAP** uses `clack-host` and `clack-extensions` 0.2 (MIT or Apache-2.0). The host supports these
extensions: audio ports, note ports (CLAP or MIDI dialect), parameters, state, latency, tail,
render mode (offline when prepared offline), GUI (embedded Win32), log, and thread check. The
plugin's main-thread callback requests run in the 15 ms idle. The saved state is the plugin's own
bytes.

**Parameter values** are normalized 0..1 in the client API for both formats. For CLAP, the host
converts them: `plain = min + v * (max - min)`, rounded for stepped parameters. `ParamInfo`
gives `min` and `max` as plain values.

**Reset.** `Plugin::reset` calls the plugin's own reset (VST3 `setProcessing` off and on, CLAP
`reset`). It also sends a note-off for each note still held, because Surge XT keeps its voices
through its own reset.

**Expression events.** The client's `EventKind` has `PitchBend`, `Cc`, `ChannelPressure`,
`PolyPressure` and `NoteExpression` (kinds `Volume`, `Pan`, `Tuning`, `Vibrato`, `Expression`,
`Brightness`). The client clamps every value to its range, and a value that is not a number
becomes neutral. Each format gets them like this:

| Event | CLAP | VST3 |
| --- | --- | --- |
| Pitch bend | `CLAP_EVENT_MIDI` 0xE0, 14-bit (8192 = centre) | The parameter `IMidiMapping` gives for `kPitchBend`, value = 14-bit bend / 16383 |
| CC | `CLAP_EVENT_MIDI` 0xB0, 7-bit | The parameter `IMidiMapping` gives for that controller, value 0..1 |
| Channel pressure | `CLAP_EVENT_MIDI` 0xD0, 7-bit | The parameter `IMidiMapping` gives for `kAfterTouch` |
| Poly pressure | `CLAP_EVENT_NOTE_EXPRESSION` pressure; MIDI 0xA0 on a MIDI-only note port | `PolyPressureEvent` |
| Note expression | `CLAP_EVENT_NOTE_EXPRESSION`: volume (0..4), pan (−1..1 becomes 0..1), tuning (semitones), vibrato, expression, brightness | `NoteExpressionValueEvent` with the standard scales: volume / 4, pan 0..1, 0.5 + tuning / 240, others as is |

What gets dropped:

- **CLAP:** bend, CC and channel pressure when the note port has no MIDI dialect. Note
  expressions when the port prefers MIDI (MIDI 1.0 has no per-note values except poly
  pressure).
- **VST3:** bend, CC and pressure the controller has no `IMidiMapping` assignment for. The
  host reads the assignments for all 16 channels and 130 controllers at prepare. Note
  expressions whose type the controller doesn't list (`INoteExpressionController`, bus 0,
  channel 0), and note expressions with no note id.

## Scanner

`scan::scan(cache, folders, extra, options)` finds `.vst3` bundles or files and `.clap` files.
The default folders are `Common Files\VST3`, `Common Files\CLAP`, and
`%LOCALAPPDATA%\Programs\Common\VST3` and `CLAP`.

- Each file is scanned in a throwaway `music-plughost --scan` process, four at a time. Each scan
  has a time limit (60 s by default).
- A scan loads the file and creates each plugin in it to read its ports. A scan reports these
  for each plugin: ID, name, vendor, version, kind, category, inputs, outputs, and SDK or CLAP
  version.
- The result is `Ok`, `Failed` (with the error), `Crashed` (with the exit code), or `TimedOut`.
- The cache is JSON, saved by writing a temporary file and renaming it. Each entry stores the
  path, format, binary modified time, and size. Unchanged files are reused, and removed files are
  dropped. Failed files aren't tried again until they change, or until you scan with
  `retry_failed`.
- `scan_with_progress` is `scan` with a callback. It calls the callback once before the first
  file, then once as each file finishes, with `done`, `total`, the file's path, and its status and
  error. The callback runs on the scanning threads, so it must be `Sync`. A panic in a worker
  stops that file, not the scan. A scan with nothing to do calls the callback once. The editor
  turns the callbacks into the `plugin-scan` event for the progress bar and the list of failed
  files (`docs/editor.md`, "Plugin manager").
- A plugin that crashes, hangs or fails to load costs one scan process. The files after it still
  run, and the result lists it as `Crashed`, `TimedOut` or `Failed` with the reason.

## Crash handling

- `process` checks whether the host process has exited before each block, and while it waits.
  After a crash, `process` returns `Status::Dead` and silence at once. In tests, a crash shows up
  within 50 ms.
- `Plugin::exit_code` gives the reason, for example `0xC0000005` for an access violation.
- `Plugin::restart(state)` starts a new host, loads the plugin again, and loads the given state
  or the last saved one. It prepares the plugin again and reopens the editor. Plugins that share a
  host start one new host between them.
- If a plugin hangs on the audio thread, each block misses its deadline and returns silence. If a
  control call hangs, the client kills the host after the call's time limit.

## Client API

```rust
let host = HostProcess::spawn(HostOptions::default())?;   // or Plugin::launch(opts, r)
let mut p = Plugin::load(&host, PluginRef::vst3(path))?;  // PluginRef::clap(path)
p.info(); p.channels();                                   // name, kind, buses; flat channel counts
p.prepare(ProcessSetup { sample_rate, max_block, offline, sidechain })?;
p.process(&inputs, &mut outputs, &events, &transport, Deadline::Within(d)) -> Status  // RT-safe
p.reset();                                                // RT-safe
p.param_changes(|c| ...);                                 // RT-safe: Begin / Value / End
p.latency(); p.tail(); p.stats();                         // RT-safe
p.params()?; p.get_param(id)?; p.set_param(id, v)?; p.param_text(id, v)?;
p.save_state()?; p.load_state(&bytes)?;
p.open_editor(parent_hwnd, fit)? -> (w, h); p.fit_editor(fit)?; p.close_editor()?;
p.is_alive(); p.exit_code(); p.restart(None)?;
host.poll_notice();                                       // latency, params, editor size, restart
```

Calls not marked RT-safe go through the pipe. Don't make them on the audio thread. While
`open_editor` or `close_editor` runs, the client pumps window messages on the calling thread,
because the plugin's child window sends messages to its parent. Call these two methods and
`fit_editor` on the app's UI thread. `EditorFit` carries the window's scale and the largest editor
that fits its monitor, so the host can tell the plugin the scale (VST3 `setContentScaleFactor`, CLAP
`set_scale`) and ask a resizable editor to fit. The host exe's manifest makes the process per-monitor
DPI aware (V2) before any plugin loads.

`Remote` (from `Plugin::remote()`) makes the same control calls while another thread owns the
`Plugin`. `p.values()` reads every value in one call. `host.poll_notice_for(inst)` gives one
plugin's notices from a shared host. `Plugin` is `Send`.

## The engine adapter

The adapter is the `editor/plugdev` crate (`music-plugdev`). It depends on `engine` and
`plughost`, so neither of those depends on the other.

```rust
let (device, mut handle) = PluginDevice::launch(host_opts, PluginRef::vst3(path), DeviceOptions::default())?;
node.instrument = Some(DeviceSlot::boxed(id, Box::new(device)));  // the engine owns the device
// control side, on the UI timer:
for n in handle.poll() { .. }   // Crashed, Stalled, LatencyChanged, PrepareFailed, ParamsChanged, ..
handle.edits(|e| ..);           // the plugin's own edits: Begin, Value { plain, normalized }, End
handle.value(id); handle.param_text(id, plain)?; handle.to_plain(id, n); handle.to_normalized(id, p);
handle.save_state()?; handle.load_state(&bytes)?;   // while playing, through the pipe
handle.open_editor(hwnd, fit)?; handle.fit_editor(fit)?; handle.close_editor()?;
handle.restart(None)?;          // after a crash: last saved state, prepared, editor reopened
handle.stats(); handle.latency(); handle.last_error(); handle.remote();
```

| `Device` | What the adapter does |
| --- | --- |
| `info`, `params` | Cached at load. Plain values are `min..max` from the plugin. A VST3 parameter with n steps becomes `steps: Some(n + 1)`. Read-only parameters are listed but ignore writes. |
| `prepare` | Prepares the plugin. On an error it outputs silence and sends `PrepareFailed`. Values the plugin dropped while activating are sent again (Surge XT Effects drops them). |
| `process` | RT-safe, proven by `tests/rt_alloc.rs`. Notes, set values, expression and automation go out at their exact frames, sorted: note-offs, then values, then channel events (bend, CC, pressure), then note-ons, then per-note events. A missed deadline, a busy plugin, or a dead host gives silence and a count in `stats()`. |
| Expression events | Mapped one to one to the client's `EventKind`s (see "Expression events" above). Per-note events carry the engine's note id. |
| Automation lanes | Thinned to points: a change of 1/1024 of the range at least 32 frames apart, any jump of 1/64 at once, and the exact end value when the lane goes flat. Stepped parameters send every change. |
| `Event::AllNotesOff` | Note-offs for the held notes, so effect tails ring on, and sustain up (CC 64 = 0) on each channel whose pedal is down. |
| `param(id)` | A value cache, filled from `set_param`, events, automation and the plugin's own edits. |
| `latency`, `tail` | From the plugin. A latency change sends `LatencyChanged`. Call `engine.set_device_latency(id, n)`, then submit the spec again, keeping the device. |
| `save_state`, `load_state` | Through the pipe. The handle keeps the last saved state for `restart`. |

A crash or a hang never stops the engine. The plugin's slot goes silent, and the handle reports
`Crashed { exit_code }` or `Stalled { missed }`. `restart` starts a new host, loads the last
saved state, and prepares the plugin at the engine's sample rate and block size. A restart
kills every plugin that shares the host.
`recover` is the restart the live player uses: the last state, then the values the device had
before the crash (from the value cache), set before the plugin plays again. It doesn't reopen the
editor; the window that showed it opens it again.

`PluginRegistry::scan(cache, extra, opts)` turns scanner results into entries with an id
(`vst3:<class id>` or `clap:<plugin id>`), name, vendor, version, kind, category, format, path,
and buses. `PluginEntry::plugin_ref()` loads one.

The built-in `internal:delay` test plugin has a `Delay` parameter (0 to 1024 frames). Changing
it changes the plugin's latency while it plays.

## Sound test

The `instruments` search and the notes after its results come from a test of each sound: every
preset of an instrument plugin, its default sound, and every sampled instrument. The test plays
notes on the plugin in its own host process, offline at 48 kHz, and opens no window. The code is
`editor/songrender/src/sound_test.rs` (the notes and what they measure, with no plugin in it) and
the "sound test" part of `editor/songrender/src/plugins.rs` (the plugin, the kept results).

**What one test does**, in order:

1. Plays keys until one sounds. A sampled instrument's catalogue keys come first, then keys 60,
   48, 72, 36, 84, 67 and 40, and every second try all 128 keys, so an instrument that plays
   only a few keys is found. A sound that starts late is held for 2 s.
2. Waits until the sound has ended (1 s under 1% of the loudest note), or resets the plugin
   after 10 s. Every later note is played into quiet, so the tail of one note never counts as
   the next.
3. Holds one note for 3 s: the catalogue's test note, else key 60, else the first key heard.
   Tone, attack, sustain, fade time, average pitch and noise come from this note. It also sets
   what a key must do to count as playing. The key gets twice the time this note took to
   become audible and 53 ms more, at least 160 ms. In that time it must reach 3% of the level
   this note reached, and at least 0.001 of full scale.
4. Finds the highest key that plays, from 127 down, four keys at a time and then one by one.
5. Plays up to three more notes of 1 s on keys around the held one for the pitch.
6. Finds the lowest key that plays, from 0 up.

`low` and `high` are the lowest and highest keys that play. A sound whose tail never ends (a
drone, an endless echo) can't have its notes told apart: its range is kept as 0 to 127 and its
pitch is left open.

Some sounds come up more slowly on some keys than on the held one (a slow pad on its low keys).
Two checks keep those keys in the range. When keys that didn't count leave a sound behind, the
search starts again from quiet with twice the time for a key. And the four keys just past each
end of the range are held for 2 s: when they sound, the search runs again the same way.

**Pitch.** Each of the up to four notes gets one of: one pitch, more than one pitch (a chord, or a
pitch that steps as in an arpeggio or sequence), noise, or not clear. The result for the sound is
conservative:

| `pitch` | When | `off_semis`, `off_cents` |
| --- | --- | --- |
| `follows` | Every note has one pitch, the same distance from its key (within 0.35 semitones). | The distance: whole semitones, and cents from −50 to 50. |
| `fixed` | Every note has the same pitch (a drum). | 0 |
| `many` | At least two notes have more than one pitch and none has one. | 0 |
| `none` | Every note is noise. | 0 |
| `""` | Anything else: the notes disagree or aren't clear. | 0 |

Patches that move on their own clock (a free-running LFO, a sequence) can give `""` in one test
and a result in the next. They don't give a wrong result in the real-plugin tests.

**Kept results** are in `<tools>/cache/sound_checks.json`, one entry per sound under
`<plugin id>|<version>|preset:<name>` and under `<plugin id>|<version>|state:<hash of the state>`:

| Entry | Means |
| --- | --- |
| `{"test": 2, "sounds": true, ...}` | Tested. The fields are those of `SoundFacts` in `editor/model/src/seams.rs`. |
| `{"test": 2, "sounds": false, ...}` | Silent: broken audio, or no sound in three tests (`"tries": 3`). |
| `{"test": 2, "not_loaded": n}` | No sound within the wait in `n` tests. Not a result: the sound is tested again. |
| No `"test": 2` | A result of the test before this one. It counts as not tested and is replaced when the sound is tested. Nothing is deleted. |
| `{"load_ms": n, "probed": true}` | Only the load time, measured for a render (see below). |

**Not loaded and silent are different.** A test waits for the first sound: four times the
slowest load among the plugin's kept results, at least 5 s and at most 15 s (15 s while fewer
than five results are kept). A sound that stays quiet that long is kept as not loaded. The
background tests try it again, each time with twice the wait, and after the third test without
a sound it is kept as silent. The search doesn't wait again for a sound that is kept as not
loaded.

**The background tests** (`editor/core/src/sound_prep.rs`) run in the editor while it isn't
playing, recording or running an agent turn. They start at launch, after a plugin scan, when
kept results are dropped, and every 5 minutes while sounds wait to be tested again. When three
sounds of one plugin in a row don't load, the rest of its sounds go to the end of the run, so
the other plugins aren't held up; none are given up.

**Commands:**

| Command | Does |
| --- | --- |
| `plugins "<name>" test "<preset>" ...` | Tests those sounds now, whatever is kept, with the longest wait, and shows the result. |
| `plugins "<name>" test` | Drops the plugin's kept results. The background tests then test all its sounds again. |

Loading a preset that is kept as silent (`track set <t> instrument=plugin:... preset=`,
`fx <t> set instrument preset=`) adds a line that says so.

**In a render** a plugin still loading its samples plays silence, so the render waits for the
kept load time of the sound. With none kept, a second copy of the plugin plays keys until one
sounds, which takes the load time itself, and that time is kept. A render never runs a whole
sound test.

**Testing every sound again.** Results of the old test count as not tested, so the editor
tests every sound again in the background the first time it runs with this test. To do it
without the editor, close the editor and run:

```
cargo build -p music-plughost
cargo test -p music-editor-core --test sound_tests_all -- --ignored --nocapture
```

It uses the editor's settings and writes the same file. A stopped run carries on where it
stopped. `AGAIN=1` drops every kept result first. It prints each sound that failed, was silent
or didn't load in time. On this PC it takes 9 minutes for Surge XT and sfizz, and about 20
minutes with the BBC Symphony Orchestra (an estimate, see below).

**Measured** on this PC on 2026-11-10, results kept in a scratch folder:

| What | Before | Now |
| --- | --- | --- |
| A Surge XT preset that sounds | 0.28–0.42 s | 0.40–1.03 s, 0.64 s on average (31 presets) |
| A Surge XT preset with no sound | 15.4 s, kept as silent | 5.4 s, then 10 s and 20 s in later runs, then kept as silent |
| An sfizz instrument | 0.84–1.18 s | 1.0–2.4 s, 1.67 s on average; four with long tails 2.8–3.7 s |
| An sfizz instrument on keys the old test didn't try | 16 s, kept as silent | 1.0–1.7 s, sounds |
| Every sound of Surge XT and sfizz (610 and 43) | Not measured; about 7 minutes from the times above | 7.4 minutes for the first run (0.68 s a sound), 9.1 minutes with the two later runs for three presets that stayed silent (`Vocoder/Noise`, `Vocoder/Pop`, `Vocoder/Solo`, which need an audio input) |

A test now plays about 16 s of audio for a synth: the first sound, then nine or more notes that
each wait at least 1 s for quiet. The old test played fewer and shorter notes and didn't wait
between them, which is why it counted notes that were the tail of the note before, missed keys,
and measured no pitch. The time goes to what the result needs: the two edges of the range (128
keys, four at a time), a held note of 3 s, and three more notes of 1 s for the pitch.

Results with the real plugins (`songrender/tests/real_sound_test.rs`):

| Sound | Result |
| --- | --- |
| sfizz `upright_piano`, `grand_piano`, `upright_bass`, `xylophone`, `glockenspiel` | The range is the catalogue's to the key: 9–121, 10–116, 16–71, 55–120, 67–120. `glockenspiel` is 30 cents sharp. |
| sfizz `drumkit`, `swirly_cajon`, `swirly_cowbell`, `swirly_bongos`, `swirly_djembe`, `swirly_darbouka` | All sound, on their catalogue keys: 36–82, 35, 66, 69–71, 65, 70. The old test kept all six as silent. |
| Surge XT `Basses/Attacky`, `Basses/FM Bass 1` | 24 semitones below the key, as their oscillator and scene octaves say. |
| Surge XT `Leads/Cray`, `Leads/Resofest 1` | 12 semitones below the key. |
| Surge XT `Brass/Buggy Brass`, `Polysynths/Ruler`, `Keys/EP 1` | On the key. |
| Surge XT `Chords/Minor 7`, `Chords/Maj-Min Saw`, `Chords/Tek Stab`, `Sequences/Bell Seq` | More than one pitch on a key. `Chords/Tek Stab` and `Sequences/Bell Seq` are left open in some tests. |
| Surge XT `Pads/Moody Statement` (audible after 0.07 s on key 60, later on low keys) | 0–127 in four tests. |

In the run over every sound, 606 of Surge XT's 609 presets sound, and all 43 sfizz instruments.
Surge XT plays every key: 598 presets have the range 0–127, and eight stop short at one end
(`FX/Fry's Holophoner` 0–102, `Leads/Talky 1 MW` 0–107, `Keys/Circus 2` 0–120, `Keys/Circus 1`
0–121, `Pads/Harmonic Sweep` 4–127, and three at 0–126). The pitch of the 606: 472 `follows`
(198 on the key, 214 an octave below, 43 two octaves below, 13 an octave or two above, 4 on
other intervals), 12 `many`, 5 `none`, 2 `fixed`, 115 left open.

Surge XT's process sometimes ends as a preset loads: one or two of the 653 sounds failed that
way in each of two earlier runs. The test now runs once more in a new process, and the last
run had no failure.

Six BBC Symphony Orchestra patches were tested: 1.0–2.1 s for each of the five that sound. The
other 462 weren't timed. At 1.3 s a sound they take about 10 minutes, so about 20 minutes for
all 1,121 sounds on this PC. A patch with no sound adds 5 s to the first run, then 10 s and
20 s in later runs.

## Measured

Measured on this PC on 2026-11-06, with tests built by the workspace test profile
(`opt-level 2`).

**Real plugins:**

| Plugin | Start, load, prepare | Parameters | Note A4 | Other checks |
| --- | --- | --- | --- | --- |
| Surge XT 1.3.4 VST3 | 0.26 s (3.5 s the first time after boot) | 2855 | 440.08 Hz, rms 0.080 | Octave +1 gives 879.83 Hz. Global Volume automation to 0 gives −46 dB. The restored state sounds like the saved one and saves the same bytes again. Reset silences a held note. |
| Surge XT 1.3.4 CLAP | 0.28 s | 775 | 440.08 Hz, rms 0.080 | Same checks as VST3, all pass. |
| sfizz 1.2.3 VST3 | 0.5 s | 543 | 440.07 Hz | A test SFZ loads through the state. Volume 0 gives −60 dB. The state restores in a fresh instance. |

Surge XT's VST3 has more parameters because its JUCE wrapper adds a MIDI CC parameter for each
channel and controller.

Both Surge XT editors open at 1597 × 995 in about 0.3 s, as a child of an app window on the left
monitor. Neither process takes focus. The tests save a screenshot to `reports/plughost/`.

**Latency and CPU** at 96 kHz with 256-sample blocks (2667 µs budget), 4000 blocks paced at the
block rate:

| Plugin | Missed | Round trip median | p99 | Max | In plugin | Host overhead | Client CPU | Host CPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Test sine | 0 | 45.8 µs | 77.3 µs | 2210 µs | 20.1 µs | 25.8 µs | 29.0 µs | 39.6 µs |
| Surge XT VST3 | 0 | 109.6 µs | 190.5 µs | 402 µs | 85.1 µs | 24.6 µs | 29.0 µs | 107.9 µs |
| Surge XT CLAP | 0 | 126.9 µs | 208.4 µs | 367 µs | 98.6 µs | 27.6 µs | 29.6 µs | 122.2 µs |
| sfizz VST3 | 0 | 84.1 µs | 197.2 µs | 2290 µs | 61.4 µs | 22.9 µs | 29.3 µs | 93.1 µs |

All values are per block. Host overhead is the round trip minus the time spent in the plugin.
Client CPU includes the 20 µs spin. Set `Plugin::spin` to zero to save CPU and add wake-up time.
Rare maximums near 2.2 ms come from Windows scheduling and still fit the budget.

**The adapter** with Surge XT 1.3.4 into Surge XT Effects (EQ), 48 kHz, 256-frame blocks,
offline render unless noted:

| Check | Result |
| --- | --- |
| A4 note, VST3 and CLAP | 440.08 Hz (+0.31 cents), rms 0.080, 0 missed blocks. A 2 s render takes 30–80 ms. |
| Two renders, fresh instances | Bit-identical, once Surge's oscillator restarts its phase on each note (`A Osc 1 Retrigger`). With the init patch's random start phase, renders differ from frame 10. |
| Octave +1 automated at frame 19300 | Pitch 440.08 → 879.82 Hz. The render changes at 19200 (VST3, 256-frame blocks), 19296 (VST3 at 32-frame blocks, and CLAP). |
| Global Volume to 0 at frame 36077 | −46 dB. The render changes at 35840 (VST3, 256-frame blocks), 36064 (VST3 at 32-frame blocks, and CLAP). |
| Pitch bend, Surge XT alone (bend range 2 semitones) | Bend +1: 493.65 Hz (want 493.88, −0.8 cents). Bend −0.5: 415.24 Hz (want 415.30, −0.3 cents). The same in VST3 (through `IMidiMapping`) and CLAP (MIDI). |
| Note expression tuning +7 | CLAP: 658.57 Hz (want 659.26, −1.8 cents). VST3: dropped, 439.75 Hz; Surge XT's VST3 lists no note expressions. |
| State round trip | 50 400 bytes. The restored instance renders the same samples and saves the same bytes. |
| Delay compensation, EQ + `internal:delay` at 300 frames | Graph latency 300. The wet click lands on the dry click's frame, correlation 1.0000. |
| Host killed while the engine plays | The plugin's slot is silent from the next block, the built-in synth plays on, `Crashed` arrives at once. `restart` takes 0.16–0.17 s and plays at the same level (±0.00 dB) and pitch. |

Surge XT applies a parameter change at the start of the host block it arrives in (VST3) or at
the start of its own 32-frame step (CLAP). The adapter sends the change at its exact frame, which
`tests/internal.rs` checks with the test plugin.

**Scan** of this PC: seven files, all `Ok`. They are BBC Symphony Orchestra and Splice
INSTRUMENT (VST3), plus Surge XT and Surge XT Effects (VST3 and CLAP) and sfizz (VST3, two
plugins). A first scan takes 1.8–2.8 s. A rescan with nothing changed takes 0.1 s. The scanner
tests also check a broken DLL (`Failed`), a crash (`Crashed`, `0xc0000005`), and a hang
(`TimedOut` at the 2 s limit).

## Tests

| Test file | Covers | Run |
| --- | --- | --- |
| Unit tests in `src/protocol.rs` and `src/shm.rs` | Frames, buses, shared-memory layout, ring | `cargo test -p music-plughost --lib` |
| Unit tests in `src/host/clap.rs` and `src/host/vst3.rs` | MIDI bytes for bend, CC and pressure; CLAP and VST3 note expression values | `cargo test -p music-plughost --bins` |
| `tests/internal.rs` | Client, protocol, crash, hang, restart, reset, shared host, pitch bend and note tuning, clamped values (built-in test plugins) | `cargo test -p music-plughost --test internal` |
| `tests/scanner.rs` | Scanner, cache, crash and time limit; `scan_this_pc` is ignored | `cargo test -p music-plughost --test scanner` |
| `tests/real_plugins.rs` | Surge XT VST3 and CLAP, sfizz VST3, editors, latency bench (all ignored) | `cargo test -p music-plughost --test real_plugins -- --ignored --test-threads 1` |

The adapter's tests are in `editor/plugdev`:

| Test file | Covers | Run |
| --- | --- | --- |
| Unit tests in `src/convert.rs`, `src/thin.rs`, `src/registry.rs` | Plain and normalized values, thinning, registry | `cargo test -p music-plugdev --lib` |
| `tests/internal.rs` | Notes, sample-accurate automation, value cache, plugin edits, delay compensation, latency change while playing, hang, crash, restart, state, control points and live expression events (built-in test plugins) | `cargo test -p music-plugdev --test internal` |
| `tests/rt_alloc.rs` | No heap use on audio threads, crash, restart and expression events included | `cargo test -p music-plugdev --features rt-check --test rt_alloc` |
| `tests/real_plugins.rs` | Surge XT into Surge XT Effects: pitch, automation timing, bit-identical renders, state, delay compensation, killed host; Surge XT pitch bend and note tuning (all ignored) | `cargo test -p music-plugdev --test real_plugins -- --ignored --test-threads 1` |

The sound test's tests:

| Test file | Covers | Run |
| --- | --- | --- |
| Unit tests in `songrender/src/sound_test.rs` | Pitch, fade and noise of synthesized notes; the range, late loads, slow sounds, gaps, echoes and drones with a fake instrument | `cargo test -p music-songrender --lib sound_test` |
| `songrender/tests/real_sound_test.rs` | Surge XT patches with a known pitch, the sampled drum instruments, sampled ranges against the catalogue, time per sound (all ignored; a scratch folder holds the results) | `cargo test -p music-songrender --test real_sound_test -- --ignored --test-threads 1 --nocapture` |
| Unit tests in `core/src/sound_prep.rs` | The background tests: order, kept results, failures, sounds that didn't load, the pause while busy | `cargo test -p music-editor-core --lib sound_prep` |
| `core/tests/sound_tests_all.rs` | Tests every installed sound without the editor (ignored; writes the real kept results) | `cargo test -p music-editor-core --test sound_tests_all -- --ignored --nocapture` |
| `model/tests/plugins.rs` | `plugins "<name>" test` and the line for a silent preset | `cargo test -p music-model --test plugins` |

The real-time tests in `plugdev/tests/internal.rs` run unpaced, so one late block would make
the following blocks miss too. Tests that check behavior rather than timing use a 250 ms
deadline (`PATIENT`); the hang test uses 100 ms and checks that only one block waits for it.
The tests assert that no block was missed where they judge levels or silence. Ten runs of the
suite passed with every core loaded at normal priority.
