# DAW restart: audited tasks for GPT Terra

Audit date: 2026-11-06. Main baseline: `790dcde`.
Product scope: [roadmap](daw_roadmap.md), [editor](editor.md), [app shell](app_shell.md).
This is an implementation handoff, not authorization to declare every wave complete.

## Evidence and present status

| Area | Evidence on main | Status and remaining proof |
|---|---|---|
| Song model and commands | `editor/model`, `editor/core/src/session.rs` | Rust commands are in process. Preserve command compatibility, user/agent serialization and undo. Audio seams in session still use PyBridge. |
| Engine | `editor/engine`, `docs/engine.md` | Graph, offline processing, routing and automation exist. App startup still uses the old core player. Live integration is unfinished in a worktree. |
| Plugin host | `editor/plughost`, `editor/plugdev` | Out-of-process host exists. Persistent song plugin definitions and renderer integration are unfinished on a branch. Real plugin and failure tests need explicit execution. |
| Editing | `editor/src`, `editor/tests` | Playlist/rack/piano-roll/mixer/browser implementations and model tests exist. Known UI gaps include per-note pan/fine-pitch lanes, editable automation/knob recording/LFOs and plugin-instrument drop routing. Tests do not establish that every advertised gesture works through Tauri into audible playback. |
| DSP and instruments | `editor/dsp`, `editor/instruments`, `docs/dsp.md` | Substantial implementations, not a blank wave 3. Instruments are not wired into the main app. Known DSP/parity limits remain documented. |
| Rust renderer | `editor/songrender`, `docs/songrender.md` | Sample building, render cache, export/measurement seam and parity tooling exist. Catalogue sfizz/drum resampling and library seam remain incomplete; app still selects Python seams. |
| Recording | `editor/recording`, `docs/recording.md` | Audio/MIDI/count-in/learn backend exists; no app UI/integration. Hardware proof remains distinct from automated tests. |
| Library | `editor/core/src/browser`, Python library tools | Rust browser consumes an index; no shared Rust library/indexing crate yet. |
| Product shell | `editor/src/shell.ts`, `docs/app_shell.md` | Projects/menus/layout exist. Main disables export, Versions, Settings, loop selection, agent connection, demo/update/licences. Sound options is an empty panel. Settings/onboarding implementation exists separately. |
| Release | Tauri app builds/launches locally | Installer, recovery and full user/agent song workflows require explicit release gates. |

Current verification: `npm test` passed 142/142; `npm run build` passed with a bundle-size
warning. App launch was observed earlier in this chat. Rust workspace results are recorded
in the verification section below. Python parity, hardware, real-plugin tests and full UI
workflow acceptance have not been established by this audit. Historical parity numbers in
other docs are not new measurements.

## Existing work to preserve

| Worktree under `.claude/worktrees/` | Branch | Committed / dirty state observed |
|---|---|---|
| `agent-a68a2ca2a82ea5148` | `feat/song-plugins` at `fc1b9cc` | Model/commands committed; plugin renderer/host integration and new plugin tests uncommitted. |
| `agent-ad349c3da2bc9a29d` | `feat/live-engine` at `7a82db7` | Meter/switch/master infrastructure committed; core playback module, app wiring and live tests uncommitted. |
| `agent-ad3d47810f11a307d` | `feat/settings-onboarding` at `0ec6d66` | Settings/onboarding/agent UI committed; credential-test isolation fix uncommitted. |

These branches have older bases. Comparing entire trees makes newer main files look deleted.
Use ancestry-aware Git merges; never replace main with a branch directory. No branch was merged
or its dirty work modified during this audit. Recheck ownership and state before checkpointing.

## Coordinator contract

Use GPT Terra for implementation workers. Give each worker one task card and the relevant
specification sections, its own `codex/` branch/worktree, and the exact base commit. Up to three
workers may run while one coordinator integrates. Do not let two workers edit shared integration
files concurrently. Workers return commits; the coordinator owns main and dependency/lockfile
reconciliation. Reassign work only after checking whether an existing agent is still writing it.

