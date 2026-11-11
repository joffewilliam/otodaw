# Recording

Recording is the `editor/recording` crate (`music-recording`, library name `recording`). It
records audio and MIDI against the engine's timeline and adds the devices a recording session
needs: a metronome, input monitoring and live MIDI thru. Audio and MIDI recording are wired into
the app ([In the app](#in-the-app)).

Status: crate on `main` since 2026-11-06; audio in the app since 2026-11-07
(`feat/recording-app`); MIDI in the app on branch `feat/midi-app`, 2026-11-07 (T15). Everything that does not need hardware has automated tests. One ignored test uses
the real default input (see [Tests](#tests)).

## What the crate does

- Lists the sound inputs and opens one at the engine's sample rate. If the device runs at
  another rate, the resampler in `editor/engine` (`engine::resample`) converts: a streaming
  Kaiser-windowed sinc, flat within 0.1 dB to 20 kHz and about 100 dB down. `editor/core`
  re-exports it, together with the limiter and the loudness meter.
- Writes takes as 24-bit or 32-bit float WAV files from a writer thread. The input callback
  pushes into a lock-free ring and does not allocate.
- Places each take on the timeline with latency compensation: device input latency, output
  latency, and a manual offset. A loopback measurement finds the round trip.
- Punch in and out, loop recording with one take per pass, and count-in bars.
- A metronome, an input monitor and a live MIDI thru, each an engine `Device`.
- MIDI input (`midir`): note on and off with velocity, pitch bend, controllers, sustain. Notes
  record into note clips in the song model's format. Quantize on record is off by default.
- MIDI learn: map a controller (port, channel, number) to any engine parameter, with soft
  takeover, saved as TOML.

## Modules

| Module | Contents |
| --- | --- |
| `stream` | `list_input_devices`, `InputOptions`, `InputStream`: the cpal input on its own thread. |
| `input` | `InputProcessor`, `ChannelMap`: channel pick, resample, split into capture and monitor rings. The input callback runs this. |
| `ring` | Lock-free frame ring with gap markers. An overrun drops frames, marks where, and never blocks. |
| `writer` | `WriterCore` (the logic, no thread), `WriterThread`, `WavFormat`, `read_take`, `trim_wav`. |
| `clock` | `OutputSync`, `SyncReader`, `now_ns`: ties the input stream to the engine position. |
| `latency` | `LatencyState`: device, output, round-trip and manual latency. |
| `session` | `Recorder`, `RecordPlan`, `Take`, `RecorderEvent`: starts, punches, loops and stops takes. |
| `loopback` | `LoopbackProbe` (a `Device`), `LoopbackRun`: measures the round trip. |
| `metronome` | `Metronome` (a `Device`). |
| `monitor` | `InputMonitor` (a `Device`). |
| `midi` | `MidiMessage`, `MidiEvent`, `MidiInput`, `list_input_ports`: the port and its time-stamped queues. |
| `timeline` | `MidiClock`, `Resolved`: turns a MIDI time stamp into a timeline frame. |
| `midi_record` | `MidiRecorder`, `MidiTake`, `MidiOptions`, `Quantize`: records note clips. |
| `notetext` | `to_note_text`: writes a `MidiTake` as the song model's note text. |
| `thru` | `Thru`: wraps an instrument so a keyboard plays it. |
| `learn` | `MidiLearn`, `Binding`: controller to parameter map. |
| `sim` | `SimDevice`: a simulated sound card with a loopback cable. Used by the tests. |

## How the app wires it in

Create everything on the control thread, then move the audio-thread parts into the callbacks.

### Audio

1. Open the input.

   ```rust
   let latency = LatencyState::new(engine_rate as f64);
   let mut opts = InputOptions::new(engine_rate);   // device: None is the default input
   let mut input = InputStream::open(&opts, latency.clone())?;
   ```

   `input.info` reports the device, its rate and its channel count. `InputOptions` also takes
   a `ChannelMap` (`Mono(n)` or `Stereo { left, right }`), a buffer size and the ring length
   (10 s by default).

2. Pair the input with the output. `sync` returns the end for the output callback and the end
   for the recorder. Pass the engine's block size (`EngineConfig::block`).

   ```rust
   let (mut ticks, reader) = input.sync(engine_block);
   ```

   Call `ticks.tick(&shared, frames)` in the output callback right after `AudioSide::process*`
   fills the buffer. It pushes 40 bytes into a lock-free queue and does nothing else. Call
   `ticks.tap(capacity)` before `ticks` moves to the audio thread if a `MidiClock` needs a second
   reader.

3. Build the recorder and the devices.

   ```rust
   let mut rec = Recorder::new(engine_rate, input.capture.take().unwrap(), reader, latency.clone());
   let monitor = InputMonitor::new(input.monitor.take().unwrap(), prime, window);
   let metro = Metronome::new(tempo.clone());
   ```

   `monitor` and `metro` are instruments: put each on its own track in the graph and drive it
   with `Engine::set_param`. `prime` is the monitor's delay in frames; `window` is how far the
   two clocks may drift before the monitor skips ahead. Neither makes a click: a start fades in
   over 1 ms, a skip crossfades from the old place to the new one over 1 ms, and the monitor
   stops 1 ms before the ring runs dry, fading out over the last frames it has.

4. Record.

   ```rust
   let plan = RecordPlan::from_bars(&tempo, 5, Some((5, 8)), None, 1, &folder, "vocal")
       .format(WavFormat::Int24)
       .mono(true);
   rec.start(&mut engine, plan, Some(metro_id));
   // On a timer, about every 20 ms:
   for event in rec.poll() { /* TakeStarted, PunchedOut, TakeFinished(take), Interrupted, Failed */ }
   rec.stop(&mut engine);
   ```

   `start` seeks the transport, arms the take, sets the metronome's count-in end and plays.
   `poll` returns events; `TakeFinished` carries the `Take` (path, timeline start, frames,
   latency used, and whether the input lost frames). `rec.takes()` lists all takes and
   `rec.discard_take(id)` forgets one. `RecordPlan::from_frames` takes frame positions instead
   of bars.

   - **Punch.** `punch_bars` is the first and last bar, both included. The take covers only
     that range, and `PunchedOut` fires at the end.
   - **Loop.** `loop_bars` makes the engine loop and writes one take per pass (`Take::pass`).
   - **Count-in.** `count_in_bars` starts the transport that many bars early. The metronome
     clicks during the count-in; with `PARAM_COUNT_IN_ONLY` on it stops at the start. The take
     holds none of the count-in.

5. Measure the round trip. Connect an output to an input with a cable (or route one in the
   driver), put a `LoopbackProbe` device in the graph, then:

   ```rust
   let mut run = LoopbackRun::start(&mut rec, &mut engine, &tempo, probe_id, 0, &folder);
   // On a timer: Some(result) when done. On success the latency state holds the round trip.
   if let Some(result) = run.poll(&mut rec) { /* Ok(LatencyMeasurement) or Err(text) */ }
   ```

   The probe is a 20 ms chirp from 500 Hz to 16 kHz. The measurement finds it in the capture, so it includes
   the device latency and the pairing offset together. Set the manual offset with
   `latency.set_manual_frames` or `set_manual_ms`. The recorder reads the latency when a take
   starts and stores the value on the take (`Take::latency_frames`).

### MIDI

1. List and open a port. `MidiInput::open_by_name` matches part of the name.

   ```rust
   let ports = list_input_ports()?;
   let mut midi = MidiInput::open(0, 0, 4096)?;   // port index, port number, queue size
   let live = midi.take_live();                   // for Thru, on the audio thread
   ```

   `midi.events` is the control-thread queue. Both queues are lock-free and drop (and count)
   messages when full: `midi.stats`.

2. Record notes.

   ```rust
   let clock = MidiClock::new(ticks_tap, engine_rate);        // a tap from OutputSync::tap
   let mut midi_rec = MidiRecorder::new(clock, latency.clone(), tempo.clone());
   midi_rec.arm(&plan);                                       // the same RecordPlan as the audio
   // On a timer:
   for event in midi_rec.poll(&mut midi.events) { /* TakeFinished(MidiTake), PunchedOut */ }
   midi_rec.finish(&mut midi.events, end_frame);              // at stop
   ```

   A `MidiTake` holds an `engine::NoteClip` (frames from the clip start), plus bends,
   controllers and pedal changes. Set `MidiOptions` with `set_options`: `quantize` (off by
   default), `offset_frames`, `record_controllers` and `channel`.

3. Export to the song model. `to_note_text(&take, &ctx)` writes one note text per voice, using
   the song's key, the clip's octave and a grid from `TOKENS_PER_BAR`. It reports how far it
   moved notes (`max_snap_beats`), how many notes fall outside the scale and how many it dropped.

4. Play a keyboard through an instrument. Wrap the instrument with `Thru::new(instrument,
   live)` before you add it to the graph. Pitch bend, controllers and pressure reach the
   instrument as engine events. To send pitch bend to an instrument parameter instead, use
   `.bend(BendTarget { param, min, max })`. `Thru` adds the parameters
   `PARAM_ON`, `PARAM_CHANNEL` and `PARAM_TRANSPOSE`.

5. MIDI learn.

   ```rust
   let mut learn = MidiLearn::new();
   learn.learn(device_id, param_id, min, max);       // the next controller binds to this parameter
   // For each control-thread message:
   let handled = learn.handle(&port_name, &message, &mut |dev, p| engine_value(dev, p));
   for c in handled.changes { engine.set_param(c.device, c.param, c.value); }
   // When the app changes a bound parameter itself:
   learn.note_param_set(device_id, param_id, value);
   learn.save(&path)?;   // MidiLearn::load(&path)?
   ```

   A binding has `pickup` on by default: after you load a project or move the parameter in the
   app, the knob has no effect until it passes through the parameter's value (within 2%). The
   binding then follows the knob. The file has a `version` and one `[[binding]]` table per
   mapping.

## In the app

`editor/core/src/recording.rs` ties the crate to the live player; `editor/src-tauri/src/record.rs`
has the window's commands; docs/editor.md, part 11 "Recording", has the panel.

- **Output callback.** `playback::Port` owns an `AudioHook`. After the engine fills a block it
  ticks the open input's `OutputSync`; the device callback (`src-tauri/src/audio.rs`) passes the
  time from the callback to the speakers to `MixerPort::note_output`, which sets the output
  latency. `Player::rec_hook` (`HookControl`) hands the hook a new input's clock through a
  lock-free queue; the old one goes back to the control thread to be freed there.
- **Graph.** With an input open, `Player::map_now` adds two nodes after the song's
  (`GraphParts::add_nodes`): the metronome (`METRO_DEV`, made again when the BPM changes) and
  the input monitor (`MONITOR_DEV`, made again for each new input). Both go to the master.
- **Sessions.** `Controller` runs one session at a time. `start` calls `Recorder::start` on the
  player's engine (`Player::with_engine`); the files are `<track>_rec<n>_take001.wav`, 24-bit (mono for one input channel, stereo for two),
  in the project's `samples` folder, with `n` the first number no file there uses. `poll` (every
  20 ms on the `recording` thread) collects the takes; when the session is over and every file
  is complete it returns `Event::Finished`. The window's loop goes back on the engine
  (`Player::restore_loop`).
- **Into the song.** `take_lines` writes one batch: `sample <name> "samples/<file>"` and
  `clip <track> <bar:beat> <name> beats=<n> fade_in=0ms fade_out=0ms` for each take, earlier
  loop passes `mute`, and `track add` first when the track is new. `record.rs` runs it through
  `projects::edit_lines`, the hand-edit session, and the command layer
  saves the song. If the batch fails, the files are deleted and the panel shows the error.
- **Cancel.** `Controller::cancel` stops the transport, discards every take of the session and
  deletes its files once the writer has closed them. The song is not touched.
- **No setup.** `record::start_pass` (the panel's Record and the agent's `record` tool) opens
  the last set input, at first the default on channel 1, when none is open or the open one has
  stopped sending. `take_lines` adds a track the song doesn't have yet, in the take's batch.
  `record::add_takes` also writes a line to the changes log (`recording::log_takes`), so an agent's
  `changes` says `new recorded take on track <name> at bar <place>, <n> s, sample <name>`.
- **Stopping.** A transport stop before the take has begun (in the count-in, or before a punch)
  ends the session with no take; the recorder does not stay armed.
- **Failures.** `open_input` turns a blocked device into a message that names Windows privacy
  settings. An input that sends nothing for 1 s (`STALL`) during a session ends it:
  the recorder and its writer are dropped (that closes the files), the session's files are
  deleted, and `Event::Failed` says the device stopped. The transport is not touched, so
  playback goes on. A session whose files are not complete 10 s after it ended fails the same
  way.
- **Latency.** A take uses the device's reported input latency (from the input callback's time
  stamps), the output latency (from the output callback's) and the panel's offset. A loopback
  measurement (`LoopbackRun`) is in the crate and its sim tests, but the app has no button for
  it yet: it plays a chirp through the speakers and needs a cable from an output to the input.

### MIDI in the app

`editor/core/src/midi.rs` ties the MIDI parts to the live player; `editor/src-tauri/src/midi.rs`
has the window's commands; `editor/src/recording/midi.ts` adds the MIDI rows to the recording
panel.

- **Input.** The panel's MIDI input list is the ports `midir` sees (`midi_ports`). The pick is
  saved in `midi.toml` beside `settings.toml` (`MidiFile`, key `input`) and opens again at the
  next start. A saved port that is not plugged in leaves the input closed and the panel says
  "<name> is not connected." The poll thread reads the port list once a second; a port that
  goes away closes the input, releases the notes thru is playing, ends a take where it is (its
  notes are kept) and says "<name> was disconnected." The transport is not touched.
- **Clock.** The MIDI clock has its own slot in `AudioHook` (`HookControl::set_midi`): an
  `OutputSync` with no input stream, ticked after each engine block. So MIDI recording works
  without a sound input open. Its `LatencyState` gets the output latency from the callback.
- **Thru.** "Keyboard plays the track" arms the picked track when it plays an instrument
  (built-in or plugin). `MidiController::poll` runs every 2 ms on the `midi` thread and turns
  each message into an engine event for the track's instrument (`Player::instrument_device`,
  `Player::send_event`): note on and off with velocity and note ids, pitch bend, controllers
  (sustain included; the instrument holds the notes), channel and poly pressure. It plays at
  the start of the next engine block. Disarming, a new instrument on the track or a lost port
  sends note offs for the held notes, sustain up and bend to rest.
- **Takes.** Record on a track that plays an instrument, with a MIDI input open, records MIDI
  instead of sound (`midi_start`). It seeks, loops, plays and counts in as an audio take.
  `MidiRecorder` keeps the time each note was played (quantize is off), its velocity, and a
  sustained note's length to the pedal up; overlapping notes stay apart. At the end,
  `midi::take_lines` writes one `clip <track> <bar> notes "<text>" beats=<n> [octave=<o>]`
  command per take (velocity as `v` marks, overlapping notes as `;` voices, places at 1/48
  beat, the finest the note text holds). Loop passes each make a take; earlier passes are
  muted clips under the last. The commands go through `projects::edit_lines`, so a take is one
  undo step and the song is saved.
- **MIDI learn.** Pick a control in the panel's MIDI learn list (the track's volume or pan, a value
  of its built-in instrument, or a value of an effect or hosted plugin on the track; right-click
  on a fader, pan, rack knob or instrument slider learns it too), press Learn and move a knob. `midi.toml` keeps each mapping as
  port, channel, controller, track and control name (not engine ids), so it survives a restart.
  Soft takeover is on: the knob does nothing until it reaches the song's value. A move plays at
  once (volume through the fader preview, an instrument value through `Engine::set_param`) and
  goes into the song (`track set <t> vol=`, `fx <t> set instrument <name>=`) after the knob
  rests for 400 ms (an effect value is heard when it rests). With automation record on, a learned
  control writes its lane while it moves. A learned controller does not reach the instrument.
- **MIDI files.** Import MIDI file reads a Standard MIDI File (format 0 or 1, our own reader in
  `midi::read_mid`, no new dependency) and adds every note, from every track and channel, to
  the picked track as one note clip from the playhead's bar, through the same command path.
  The file's beats become song beats; its tempo is not used.

The output callback's part does not allocate or lock: `editor/core/tests/live_rt_alloc.rs`
runs the port with an input clock and a MIDI clock in the hook, and the MIDI port callback,
inside the allocation counter.

### Takes and comping

The passes of a loop recording are takes of one range. The song file marks them: each clip has
`take_group` (the session, `<track>_rec<n>`; for MIDI `<track>_midi<n>`) and `take` (1, 2, ... in the
order played). A session with one take has neither key. The keys change no sound; the last pass
plays and the earlier ones are muted, as before.

- **Pick.** `clip take <track> <group> <take>` plays that take over the whole range and mutes the
  others. One undo step.
- **Comp.** `clip take <track> <group> <take> <from> to <to>` cuts every take at both places (the
  `clip split` rules, so a note clip splits its notes), then plays that take between them and
  mutes the others there. Pieces keep `take_group` and `take`, so the next comp, or a pick of one
  take, works on the pieces. The result is plain clips and mutes, so the engine plays it the same
  live and offline. Where audio pieces of different takes meet, both get a 5 ms fade so the cut does
  not click; pieces of one take have no fade at their joins.
- **In the app.** Right-click a track's name and choose Takes. Each take is a line (a check
  marks the one that plays the whole range). With a time selection (ruler drag), each take also has
  a line "in selection" that comps those bars.

