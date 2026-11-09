# Implementation queue

This ledger accompanies [the task cards](daw_implementation_tasks.md). A completed worker turn
is not completion of a task or the roadmap. The coordinator continues dispatching the next
unblocked slice. Never report the roadmap complete while any required acceptance gate remains.

## Active implementation

Coordinator since 2026-11-07: Claude (took over from GPT Terra). Codex's unsaved edits were
committed on their branches before the handover (`ac8e292`, `b212c64`, and the main-checkout
edits merged as `b747ff9`).

Merged to main on 2026-11-07, each after its tests passed on main:

| Task | Merge | Result |
|---|---|---|
| T07 Rust audio in the app | `b747ff9` | No Python bridge; UI and MCP acceptance without Python still open |
| T09 slice: `chorus`, `delay` | `9f88a7b` | Match Pedalboard (0.00 dB level, null -117 dB or lower) |
| T09 regression fixtures, formant, inventory | `ce1221f` | reverb, ott, pitch, master against stored references (master = Python to -138 dB or lower); `pitch` `formant_base` makes the formant shift work (+4.1 st of +5 asked, was +0.6); device inventory in dsp.md; formant not in the song format yet |
| Synth CPU, two passes | `ef95498`, `9586045` | Bit-identical; Pad 37.3%, Choir lead 40.6% under full load (target 35%, open) |
| T06 catalogue parts | `696732c` | Drum and sfizz build in Rust; sfizz bit-identical to Python |
| T05 shared library | `67a4e31` | Rust index build and rescan; 441-file comparison within tolerance |
| T11 slice: note pan and fine pitch | `ff0515f` | Marks, render, live, piano roll lanes; not tried in the app |
| T16 versions | `1a2dea1` | Auto versions, Versions list, restore; app-checked |
| T16 export | `f7c1e22` | Export audio dialog; app-checked |
| T12.1 automation editing | `b423409` | Lanes and gestures; not tried in the app |
| T02 Surge proof test | `6777c7b` | Opt-in real Surge render passes |
| Mute switch | `2bbd205` | `MUSIC_EDITOR_MUTE=1` for agent and test windows |
| T14 audio recording | `92909b1` | Record, monitor, metronome in the editor |
| Live vs offline test | `d99afd5` | `live_song` plays any song live and nulls it against the render |
| T10 playlist editing | `7079448` | One undo step per window edit, paste on the selected track, Loop selection |
| App check without Python | `ed6b757` | Opt-in MCP test runs commands with no Python |
| Live output | `57e243b` | Optimized audio crates in dev builds (was 0.54x real time), mono devices, device-rate tap |
| T18 recovery and installer | `71520f8` | Durable writes, reopen after a crash, per-user NSIS installer |
| Master loudness cap | `28904ef` | -14 LUFS at most (user report: riddim crackled at -7, 21% clipped; now 0%) |
| Parity help rules | `43baa55` | Plugin help text in the Rust-only list |
| Parity scratch folders | `aa092cb` | One scratch folder per process, so runs can overlap |
| T17 sound options | `2d89038` | Panel plays each offer in place; a pick is one undo step |
| T08 built-in instruments | `e60f1cc` | Synth, drums and sampler as track instruments |
| Live mismatch | `b1a8701` | Play from stopped clears effect state, so live starts as the render |
| Ctrl+S while hidden | `77d5d90` | Ctrl+S does nothing while Save version is hidden |
| Stale empty song lock | `7144dcf` | A killed command's empty lock is taken over (it hung `crash_kill` for 9 h) |
| Master level never found | `f48e684` | The live player reports why and tries again on the next edit |
| T18 static CRT and licences | `25b7600` | No VC++ runtime install; 282 crates' licence texts bundled; Help > Licences (dialog not seen in the app) |
| T08 follow-ups | `8a710d2` | Held notes survive built-in value changes; piano roll plays through the instrument (app-checked by meter) |
| T12 curves and plugin lanes | `7cb9629` | Curved and held segments live = offline (0 difference); bend in the playlist; lane picker (gestures not tried in the app) |
| T15 MIDI in the app | `7070886` | MIDI input, thru, takes into note clips, learn with soft takeover, .mid import (no real keyboard tried; panel not seen) |
| Live open after a bad read | `39ae815` | A song that didn't read at open plays once a version reads |
| Hosted plugin value change | `35a4e62` | A kept plugin takes changed values; held notes go on |
| Synth CPU | `2544e08` | Choir lead 34.2%, Pad 37.0% (target 35%); output bit-identical |
| MIDI clip with no song key | `53489a2` | Says to set the key first instead of failing |
| Pad synth CPU | `ad9937c` | SIMD stereo filter, 8-frame unison sums: Pad 32.2%, Choir lead 31.8%; bit-identical (96 hashes) |
| T12.2 knob recording, T12.3 LFOs | `b848359` | LFO lanes (5 shapes, synced or Hz) live = offline; Automation button records faders, pans, MIDI-learned controls as one undo step (button not tried in the app) |
| T10 tempo and time signatures | `9c31887` | `[[tempo]]` and `[[signature]]` per bar; render, live player, metronome, loop, seek, recording, Hz LFOs follow them; live = offline (0 difference); playlist ruler and grid still one tempo, 4/4 |
| T12/T15 every knob records and learns | `794fb5f` | Rack knobs and instrument sliders record; right-click learns pan, effect and plugin values (effect and plugin values have no on-screen knobs yet; no real MIDI device) |
| Changes list | `d2938d0` | Only commands that changed the song (and failed ones) show; double-click opens a note clip on purpose |
| `playback` setting | `a7b4227` | The model and Python tools refused a settings file with `playback`, so every agent command failed; `live_e2e` passes again |
| Load-proof timing tests | `0756d7e` | Session/MCP tests use a gate and order, the quick-edit test a same-run baseline, credentials polls cmdkey; 20/20 alone, 5/5 under CPU load; core 201 passed on main |
| T12 plugin windows and knobs | `43a779f` | A hosted plugin's own editor opens in a Win32 window, edits saved on close as one undo step; insert and plugin instrument values as knobs (no real plugin editor opened; not tried in the app) |
| T10 playlist follows tempo; markers | `136a721` | Ruler, grid, drags, seek, loop and piano roll follow tempo and signatures; row above the ruler edits tempo, signature and `[[marker]]` (not tried in the app) |
| T10 tempo map, last four places | `5b34311` | Measure report, genre check, file mixer bar grid, MCP status and take lines follow tempo and signatures |
| MCP long-batch test | `cb1e2b7` | Counts output lines, not status lines that name the current command |
| T12 plugin hosting fixes | `ee3a74d` | Plugin kept when a value is added or removed (live = offline, 0 difference); crashed plugin restarts with state and values, gives up after 3 in a minute; Surge XT editor opened through the live window path |
| T12 held notes after a plugin crash | `4341722` | Notes and the pedal held at a restart start again in the plugin with the first block that reaches it; a note-off during the restart leaves none stuck (3 tests in plugdev/tests/internal.rs) |
| T10 time selection, drop import | `9e407f4` | Ruler drag selects whole bars; delete/insert time, split, copy/cut/paste; `time` command (Rust only); audio and .mid files dropped from Explorer (not tried in the app) |
| Clip beats follow the bar | `6f777f2` | Clip start and length limits follow each bar's length in Rust and Python; 4/4 messages unchanged |
| Signature fits clips | `8257394` | A signature that shortens a bar moves clips past its end on to the next bar |
| T10 clip stretch, drop marker | `6192656` | Shift-drag stretches an audio clip 0.25 to 4 times with pitch kept; `clip stretch` (Rust only); stretched clips live = offline (0 difference); drop marker for Explorer files (not tried in the app) |
| T08 sampler slices | `cf9612b` | `chop at` sample edit, `slice` command (Rust only), slice editor in the sampler panel; stored slices live = offline (not tried in the app) |
| T15 pitch bend | `d9a9c34` | Note clips keep `bend` and `bend_range`; `roll ... bend` commands (Rust only); piano roll bend lane; MIDI takes record the wheel; live = offline (lane not tried in the app) |
| Live tempo build key | `10c08d8` | A stretched sample with clips before and after a tempo change plays the right build live (was off from about 18 frames before the later clip) |
| T10/T12 groups, LFO lanes, Smooth | `ff466c5` | Group and ungroup picked tracks, collapse from the playlist; LFO lanes switch and edit in the playlist; Smooth LFO shape live = offline (0 difference) (not tried in the app) |
| Clip bend, page mute, slice preview | `25ff693` | Built-in instruments play a clip's bend in its own semitones (range 12 on a synth at 2 measured +7/-5); page previews silent with `MUSIC_EDITOR_MUTE`; double-click adds a slice line with one preview |
| Mixer audit | `f7d1745` | Routing, sends, sidechain and latency already live = offline (new click-alignment tests); a plugin that changes latency while playing realigns live; sidechain Depth, Attack, Release on the strip (not tried in the app) |
| T15 metronome on MIDI takes | `e8b492e` | Metronome and count-in on MIDI-only takes follow the tempo map; never in the take or the render (not heard in the app) |
| Load-proof plugin tests | `e2924e8` | Test-only plugin waits; master-level render says why a plugin was silent; plugin notes in the tick they're found; 5/5 under full CPU load |
| T04 agent model and limit | `c42e367` | Model per agent, daily spending limit with today's spend, the limit refuses whole batches (mocks only) |
| Sends and look-ahead | `aab5505` | Pre-fader sends, sends to groups (loops refused), `lookahead` on comp and gate; live = offline (Pre toggle not tried in the app) |
| Credential store lock | `c1d338e` | Parallel CredWrite/CredDelete in one process lost deletes (keys left behind); every Store call now runs under one lock; 10/10 runs; 460 leftover test entries removed |
| Smoke-test fixes | `1969622` | Chat shows the failed line and its error; `track mute|unmute <t>`; eq names its one-mode rule; Effort per agent from the adapter's levels (shown after the first chat) |
| App-check fixes | `0c504b9` | Ctrl shortcuts close an open menu and run (Ctrl+N not confirmed in the app); instrument panel follows the song; sample count finishes and names missing samples |
| Playlist and piano roll leftovers | `19052b2` | Place at playhead and waveforms follow the tempo map; `time` refits curves; Move to group; paste keeps bend; piano roll bend range and curves (not tried in the app) |
| Paste keeps stretch | `5c98cef` | `clip ... stretch=<times>` on a new audio clip (Python writes it, refuses to render it); playlist paste and drawn copies keep a clip's stretch; `crash_kill` test times from after the spawn and follows the load (was 53 kills under load, now about 100 of 200) |
| T18 updates, demo song action, installed copy | `c22378b` | Signed Tauri updater; Settings > Update address (empty = never checks; https, or http to this PC only); 0.1.0 to 0.1.1 update and a bad signature refused, tested installed; Help > Demo song (greyed out: no song can be redistributed); installed copy runs plughost and licences from its folder |
| T09 stored refs, 8 effects | `85ee3a8` | eq, comp, clip, sat/drive, width, gate, crush, gain against Python references (17 settings, 3 block sizes); crush 12 kHz sample-and-hold was a frame late (null -1.4 dB, now -159 dB); comp 10:1 1 ms differed +0.84 dB (null -17.8 dB): a 1 ms peak follower and a start at no gain reduction read lower than the Python 32-frame peak and start, now -0.08 dB (null -32 dB) on branch fix/comp-ratio-gap |
| T09 limiter, flanger, phaser, pitch in songs | `843e350` | Song fx strings take them (Python refuses to render); built-in `bypass` works (was "extra value"); live master restarts at frame 0 after the lead-in, so pitch and latency chains null live = offline (was 3.2e-2); `stages` and `lookahead` knobs move in whole steps |
| T10 tempo ramps | branch `feat/tempo-ramps` | `[[tempo]]` `ramp = true` (`tempo 17 160 ramp`): linear in BPM over beats from the previous change's bar, exact integral both ways; render, live player (live = offline, 0 difference), metronome, recording placement, Hz LFOs, stretched samples, transport BPM, playlist ruler, grid and `timingOf` follow it; the marks row draws the ramp as a slope; `time insert`/`delete` refuse inside a ramp; Python reads and writes the key and refuses to render (not tried in the app) |
| T10 patterns under any signature | `0fe0a72` | Pattern `sig=`, steps per bar from its beats, hits and clips across signature changes; one-shot `pattern` spreads over each song bar; step grid by bar length (not tried in the app, not rendered) |
| T08 per-slice settings | `85cc143` | `slice <sample> set <n> pitch= gain= reverse`; stored on the sample (`slices = [...]`); slice clips and the sampler play them live = offline; slice editor controls (not tried in the app); Python refuses to render |
| T04 built-in agent | `e13444a` | OpenRouter, Ollama, LM Studio through the OpenAI-compatible chat API; MCP tool list and run path, 40-round cap, Stop, OpenRouter cost into the daily limit; setup panels with one check line (mock server only: no real provider tried, not tried in the app) |
| App-check 2 fixes | `cb7e932` | The page now gets each clip's stretch (no label, paste lost it, stretch drags started from 1x); the slice panel keeps an earlier change while open (a second field reset the first) |
| Slice panel recheck fix | `f710f6f` | App check 3 found the panel still lost changes: it was rebuilt from a song read before the engine reloaded. Each slice edit now waits for the song version to move (up to 2 s), the panel key includes the slices, and the engine stores the song before its version |
| T10 tempo ramps | `0838c63` | `tempo <bar> <bpm> ramp` (`ramp = true`): linear BPM over beats, exact integral; render, live (0 difference), metronome, loop, seek, recording, LFOs, stretch, sync, grid and slope follow; `time` refuses inside a ramp; Python refuses to render (not tried in the app) |
| T10 ramp follow-ups | `87aa6d8`, `3367be6` | `time insert` inside a ramp stretches it and `time delete` shrinks it, start and end BPM kept; cut across its end ends it at the cut at the tempo after the cut; a ramp wholly cut goes; Ramp / No ramp on a tempo change's right-click menu (one `tempo` line); `time_ramp` parity script; app check 5: menu both ways, slope redraw, undo, insert and delete on a ramp work |
| T17 sound options in the background | `d27a3a9` | Offers build in the sample builder when no song job waits; play reuses or joins the build; pick and re-offer cancel; a failed build marks its option (not tried in the app) |

