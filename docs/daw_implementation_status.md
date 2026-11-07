# Implementation queue

This ledger accompanies [the task cards](daw_implementation_tasks.md). A completed worker turn
is not completion of a task or the roadmap. The coordinator continues dispatching the next
unblocked slice. Never report the roadmap complete while any required acceptance gate remains.

## Active implementation

| Worker | Assignment | Checkout / branch | Next gate |
|---|---|---|---|
| GPT Terra live | Combined app integration; prepare T07 Rust audio seams | main, integration owner | Native embedded-frontend build; integrated playback/plugin behavior |
| GPT Terra settings | T05 shared Rust library | `../music-terra-library`, `codex/terra-library` | Shared record/query parity, Rust indexing/analysis, browser seam |
| GPT Terra plugins | T06 catalogue sample building | `../music-terra-catalogue`, `codex/terra-catalogue` | Drum/sfizz build and cache/reference fixtures |

Main contains the preserved plugin/live/settings branches as of `365571b`. Original Claude
worktrees remain untouched. Root owns this ledger; main code and shared integration files belong
to the live integration worker while these assignments run.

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
