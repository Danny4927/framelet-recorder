# ADR-0026: Audio sample formats, audio-loss outcome, discard, countdown, and one shared clock

- **Date:** 23 December 2026
- **Status:** Proposed — implemented on the Phase C branch, awaiting the maintainer's acceptance
- **Amends:** ADR-0005 (audio block fields), ADR-0012 (port error set, directory picker port), ADR-0017 (cancel of an active recording), ADR-0020 (loss reporting by adapters), ADR-0023 (settings key `countdown_enabled`)
- **Related:** REQ-CAP-02, REQ-CAP-04, REQ-ERR-01, REQ-FLOW-03, REQ-LIFE-12, REQ-UX-06, REQ-TIME-08; issues #32, #33, #34, #42, #46

## Context

Connecting a real microphone to the core showed gaps in the contracts of Phase A: audio blocks were implicitly `f32`; the typed errors did not cover every category of SPECIFICATION.md §5.3; an adapter could not report audio the device itself had lost; a completed recording did not say that audio was missing; an active recording could not be discarded; and nothing stated which clock the timestamps of different adapters use.

## Decision

1. `AudioBlock` carries `AudioSamples`, an enum over the supported sample formats. The format is a property of the buffer and cannot contradict it. The device position is optional, because not every backend reports one.
2. `PortError` gains `CaptureFailed`, `EncoderFailed`, `StorageFailed`, and `PipelineOverrun { lost_frames }`. `PortError::category()` maps every variant to one specification category; the UI chooses its message by category and never shows adapter text.
3. `AudioSink::report_lost_frames` lets a capture adapter report loss that happened before the queue (device overrun, full callback ring, stall). It is marked on the next block or in the final statistics like a queue overrun.
4. At stop the core sums the lost audio. A recording with loss completes as **degraded**: `RecordingEvent::AudioLost` is published before `Completed`, and `RecordingSession::audio_loss` keeps the amount. It is not failed, because the remaining audio is valuable and the gap is filled with silence of the same length.
5. `cancel` also discards a recording that is being captured: sources stop, the pipeline aborts, the temporary file is removed. The inbound adapter must ask for confirmation first. A lost source or failed stop is *not* a discard; its temporary file is kept.
6. The three-second countdown is a core value (`Countdown`) evaluated against the monotonic clock. Resources are prepared before it; no capture starts until it is due. `countdown_enabled` (default `true`) is a new optional key of settings schema 1. Files without it stay valid; an older Framelet version rejects a file that contains it and uses defaults, as for any unknown key.
7. The composition root creates **one** `MonotonicClock` and gives the same instance to every capture and media adapter. Timestamps of different adapters are comparable only because of this rule.
8. `OutputDirectoryPicker` is a core port. Choosing and saving a directory is one use case; cancelling writes nothing.

## Alternatives

- **Fail a recording with any lost audio:** rejected; a ten-minute recording would be lost over a few milliseconds. The user is warned instead.
- **Convert to `f32` inside the callback and keep the format implicit:** rejected by REQ-CAP-04.
- **Settings schema 2 for one optional key:** rejected; it would need a migration for a change that old files do not notice.

## Consequences

The maintainer may prefer a threshold above which audio loss fails the recording. That would be a rule in the recording aggregate and would not change any port.

## Validation

`framelet_core::ports::tests::every_specified_error_category_has_a_port_error`, `framelet_core::application::tests::audio_loss_completes_degraded_and_is_published_before_completion`, `framelet_core::application::tests::discarding_an_active_recording_stops_capture_and_removes_the_candidate`, `framelet_core::countdown::tests::is_due_exactly_after_three_seconds`, and the shared contract suites.