App check on main after `35a4e62` (isolated app): Licences, curves, MIDI panel, built-in synth
preview, sound options, note pan and fine pitch work. Not checked: Import MIDI file (native
dialog), a real MIDI keyboard, drum and sampler previews.

Tests on main after `43a779f`: songrender and core 303, app 45, frontend 257 passed; type check clean;
parity 7 scripts 0 differences, 8 Rust-only scripts 0 failures.

Tests on main after `794fb5f`: core 200, app 41, frontend 251 passed; type check clean.

Tests on main after `9c31887`: model, songrender, engine, core, recording 558 passed, 2 timing
tests failed under load (pass alone); app 39 passed; frontend 246 passed; type check clean;
Python test_daw 14 and test_commands 30 pass; parity 7 scripts 0 differences, 8 Rust-only
scripts 0 failures.

Tests on main after the knob-record merge: model, songrender, engine, core, recording 551 passed;
frontend 246 passed; type check and app check clean; Python test_daw and test_commands pass;
parity 7 scripts 0 differences, 7 Rust-only scripts 0 failures.

Tests on main after `35a4e62`: model, songrender, engine, core, recording, instruments 611
passed; frontend 243 passed; type check clean; parity 7 scripts 0 differences, 7 Rust-only
scripts 0 failures.