### Checking the app with no microphone

`MUSIC_EDITOR_TEST_INPUT` replaces the sound device (`open_input`, `input_devices`). `tone` sends
a steady 220 Hz voice-like tone, `stall` sends it for 1.5 s and then nothing, `none` has no device,
`denied` refuses as a device Windows has blocked does. Unset, the app uses the real devices.

## Latency and timing

The engine's audible position is the position of the frame the speakers play now. The input
stream counts the frames it has received. Each output callback records the pair (position,
frames received) and a time stamp. For any timeline frame, the matching input frame is the
received count minus the distance from that frame to the position.

- **Pairing.** The recorder uses the median over the last 2 s of ticks, so a late callback
  does not move a take. A take starts after 1 s of ticks.
- **Latency.** A take's start in the input stream is shifted by the device input latency, the
  output latency (what the player heard while playing) and the manual offset. Positive latency
  reads later input.
- **Writer.** The writer keeps 3 s of past input, so a start in the past still gets its first
  frames. A take with no end yet stays 0.25 s behind the stream, so a late stop still finds
  its end. Frames from before the stream began are silence and are counted in
  `Take::padded_frames`.
- **Overruns.** If the ring fills, the callback drops frames and marks the gap. The writer
  stays frame-aligned, and `Take::damaged` is true for the take that contains the gap.
