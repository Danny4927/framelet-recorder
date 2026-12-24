# ADR-0035: Limits when the encoder is too slow, and reporting of dropped video

- **Date:** 23 December 2026
- **Status:** Accepted — 24 December 2026, decided by the maintainer
- **Related:** ADR-0020, ADR-0026, ADR-0031, ADR-0032, ADR-0033, ADR-0034; REQ-FLOW-01 to REQ-FLOW-03; roadmap D-4; issue #53

## Context

ADR-0020 bounds every queue, but not the time that stopping takes. The audio queue holds 1024 blocks, about ten seconds from most devices. An encoder that is too slow had as long as it wanted to work through them: at a third of real time the stop took half a minute, and with an even slower one there was no limit. Dropped video frames were counted by the queue, but nobody was told.

## Decision

1. **Stop has a deadline.** Once capture has stopped, the queued audio must be encoded within ten seconds; finishing the file may take ten more (ADR-0032). So stopping ends within about 20 seconds, whatever the encoder does.
2. **A missed deadline is a failure,** `PipelineOverrun`. Nothing is published and the unfinished file stays, as for every other failure (ADR-0033). The user reads that the computer was overloaded.
3. **Overload during the recording is not a failure.** Lost audio is replaced with silence, counted, and reported; the recording is degraded (ADR-0026). A short overload must not end a long recording.
4. **Dropped video is reported the same way.** The aggregate records a `VideoLoss` with the number of discarded frames of all video sources; the core publishes `VideoLost` before the outcome, and the recording is degraded.
5. **Pause, resume, and discard do not wait for the encoder.** They use a path of their own next to the media queue.

## Alternatives

| Alternative | Why not |
|---|---|
| Publish what was encoded in time | A recording that lacks its last seconds would look complete |
| Wait without a limit | The window would say that it is finishing, with no end; closing the program would wait too |
| Smaller audio queue | Shorter stops, but short overloads would lose audio they survive today |
| End the recording at the first loss | One busy second would cost an hour of recording |

## Limits

- If the operating system blocks a write forever, stopping GStreamer can block too (ADR-0032). The deadline does not help then.
- The number of blocks per second depends on the device, so ten seconds is typical, not guaranteed.
- No video encoder exists yet. The video part is tested with the core's queue and a slow stand-in consumer; Phase E has to repeat it with the real encoder. The window has no text for dropped frames yet, because it cannot record video yet.

## Validation

Encoders slowed down on purpose, with the application core and real files; CI jobs "linux" and "windows":

- `framelet_media_gstreamer::load_tests::repeated_overload_is_bounded_and_every_lost_block_is_reported`: three overloads of 15 s of audio each; high-water mark 1024 of 1024 blocks, every rejected block reported, file of full length.
- `framelet_media_gstreamer::load_tests::stop_ends_in_time_although_the_encoder_is_too_slow`: pause and resume within one second each, stop within 20 seconds, unfinished file playable.
- `framelet_media_gstreamer::load_tests::discard_does_not_wait_for_a_slow_encoder`: within two seconds.
- `framelet_core::data_plane::tests::a_slow_video_consumer_gets_new_frames_and_every_drop_is_counted`, `framelet_core::application::tests::dropped_video_frames_of_all_sources_complete_degraded`, `framelet_core::domain::tests::video_loss_is_recorded_only_while_finalizing_a_video_recording`.