Tests on main after `7144dcf`: Rust workspace without the app 798 passed, 0 failed; frontend 227
passed; type check and `cargo check -p music-editor` clean. Python `test_commands.py` 30 passed.
Timing tests `a_hand_edit_on_riddim_01_is_quick` and `a_long_batch_goes_on_in_the_background`
fail under heavy load and pass alone.

`live_song` on `riddim_01` after `b1a8701` (opt-in, `--ignored`): 151.4 s of audio at 4.87x real time;
live and offline are identical (largest difference 0, also on a second play after seek 0).

Tests on main after `6192656`: model, songrender, engine, core, recording 589 passed; app 45 passed;
frontend 281 passed; type check clean; Python test_daw and test_commands pass; parity 7 scripts
0 differences, 10 Rust-only scripts 0 failures.

Tests on main after `cf9612b`: model, songrender, engine, core, recording, instruments 666 passed;
app 45 passed; frontend 289 passed; type check clean; Python test_daw and test_commands pass;
parity 7 scripts 0 differences, 11 Rust-only scripts 0 failures.

Tests on main after `10c08d8`: model, songrender, engine, core, recording, instruments, plughost
711 passed; app 45 passed; frontend 299 passed; type check clean; Python test_daw and
test_commands pass; parity 7 scripts 0 differences, 12 Rust-only scripts 0 failures.