- **MIDI.** The port's callback stamps each message with `now_ns()`, the clock the output ticks
  use. `MidiClock` fits a line through the recent ticks (position against time) and places the
  message on it. A seek or stop starts a new segment, so a jump does not smear. `MidiRecorder`
  subtracts the output latency and the manual offset, so a note lands where the player heard
  the beat.
- **Loops.** When the loop wraps inside an engine block, the tick moves the end of the
  callback back onto the loop end, so the pass number stays right.

## Real-time safety

The input callback, the output tick, the MIDI port callback, `Metronome`, `InputMonitor` and
`Thru` do not allocate and do not lock. The `rt-check` test proves it with a counting global
allocator that counts every allocation, reallocation and free made inside code marked by
`engine::rt`:

```
cargo test -p music-recording --features rt-check --test rt_alloc
```

The test runs a recording session (the engine callback with the metronome and input monitor,
the input callback, the tick) and a live MIDI session (the MIDI sink and `Thru`), and fails on
any allocation. A second test proves the counter sees an allocation in marked code.

## Tests

Run from `editor/`:

```
cargo test -p music-recording                          # everything except the ignored test
cargo test -p music-recording --features rt-check --test rt_alloc
cargo test -p music-recording --test hardware -- --ignored --nocapture
```

| File | What it covers |
| --- | --- |
| `src/*.rs` | Unit tests: ring, clock, latency, input processing. |
| `tests/devices.rs` | Metronome (beat frames, tempo changes, block-size independence, accent, count-in only, state), input monitor (delay, drift, level, fade, a skip ahead that crossfades with no click, running dry and starting again with no click). |
| `tests/writer.rs` | WAV exactness for float and 24-bit, mono, history, gaps, late stop, files that open while recording, the writer thread through a ring. |
| `tests/record.rs` | The real engine and a simulated sound card with a loopback cable: loopback measurement, latency shift, punch, count-in, loop passes (also with a loop that wraps inside an engine block), stop, mixed block sizes. |
| `tests/midi.rs` | Parsing and time stamps, placing events on the timeline (stop, seek, loop), recording note clips, quantize, pedal, bend and controllers, note text against `songrender`, thru, MIDI learn and its TOML file. |
| `tests/rt_alloc.rs` | No allocation on the real-time paths (needs `--features rt-check`). |
| `tests/hardware.rs` | The ignored hardware smoke test. |
| `editor/core/tests/midi.rs` | MIDI in the app with a simulated port and clock: thru plays the armed track's synth live and releases it; a take keeps velocity, sustain and overlapping notes, goes into the song as one command, reopens, renders and undoes in one step; loop passes (a note held over the loop end is cut there, earlier passes muted); a port that goes away (take ends with its notes, thru stops, no crash); MIDI learn with soft takeover, the song command and a restart from `midi.toml`; a MIDI file import that renders. |
| `editor/core/src/midi.rs` | Unit tests: the MIDI file reader (running status, zero-velocity note offs, overlaps), note text with voices and velocity, `midi.toml`, learn commands. |
| `editor/core/tests/recording.rs` | The app's path: the live player's port and hook, the controller, a deterministic simulated input. Take at its bar, into the song through the command layer, reopened, rendered offline and undone; a one-channel input writes a mono file that plays on both sides; punch; loop passes (muted earlier passes, consecutive input); cancel (no song change, files deleted); latency offset per pass (exactly the offset); input that stops (take failed, files deleted, playback goes on). |