Every task must return: changed paths, commit IDs, exact commands and exit statuses, test counts
including ignored/skipped tests, acceptance artifacts, remaining limitations, and docs updated.
Use statuses `not started`, `in progress`, `automated pass`, `app pass`, `blocked`.
Only mark complete after the card's automated and app gates pass. A blocked hardware/plugin gate
stays blocked with its exact missing prerequisite. Do not weaken tests, widen audio tolerances,
disable features or substitute silent fallbacks to achieve a passing result.

Cards T08–T18 contain several related outcomes. Do not hand a whole feature family to a worker
as an unbounded assignment: dispatch one named vertical slice at a time (for example T12.1
draw/edit/save automation, T12.2 record knobs, T12.3 LFOs), retaining the card's final integration
gate. The coordinator records the sub-slice IDs and keeps the parent incomplete until all pass.

Worker assignment template:

```text
Model: GPT Terra. Task: <ID and single slice>. Base: <commit>.
Read: <card + exact specification sections + current implementation>.
Own: <explicit files/directories>. Shared files: <coordinator-owned interfaces>.
Dependencies already passed: <IDs and evidence>.
Implement: <observable result>. Preserve: <existing behavior and compatibility>.
Must pass: <card's relevant commands + fixture + app steps + expected outcome>.
Return: commits, test exit/counts, app evidence, docs, unresolved gates.
If blocked: report exact missing prerequisite; do not waive the condition.
```

For uncertain implementation details, first inspect the named seam and report the actual data
flow. The outcomes below are binding; proposed internal designs can change when code evidence
requires it. Update the card with the discovered contract before extending shared APIs.

## Schedule and ownership

1. T00 freezes and preserves the baseline; T01 restores verification.
2. T02 plugins then T03 live playback then T04 settings integrate in that order.
   T04 can be validated independently beforehand, but integration is serial.
3. In parallel with those recoveries, assign T05 library and T06 catalogue rendering to
   separate workers. Agree the library seam first; T06 does not modify core/browser.
4. After T03/T04, dispatch instrument, editing and recording slices with distinct ownership.
   Shared Tauri registration, core session and package/lockfile changes go through coordinator.
5. Finish product/release cards, then T19 full acceptance. Re-run integration gates after each merge.

First checkpoint: preserved branch work plus an exact green/red baseline and one integrated,
tested song-plugin slice. Do not estimate the entire product from crate count. Hardware,
provider access and installer/update infrastructure are external prerequisites for their gates.

## Task cards

### T00 — Preserve unfinished implementations

Owner: coordinator. Prerequisite: none.
Record main/worktree HEADs, `git status --short`, recent file writes, tracked diffs and untracked
paths. Establish whether another writer owns each branch. Preserve coherent inactive work in
commits on its existing branch; leave actively owned work alone and coordinate its handoff.
Do not reset, clean, delete or copy over worktrees. Review the credential override before tests.
Pass: every original change is accounted for by a commit or an explicitly owned dirty path;
each worker has a known base and file ownership; main's newer cache/parity files are preserved.

### T01 — Establish reproducible verification

Owner: coordinator; after T00. Own verification scripts/docs, not feature implementations.
Run frontend tests/build and `cargo test --workspace` from `editor`. Inventory ignored,
feature-gated, real-plugin and hardware tests. Run command parity using the documented Python
environment and existing `tools/music/daw/parity` runners. Record executable paths without secrets.
Pass: reproducible commands, counts and environmental failures; any genuine failures have a
focused fix task. No pass claim from compilation alone. Keep Python as a reference test tool
while removing it from runtime later.

### T02 — Complete persistent song plugins

Owner: plugin worker. After T00/T01. Recover `feat/song-plugins` including dirty files.
Own model/plugin schema, `songrender/src/plugins.rs`, plugin mapping and host fixes.
Finish instrument/effect identifiers, plugin state, parameter automation, migration/defaults,
and diagnostics. Review global registry/state handling; missing/crashed plugin silence must
always have a visible diagnostic. Keep unrelated tracks running.
Pass: model and songrender suites; the five new plugin tests execute for deterministic notes,
latency compensation, automation, missing plugin and crash isolation. A real installed plugin
scans, opens, saves/restores state, plays and exports via Rust without Python. Save/reopen and
undo preserve plugin data. Preserve Python schema compatibility where the branch introduces it.
Coordinator merges this before live playback and reruns main tests.