Tests on main after the sends merge: model, songrender, engine, core, recording, instruments,
plughost 735 passed; app 48 passed; frontend 318 passed; type check clean; Python test_daw and
test_commands pass; parity 7 scripts 0 differences, 14 Rust-only scripts 0 failures.

App check on main after `c029af0` (isolated app, CDP mouse and keys, `riddim_01` copy): rack knobs,
tempo and marker row, ruler time selection, clip stretch, Automation record, LFO lanes, groups, send
Pre, sidechain sliders and the pitch bend lane work. Not checked: slice editor (sample not found in
the scratch setup), plugin window (no hosted plugin in the song), file drop from Explorer. Seen:
Ctrl+N did nothing; File menu kept keys until Escape twice; sampler panel kept its old sample after
the sample changed; status stayed on "Loading samples 55 of 56" with a missing sample.

Real agent in the app (2026-11-08, Claude Sonnet 5.5, subscription, isolated and muted): one brief
made a 16-bar lo-fi loop (6 tracks, 5 library samples, EQ, sidechain); 28 agent commands in the
change log; plays; export -14.05 LUFS, -1.25 dBTP. Three commands failed and the agent fixed them;
the chat didn't say which line failed; effort can't be set.

Tests on main after the smoke-test fixes: 738 Rust, app 52, frontend 325 passed; Python and parity
clean. After the app-check fixes: songrender and core 348, app 52, frontend 333 passed; type check clean.