The simulated sound card (`sim::SimDevice`) runs the real `Engine`, `OutputSync` and
`InputProcessor` with chosen block sizes, latencies and callback order, and feeds the output
back to the input. The tests use it to prove that a take lines up with the music to the
sample, with unaligned callbacks to a fraction of a buffer.

The hardware test plays nothing: it opens no output device. It lists the inputs and the MIDI
ports, opens the default input, records 1 s through the real `Recorder` into a temp folder and
checks the file's length and that the input lost no frames.

Last run on 2026-11-07: the default input was "SteelSeries Sonar - Microphone (SteelSeries Sonar
Virtual Audio Device)" at 48000 Hz, 2 channels, reported input latency 480 frames (10 ms). The
hardware test recorded 48000 frames with no lost frames (the input was digital silence). In the
app, muted (`MUSIC_EDITOR_MUTE=1`) with monitoring off, one 2.4 s take on channel 1 landed as
`samples/vox_rec1_take001.wav` and a clip at bar 1, peak −61 dBFS.

## Known limits

- With unaligned input and output callbacks, a take's placement is exact to a fraction of an
  input buffer. The loopback measurement absorbs the constant part.
- A loop that wraps inside an engine block places MIDI events and take boundaries to within one
  callback.
- MIDI placement does not include the MIDI interface's own input latency. Use
  `MidiOptions::offset_frames`.