### T03 — Complete live engine integration

Owner: playback worker. After T02. Recover all `feat/live-engine` dirty playback/app files.
Own `core/src/playback`, player wiring and live tests; coordinator handles shared Tauri files.
Connect model snapshots and Rust sample/plugin devices to the actual output stream. Retain
transport, pending next-bar edits, immediate faders, meters, groups, loop and seek. Keep audio
callbacks free of allocation/locks and offload sample builds. Expose missing samples/plugins.
Pass: new `live_player` tests execute (sample readiness, offline null, next-bar state retention,
immediate faders, changed-sample rebuilds, group solo/meters, seek/loop). Also run
`cargo test -p music-editor-core --features rt-check --test live_rt_alloc`.
Build/launch Tauri; play a song, edit during play, seek/loop, change mute/solo/faders, and verify
meters and resulting audio. Show that the app uses this path and starts no Python audio worker.
Recheck plugin failure handling after integration. Record the fixture, rate and null tolerance.

### T04 — Integrate settings, onboarding and agent setup

Owner: product worker. Validate independently after T00; merge after T03.
Recover `feat/settings-onboarding` including credential-test isolation. Own settings/onboarding
UI and settings/agent backend. Coordinator reconciles `audio.rs`, `main.rs`, Cargo and lockfiles:
preserve both live playback and restartable output-device switching.
Pass: new frontend settings/onboarding tests plus frontend build and relevant core tests.
Use an isolated profile: first run requires agent setup per approved spec, wizard appears once,
settings persist after restart, device changes create one stream and retain project state.
Verify unavailable/install/update/key-clear agent states. Never use real stored keys in tests;
capture no secret values. Mandatory agent step cannot be silently skipped to make QA pass.

### T05 — Shared Rust sample library and renderer seam

Owner: library worker. After T00/T01; independent of playback files.
Own new `editor/library`, indexer/analysis/search/tests. Coordinate workspace registration.
Extract reusable browser/index access and implement the model's Library seam with `table` and
full records. Port indexing, tags, key/BPM and loudness behavior from library/sample-analysis
tools. Support missing/unreadable files, rescan/invalidation and saved sample identities.
Pass: fixture parity against Python queries/full records, deterministic analysis tolerances
documented before comparison, cold index and incremental rescan tests, old project sample IDs
resolve unchanged. Browser and renderer can consume the same Rust index with no Python process.

### T06 — Complete catalogue sample building

Owner: sample-render worker. After T00/T01; coordinate T05 seam.
Own catalogue `resample synth` support in songrender, not library/core wiring.
Implement missing drum and sfizz catalogue parts using existing instruments/host interfaces,
preserving cache identity, source invalidation, gain and command errors.
Pass: every supported catalogue part builds through Rust; cold/warm builds and invalidation
tested; missing SFZ/library/plugin gives actionable errors. Compare representative notes,
duration, pitch, loudness and tails to the existing Python reference and record deviations.
Do not claim bit identity for different algorithms; preserve established quantitative bounds.

### T07 — Switch runtime audio commands to Rust

Owner: coordinator/backend worker. After T02/T03/T05/T06.
Own `core/src/session.rs` audio seams, audition and startup selection.
Use shared library/sample builder/renderer for render, measure, sounding, resample and audition.
Make failures visible in UI/MCP; preserve user/agent queue ordering, cancellation and undo.
Pass: in a runtime environment without Python, open/edit/audition/render/measure/resample/export
a fixture through the actual UI and MCP; compare results with direct Rust commands. No worker
or PyBridge starts. Reference parity tools remain usable separately. Update stale engine docs.

### T08 — Built-in instrument workflow

Owner: instrument worker. After T03/T07. Own device adapters/state/editor UI.
Wire existing sampler/slices, drum sampler and synth into song persistence, rack/piano roll,
parameter UI and automation. Reuse `editor/instruments`; do not create replacement synths.
Audit the required wavetable mode explicitly; a subtractive synth alone does not close that
roadmap requirement. Give missing wavetable support its own persisted/playable/tested slice.
Pass: create each instrument, load samples/slices/pads, draw notes, play, automate, save/reopen,
undo and export. Live/offline match within the engine contract; state restores samples and
parameters. Run instrument tests and allocation checks. No third-party plugin needed for fixture.

