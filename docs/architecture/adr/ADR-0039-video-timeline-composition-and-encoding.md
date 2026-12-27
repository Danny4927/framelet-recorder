# ADR-0039: Video timeline, camera bubble, and video encoding

- **Date:** 27 December 2026
- **Status:** Proposed
- **Related:** ADR-0020, ADR-0026, ADR-0030, ADR-0032, ADR-0035, ADR-0037; REQ-PIP-01 to REQ-PIP-07, REQ-TIME-06, REQ-TIME-07, REQ-MEDIA-01, REQ-UX-09; roadmap E, G

## Context

Screens send pictures only when something changes, cameras send them at their own pace, and the microphone sends samples. All of it has to become one file whose picture and sound stay together, also after a pause.

## Decision

1. The core owns the rules. `VideoTrack` (aggregate) gives the finished video exactly 30 slots per second and names for each slot the instant it shows, with pauses left out. The media adapter shows the newest picture that is not younger. A slow source repeats its picture, a fast one skips some, and pictures from a pause are never shown.
2. `VideoTrack` and `AudioTrack` start at the same instant: the first one for which every chosen source has delivered. The rule of ADR-0037, that a track begins with its first block, is right for sound alone; with a picture it would move sound against the picture. Therefore `AudioTrack::beginning_at` fixes the beginning, and silence fills the short time until the first block. A microphone that delivers nothing for five seconds is an error, not a silent file.
3. The worker stays 100 ms behind the present, so that late pictures and pauses are known in time. If the encoder falls more than 500 ms behind, slots are left out; time stays correct, and dropped pictures are counted and reported (ADR-0035).
4. `framelet_core::composition` places pictures with integer arithmetic. The first picture decides the output size, limited by the quality: 1280 × 720 at 3 Mbit/s ("Kompakt"), 1920 × 1080 at 6 Mbit/s ("Standard", default), or 1920 × 1080 at 12 Mbit/s ("Hoch"). Odd sides grow by one black pixel. Small sources are not enlarged. A window that changes its size is fitted into the size chosen at the start.
5. **Camera bubble:** the whole camera picture, never cropped, 15, 20 (default), or 30 % of the output width, in one of four corners (default bottom right), 2 % away from the edges, at most half of the output height. It is a rectangle.
6. Pictures are composed in main memory in safe Rust. No graphics interface is needed (REQ-PIP-07), and the result is the same on every computer.
7. **Encoders:** `mfh264enc` with AAC in fragmented MP4 on Windows; VP9 (realtime settings) with Opus in WebM on Linux, and on Windows when no H.264 encoder works. At the start a short test encodes three pictures; if no encoder works, the modes with a picture are switched off with a reason and the microphone mode stays.
8. Losing the optional microphone does not end the recording: silence takes its place and the window says so.
9. Settings store quality, corner, size, mirrored preview, and the optional microphone. Schema version 1 stays; the new keys are optional.

## Alternatives

- **GStreamer's `compositor` and live clock:** fewer lines, but pauses, gaps, and start would follow GStreamer's rules and could not be tested without it.
- **Variable frame rate:** smaller files for still screens, but some players and editors handle it badly.
- **A round bubble:** needs transparency and smooth edges; not asked for by the specification.
- **Cropping the camera to a square:** cuts off what the user sees in the preview.

## Consequences

- A still screen costs encoder time for repeated pictures; they are shared, not copied.
- Pictures are processed on the processor. 4K screens are scaled by the graphics card first on Windows, on Linux by GStreamer.

## Validation

- Core: `framelet_core::video_track::tests::a_pause_takes_no_place_in_the_video`, `framelet_core::video_track::tests::slots_are_a_thirtieth_of_a_second_apart_without_drift`, `framelet_core::composition::tests::every_corner_and_size_has_its_place`.
- Composition: `framelet_media_gstreamer::compose` tests with golden frames for every corner and size.
- Real encoder: `framelet_media_gstreamer::video_tests::picture_and_sound_stay_together_and_a_pause_leaves_no_trace`, `framelet_media_gstreamer::video_tests::sound_waits_for_a_picture_that_comes_later`, `framelet_media_gstreamer::video_tests::the_camera_covers_its_corner_of_the_screen`, `framelet_media_gstreamer::video_tests::a_window_that_changes_its_size_stays_complete`.
- [Windows 11 run of all four modes](../../verification/evidence/2026-12-27-windows-all-modes.md). Drift over long recordings is not measured (REQ-TIME-04, REQ-TIME-05, REQ-TIME-09 stay open).