- `to_note_text` writes one note per voice at a time and snaps to the grid. Chords use several
  voices, up to `max_voices`.
- `Thru` forwards pitch bend, controllers, channel pressure and polyphonic pressure to the
  instrument as engine events, on channel 0. A recorded `MidiTake` keeps its bends,
  controllers and pedal in its own lists; they are not yet turned into `NoteClip` control
  points (`engine::Control`), so they do not play back from the clip.
- **Pitch bend is saved as the clip's bend curve.** A take's pitch wheel messages become the
  note clip's `bend` points (beats from the clip start, semitones at `bend_range` 2, so the
  wheel plays back as it was played), thinned as knob recording is (`autorec::thin`, 2 cents):
  `midi::take_lines` adds a `roll <track> <bar> clip=<index> bend points ...` line after the
  take's clip line, in the same batch (one undo step). Other controllers and channel pressure
  are still not kept; the pedal is kept as note lengths.
- **A clip's bend plays its own semitones on the built-in instruments.** On a track with the
  built-in synth or sampler the clip's `bend` goes out as `engine::Event::ClipBend` (semitones,
  whatever the instrument's `Bend range` is); live and offline play it the same
  (`core/tests/live_builtin.rs`, `songrender/tests/note_bend.rs`). On a hosted plugin it is MIDI
  pitch bend with `bend_range` as full bend, so the plugin's own bend range must be set to the
  same number. `Bend range` of the built-ins still applies to a live MIDI keyboard.