Tests on main after the leftovers merge and paste stretch: model and core 359, app 52, frontend 343
passed; type check clean; Python clean; parity 7 scripts 0 differences, 14 Rust-only 0 failures.
Full suite on main after the T18 merge: Rust and app 798, frontend 346 passed; type check, Python and
parity clean. After the held-note and stored-refs merges: plugdev, dsp, songrender, engine 301
passed; Python and parity clean. Full suite after the effects merge: Rust and app 910, frontend
347 passed; type check, Python and parity clean. After the pattern merge: model, songrender, core
487, frontend 355 passed; type check, Python and parity (16 Rust-only) clean. Full suite after the
built-in agent merge: Rust and app 932, frontend 363 passed; type check, Python and parity (17
Rust-only) clean. Full suite after the ramps and prebuild merges: Rust and app 948, frontend 366
passed; type check, Python and parity (18 Rust-only) clean.

App check 2 on main after `d311214` (isolated app): step grid under 3/4 and 7/8, groups from the
playlist, LFO lanes, piano roll bend range and curves (paste keeps them), whole-number knobs, Pre
sends, Help > Check for updates and the update address, the agent setup list, automation lanes
work. Broken then, fixed in `cb7e932`: slice panel second change, stretch label and paste.

App check 3 on main: stretch label, paste and stretch drags, tempo ramps (playhead within 1 px) and
sound option prebuild (70 ms) work; the slice panel still lost changes, fixed in `f710f6f`.