### T09 — DSP parity and performance regression gates

Owner: DSP worker. After T01; isolated to DSP/tests/bench documentation.
Reproduce documented pitch/tune, OTT, reverb and master differences before changing algorithms.
Add measured regression fixtures for reported level/tail/ceiling problems; fix demonstrated
regressions. Keep intentional differences explicit rather than promising universal nulls.
Pass: DSP tests and existing parity scripts; measurements at supported rates and representative
block sizes; finite output at parameter extremes, no RT allocation, documented latency/tails.
Benchmark under a recorded load/rate and retain baseline numbers; no unexplained degradation.
Inventory the roadmap device list against the catalogue. Assign missing formant support its
own parameter/state/audio-tested slice; retain vocoder as explicitly deferred by the roadmap.
Do not mark the devices wave complete just because existing effects pass their tests.

### T10 — Playlist and transport acceptance

Owner: editing worker. After T03; own playlist/model tests, coordinator shared shell hooks.
Audit every playlist requirement in roadmap against actual controls: move/trim/split/copy/slip,
fades/snap/zoom, markers/sections, tempo/time signatures, loop selection and track grouping.
Implement absent gestures in focused commits using the shared command path. In particular,
connect the currently disabled Loop selection menu action.
Pass: boundary/undo/redo tests plus an app gesture checklist with file round trips and audible
next-bar updates. Tempo/signature edits must align grid, seek, notes and export. No fake UI-only state.

### T11 — Rack and piano-roll acceptance

Owner: note-editor worker. After T08; own rack/piano-roll code/tests.
Audit steps/swing/routing and draw/select/move/resize/delete; velocity/pan/fine-pitch, slides,
scale snap, quantize, chord stamps, ghost notes and audition. Implement missing features in
separate vertical slices with matching model commands; don't label model helpers as UI completion.
Pass: tests for each implemented gesture and undo, then app-created pattern placed on playlist,
saved/reopened and rendered with the same notes, timing and expression heard during playback.

### T12 — Mixer, plugin UI and automation acceptance

Owner: mixer worker. After T02/T03/T08; own mixer/automation UI and device panels.
Expose inserts, ten effect slots, routing/sends/sidechain, latency, master ceiling, plugin windows,
and automation clips/curves/knob recording/LFOs required by roadmap. Audit before implementing;
wire existing model/engine support. Reject cycles with a visible message.
Pass: save/reopen/undo for routes, state and lanes; sidechain and compensated parallel paths
verified by audio fixture; automated curves and recorded moves agree live/offline. Plugin
window closure/crash cannot close app. Meters reflect actual graph and master ceiling holds.

### T13 — Audio editing workflow

Owner: sample/UI worker. After T07; own sample edit/resample UI plus command tests.
Expose existing stretch/pitch/reverse/normalize/fades and missing track/group resample/freeze
workflow. Preserve sources and make generated assets/project references durable.
Pass: each operation invoked by hand and MCP produces equivalent song changes; undo restores
editable source state; freeze survives reopen and unfreeze; exports match playback; missing or
failed generation leaves source playable and reports the error.

### T14 — Audio recording workflow

Owner: recording worker. After T03/T04; own recording controller/UI and take insertion.
Wire existing recording crate: input selection, arm/monitor, metronome/count-in, punch/loop,
latency compensation and take placement. Coordinate shared session/transport hooks.
Pass: deterministic synthetic-input integration tests for take timing/loop/punch/cancellation;
input/writer RT allocation checks; saved take reopens and renders. Separately run hardware input
and loopback latency checks with actual device/rate recorded; denied/disconnected input fails
cleanly. Hardware access unavailable means that gate remains pending, not simulated as passed.

### T15 — MIDI recording and controller workflow

Owner: recording worker after T14 (or distinct worker after interface agreement).
Wire MIDI ports, thru, note/expression recording and MIDI learn/soft takeover. Persist mappings
and implement MIDI import where absent. Preserve original timing with quantize off by default.
Pass: synthetic MIDI tests including sustain, bend, overlapping notes, disconnect and loop
boundaries; import/exported song round trip; actual controller plays/records and learned control
survives restart. Audio input hardware is not proof of MIDI behavior.

