# ADR-0037: A microphone recording begins with its first audio

- **Date:** 27 December 2026
- **Status:** Accepted — 1 January 2027, decided by the maintainer
- **Related:** ADR-0026, ADR-0027 (decision 4), ADR-0028 (decision 4), ADR-0032 (decision 3); REQ-TIME-08, REQ-FLOW-03

## Context

The first recordings on a Windows laptop began with up to 3.5 seconds of silence. T0 is taken when the media pipeline starts, before the microphone is opened, and the audio track filled the time until the first block with silence. Eight starts of the microphone adapter on that laptop took 1.6 to 4.2 seconds. A large part was the query for all supported formats, which alone took 1.8 to 3.0 seconds: WASAPI probes them one by one.

The user sees "recording" only after the device was opened, so the silence stood for time in which nobody was told to speak.

## Decision

1. **The audio track begins with the first presented block.** The time between T0 and that block is not part of the recording. T0 stays the lower limit: audio captured before it is not presented.
2. **Marked loss before the first block stays visible.** It becomes silence of the same length, but never reaches back before T0.
3. **All other rules are unchanged.** Pauses, later losses, and unmarked gaps are measured as before.
4. **The supported formats are queried only if needed.** If the device's default format is 48 kHz and accepted, it is used at once. The result is the same as before, because that format was already the first choice.

## Alternatives

| Alternative | Why not |
|---|---|
| Only the faster format query | Opening a device still takes time, and some devices need the query |
| Open the microphone before the media pipeline starts | Changes the start order and the rollback for all modes; the first block would still arrive later than T0 |
| Cut silence at the start by its level | Would also cut silence that was really recorded |

## Limits

- The rule is meant for microphone-only recordings, the only mode the media pipelines accept today. `AudioTrack` does not know the mode, so it would apply the rule to the microphone of every mode. With video, that would shift audio against video by the time the microphone needs to open. Phase E has to decide the common beginning before it uses `AudioTrack` with video (REQ-TIME-04, roadmap E-4).
- The time to open the device is shorter but not zero, and it is not limited on WASAPI.

## Validation

- `framelet_core::audio_track::tests::waiting_for_the_device_is_not_part_of_the_track`, `the_track_begins_with_the_first_block_after_t0`, `a_pause_before_the_first_block_leaves_no_silence`, `loss_before_the_first_block_is_still_silence`, `loss_after_several_pauses_before_the_first_block_keeps_its_length`
- `framelet_capture_audio::cpal_backend::tests::a_suitable_default_is_used_without_asking_for_all_formats`
- `a_slow_microphone_leaves_no_silence_at_the_start` in `crates/media-gstreamer/tests/recording.rs`
