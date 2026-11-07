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
| Synth CPU, two passes | `ef95498`, `9586045` | Bit-identical; Pad 37.3%, Choir lead 40.6% under full load (target 35%, open) |
| T06 catalogue parts | `696732c` | Drum and sfizz build in Rust; sfizz bit-identical to Python |
| T05 shared library | `67a4e31` | Rust index build and rescan; 441-file comparison within tolerance |
| T11 slice: note pan and fine pitch | `ff0515f` | Marks, render, live, piano roll lanes; not tried in the app |
| T16 versions | `1a2dea1` | Auto versions, Versions list, restore; app-checked |
| T16 export | `f7c1e22` | Export audio dialog; app-checked |
| T12.1 automation editing | `b423409` | Lanes and gestures; not tried in the app |
| T02 Surge proof test | `6777c7b` | Opt-in real Surge render passes |
| Mute switch | `2bbd205` | `MUSIC_EDITOR_MUTE=1` for agent and test windows |

Tests on main after the last merge: Rust (model, songrender, core, engine) 379 passed, 0 failed,
6 ignored; frontend 203 passed; type check clean.

Active:

| Task | Branch |
|---|---|
| T14 audio recording in the app | `feat/recording-app` |
| Wrong-sounding render of the test riddim (user report) | `fix/render-wrong` |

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

## Dispatch order after active batch

1. Complete T07 using T05/T06 contracts; rerun integrated command and audio acceptance.
2. Parallel slices: T08 built-in instrument workflow, T10 playlist, T14 recording integration.
3. Continue T09 DSP, T11 rack/piano roll, T12 mixer/automation, T13 audio edits, T15 MIDI,
   T16 export/history and T17 agent/browser by file ownership and dependencies.
4. Finish T04 missing provider features and T18 release/recovery, then T19 full-song acceptance.

T01 baseline still needs a full run with the now-correct tools configuration; earlier failures
were missing adapters/venv in default configuration. Feature-gated, ignored, real-plugin,
hardware and UI gates must be reported separately. No task is complete solely from unit tests.