### T16 — Export and version-history product UI

Owner: product worker. After T07/T04; separate commits for export and Versions.
Enable Export audio via Rust WAV/MP3/stems seam with bar range, destination, progress and errors.
Build Versions on existing project Git/save-version behavior, preserving uncommitted edits and
making restoration recoverable. Keep plain-folder projects supported per shell spec.
Pass: UI exports files whose headers, duration, stem alignment and sound match direct Rust
render; cancellation/unwritable destination behaves honestly. Create two versions, inspect and
restore one with recovery of previous state; restart retains history. No silent loss of dirty edits.

### T17 — Agent and browser end-to-end completion

Owner: integration worker. After T04/T05/T07 and editing cards.
Audit chat selection context, streaming/stop/new-chat, sound options/picks, unavailable-provider
status and browser preview/search/tags/drag targets against editor/app-shell specs. Route all
agent changes through the same model commands. Subscription/API credentials stay in intended
provider/credential storage; no credentials in projects or diagnostics.
Pass: actual authorized provider session performs an edit and receives result, stop works,
selection context identifies correct clips/notes/tracks/bars, user edit interleaves safely with
agent batch, errors persist visibly, browser tempo/key preview and all drag targets work.
Replace the empty Sound options panel with the approved compare/audition/pick workflow and
verify that accepting a pick and undoing it updates the same song heard by the engine.
Missing provider access is an explicit external gate; mocks only establish automated behavior.

### T18 — Recovery, packaging and release controls

Owner: release worker. After integrations stabilize.
Implement/review crash recovery, project asset portability, installer, update mechanism and
licence notices. Audit currently disabled demo/update/licence actions. Keep unresolved release
choices documented with a concrete prerequisite; do not ship placeholder enabled actions.
Pass: forced process termination recovers last durable edits without corrupting project;
installer works on an isolated Windows profile, bundled host/resources resolve outside repo,
uninstall preserves projects; update behavior is tested using a controlled signed/versioned
artifact. Licence inventory covers plugins/samples/native dependencies and commercial-use
restrictions documented in existing pipeline/editor docs before distribution.

### T19 — Final full-song acceptance

Owner: coordinator; after all required cards.
Make one full riddim song by hand and one through the agent in the installed app. Cover sample
and plugin/built-in instruments, arrangement, routing, automation, saving/reopening and final
exports. Test every menu/shortcut listed by shell; no enabled placeholder actions.
Pass: workspace/frontend suites, command/reference parity with documented intentional deltas,
real-plugin checks, RT checks, hardware tests, UI checklist and both full-song artifacts.
Record CPU/underrun behavior, rates/devices and live/offline comparisons. Require no Python for
product runtime. Mark roadmap waves complete only against this evidence; pending external
gates remain visible with exact reproduction steps.

## Verification from this audit

- Frontend: 142 passed, 0 failed; production build passed (bundle-size warning).
- `cargo test --workspace`: failed in `music-editor` app tests, with 19 passed, 6 failed,
  1 ignored in that binary. Six failures concern absent Claude/Codex adapters (initialization,
  CLI/status/terminal and adapter-environment tests). DSP suites reached before it passed.
  Cargo stops on this binary failure, so this is not evidence that later crates passed.
  T01 must provide a documented adapter setup and separately classify hermetic vs installed-tool
  tests; missing adapters must not be hidden by deleting assertions. `real_turn` was ignored.
- `cargo test --workspace --exclude music-editor --quiet`: failed in core unit tests with
  108 passed, 11 failed, 1 ignored. The 11 MCP tests require Python at the configured
  `%LOCALAPPDATA%/music-editor/tools/venv/Scripts/python.exe`, which is absent. Full output:
  `reports/roadmap_audit_rust_tests.log` (local generated report). Later test binaries were not
  established by this stopped run. T01 must reproduce the existing configured environment or
  isolate deterministic tests appropriately; T07 must remove this runtime dependency through
  real Rust integration. Do not interpret environment failures as passing implementation tests.
- Feature-gated, ignored, real-plugin, hardware and full UI acceptance remain unverified.
- No feature branches merged; no implementation work was discarded.