- The app's thru goes through the engine's event queue, so a note sounds up to 2 ms (the poll)
  plus one engine block after the key. It waits for the player's lock while the song is being
  mapped.
- A MIDI take with no sound input open still has the metronome and the count-in: the player
  puts the metronome in the graph for the take (`Player::set_take_click`) and takes it out when
  the take ends, is canceled or fails. The panel's metronome switch decides, as for an audio
  take; with it off only the count-in clicks. The click follows the song's tempo map and time
  signatures, and is in the live output only, never in the take or a render.
- Note places are kept to 1/48 beat (about 5 ms at 120 BPM): the finest the note text holds.
- A graph with a high-latency plugin on another track delays the monitor track with the rest
  (plugin delay compensation). Bypass slow plugins while recording.
- The loopback measurement needs a physical or virtual cable from an output to the input.

## What is left

- Pitch bend and controllers in note clips (a song format addition).
- Test on a real MIDI keyboard: playing through thru, a recorded take, and a learned control
  after a restart. No MIDI device was connected when T15 was built (hardware gate pending).
- A loopback calibration button (the crate's `LoopbackRun`), with a warning that it plays a
  sound; and a take list to pick a loop pass (now: unmute the clip you want).
- Input channels beyond a stereo pair, and several inputs recorded at once.
- Test on a real interface with a loopback cable and on a real MIDI keyboard. Neither was
  available when the crate was written.