App check 4 on main: the slice panel keeps gain, pitch and reverse at slow and fast speed; reopen and
undo are right (`f710f6f`).

App check 6 on main after `d7ea777`: real Surge XT window (opens on the left monitor without focus; a
change and close give one `fx ... set` line, one undo step), instrument knobs, note pan and fine pitch
lanes, time selection (copy, cut, paste, split, delete, insert), drop import and marker (Tauri drop
events, not a real Explorer drag), sidechain Depth, Attack and Release, automation recording all work.
MIDI learn not tried: no MIDI device. Measured after that: a real click on the close button closes the
window (8 of 8), and the window paints in 9 to 39 ms; the earlier miss was a test script's scaled
coordinates.

Plugin windows (`7a5924b`, then this change): the host is per-monitor DPI aware from its manifest,
editors get the window's scale (VST3 and CLAP), the client area equals the editor and the window
stays in the monitor's work area. Moving between monitors at different scales and plugins that can't
resize were not tried. Reading a plugin from its window's thread now handles window messages (it
could hang 20 s and lose the host), and the state is compared from after the editor opens, so opening
and closing with no edit changes nothing (real Surge XT, VST3 and CLAP).

Agent options decided 2026-11-08: Claude, Codex, or credits bought from us. The real-model test of the
built-in agent is skipped. Credits need a hosted service (accounts, payments, a proxy holding the API
key), not built.

FL Studio gaps, first set, merged 2026-11-08 (tests pass on main; not yet tried in the app):

- Piano roll tools (`35dbdbd`): chop, arp, strum, legato, humanize, transpose, flip; a Tools list and
  Amount. Per-note release lane not built: it needs a new mark in the note text.
- Plugin presets (`9d18a92`): preset list, search, previous and next, stars. `.vstpreset` files, the
  bundle's folder and Surge factory patches only; no VST3 program lists or CLAP discovery.
- Crossfades and MIDI export (`45de66a`, `a0f9512`): `fade_curve`, `clip crossfade`, drag-over
  crossfade, `export midi`. Fades are milliseconds, so a later tempo change leaves them stale; edge
  drags don't crossfade.
- Track freeze and bounce (`bdf7cef` to `91418e2`): plain tracks only; tempo, signature, length and
  sample edits are refused while a track is frozen; unfreeze leaves the WAV on disk.
- Edit cache race fixed: two render threads building one sample could fail the render.

App check 7 (piano roll Tools, plugin presets, crossfades, MIDI export, freeze, unfreeze, bounce): all
five work in the app. The preset bar's stale name after undo is fixed: the name comes from the plugin's
state, and the insert knobs and instrument panel follow undo. Not rechecked in the app yet. One oddity
stays: the earlier clip's fade-out curve is hidden under the later clip.

Second set of FL Studio gaps, merged 2026-11-08 (`946d76d`). Full suite on main: 1080 Rust tests, 409 page
tests, Python suites, parity 7 scripts and 32 Rust-only scripts, 0 failures. Not yet tried in the app.

- Rack per-step pan and pitch, Graph mode. Per-step filter cutoff not built: audio clips have no filter.
- Take groups, `clip take`, Takes menu. Copying a take clip drops its group; seams use a 5 ms fade.
- Automation clips with point editing. Copies are not linked; automation recording writes to the lane.
- Plate and convolution reverb, vocoder, spectrum analyser. The multiband compressor is `ott`.
- FLAC and OGG export, rolling backups, consolidate, project templates.
- Sample favourites and user tags, release velocity lane.
- Known difference: the live player limits master gain to +24 dB, so a song needing more plays quieter
  live than it exports.

App check 8 (2026-11-08): 9 of 11 items worked as built. Fixed from it: Delete on a selected automation
clip and the factory templates in New project (also added to the installer). Those two fixes and a
vocoder followed by a spectrum on a sounding track still need a look in the app.

Third set, merged 2026-11-08 (`a9419ac`): rebindable shortcuts, Dark and Light themes, pop-out panels, layer
and split channels, channel arpeggiator, audio warp (transpose, tempo sync, markers), one master gain
limit of -60 to +24 dB for live and offline. Full suite on main: 1144 Rust tests, 455 page tests, Python
suites, parity 8 scripts and 34 Rust-only scripts, 0 failures. App check 9 found the Layer and Arp panels
blind to their state, layer tracks refusing note clips, and Light theme text problems; fixed. Not yet seen
in the app: the Arp panel after a change, and the Light fixes on the playlist, warp buttons and slice view.

Second FL Studio audit (`reports/fl-parity/gaps2.md`) is merged on main except the rows that need hardware or the 
user, and more built-in instruments, which are skipped for now. Merged: note patterns and pattern clips, sample editor 
and clip menu, agent transport with the `levels` tool, the 13 missing agent actions, mixer routing and multi-output 
plugins, 8-band EQ with graph and +18 dB range, tremolo, autopan, midside, stepgate, tape, multiband, splitter, 
pitchfix, triplet and 1/32 snap, chord tools, per-row swing and per-step filter, export options, controller lanes 
on note clips, plugin manager with block list, undo history panel. Not seen in the app yet: plugin manager, undo 
history panel, controller lane mouse editing. Agents: only
Claude and Codex for now. Left for the user: listening, signing certificate, update host, MIDI
keyboard, demo song.

Open items reported with the merges:

- T18: no code signing (needs a certificate the user buys; `docs/app_shell.md`, part 9); updates
  need a host the user picks; no demo song ships (every song in the repository uses EDMProd or
  SampleRadar samples, which can't be redistributed).
- T17: sound options build in the background when an offer lands; not yet tried in the app window.
- T10: a tempo-synced delay on a ramp reads the BPM once per block. (Fixed 2026-11-08 on `fix/loop-split-end`: a split of a loop clip that runs to the song's last bar
  no longer fails with "bars [3, 25] run past the song's 24 bars". Cause: `place` rounds `beat` and
  `beats` to a millionth each but tested the bar end to 1e-9, so a piece ending on the last bar line
  could land up to a millionth past it. `place` now allows 2e-6, in Rust and Python. A split also
  drops any piece shorter than 1/64 beat, the song file's lowest `beats`, so `time split` and `time
  delete` no longer fail on it. Not tried in the app.) (Fixed 2026-11-08 on
  `feat/ramp-followups`: `time insert` and `time delete` keep a ramp's start and end BPM; the
  playlist's tempo menu has Ramp and No ramp. Not tried in the app.) (Fixed 2026-11-08: patterns follow time signatures: the step grid has the steps
  of each bar's length (3/4, 6/8, 7/8, across a change), hits land on the right beats, the one-shot
  `pattern` follows the song's bars; Python only keeps `sig` and refuses such songs. Not tried in the
  app.) (Fixed 2026-11-08: the rack's place-at-playhead follows the tempo map and
  signatures; a clip crossing a tempo change draws its waveform and fades along the tempo map;
  `time delete` and `insert` refit a cut curved automation segment.)
- T10: beat-level time selection. Groups from the playlist (Group, Ungroup, Collapse, `ungroup`
  command, Move to group) not tried in the app. (Fixed 2026-11-08: the track menu's Move to group
  and No group, one `track set <t> group=` line.)
- T12: LFO lanes in the playlist (switch, shape, rate, depth, center, phase): not tried in the app.
- T08: slice editor: not tried in the app (per-slice pitch, gain and reverse are stored on the sample as `slices`, set with `slice <sample> set`; live = offline test `slice_settings_play_live_as_offline`).
- T08: the slice preview plays through the page, so `MUSIC_EDITOR_MUTE` doesn't silence it (same for
  the piano roll audition); a double-click to add a slice line previews twice.
  (Fixed 2026-11-08: the page asks `audio_muted` once and connects nothing to the speakers when
  muted; the second press of a double-click no longer previews.)
- T15: real keyboard untested; MIDI-only takes click as audio takes do (not heard in the app).
  (Fixed 2026-11-08: playlist paste keeps a note clip's bend and bend range; the piano roll's bend
  lane has a range field and curved segments, drag a segment's middle or Alt-drag; not tried in the
  app.)

## Evidence so far

- T00: original dirty work preserved into isolated branches and merged ancestry-aware.
- T02: model/songrender suites and eight renderer plugin tests pass; real Surge host state/audio
  test passes. Real Surge Rust CLI song render to WAV/MP3 passed without PATH/Python. Reproducible
  opt-in test is commit `61aa4f7`, pending integration. App lifecycle proof remains open.
- T03: seven live-player tests and one RT allocation test pass on recovered branch; live/offline
  fixture nulls after latency alignment at 48 kHz. Integrated app acceptance still open.
- T04: frontend 172 tests, settings/core 14 tests, native agents eight tests passed on isolated
  branch. Required-agent setup shown in isolated app. Missing additional providers/model/budget
  and normal-profile end-to-end progression/device persistence remain open.
  2026-11-08: model choice and the spending limit per day built for Codex and Claude (app_shell.md
  part 5), tested with mocks only. Open: OpenRouter, Ollama, LM Studio (the built-in agent loop);
  a cost-based limit for Codex (its adapter reports no cost); a real API-key session that checks
  the model switch and the limit stop.
- Normal profile tools directory configured to existing `D:/New folder/tools/music`; both user
  CLIs report signed in, both adapters initialize, Python venv dependencies import successfully.
  The intentionally isolated QA window was closed. No authentication secrets recorded.
- Combined frontend on main: 172/172 pass (`reports/integrated_frontend_tests.log`).
- Integration fixes committed `f174234`: audio callback atomic guard, output switching/tap,
  live plugin catalogue and continued off-thread crash diagnostics. Standalone debug build
  passed; subsequent Rust audition/session wiring is in progress, not yet accepted.
- T05 first slice `5bd7042`: shared records/query module and `ModelLibrary` seam, seven tests
- T05 second slice (`codex/terra-library`): Rust decode, analysis, name rules, discovery and incremental
  index build, checked against Python fixtures and a 441-file real-library sample; `music-library`
  48 passed, 0 failed, 0 ignored. Details: `docs/library.md`. Runtime wiring is T07.
  passed including full-record/query/table Python fixture comparisons. Index building and
  analysis remain in progress; integration owner notified to consume this seam.

## Dispatch order

1. T15 MIDI recording; T12.2 knob recording and T12.3 LFOs; plugin parameter lanes and curved
   automation.
2. Tempo and time-signature changes, markers, time selection, clip stretch.
3. The rest of T09 DSP; synth CPU to 35%.
4. T18 release: static CRT, licences, updates, signing. T04 missing provider features.
5. App checks for T08, T11, T12.1 and T17; then T19 full-song acceptance.

T01 baseline still needs a full run with the now-correct tools configuration; earlier failures
were missing adapters/venv in default configuration. Feature-gated, ignored, real-plugin,
hardware and UI gates must be reported separately. No task is complete solely from unit tests.
