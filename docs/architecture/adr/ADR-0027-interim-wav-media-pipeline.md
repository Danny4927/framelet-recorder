# ADR-0027: Interim WAV media pipeline for microphone recordings

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer
- **Related:** ADR-0018 (two-stage media decision), ADR-0020, ADR-0021, ADR-0026; roadmap C1, criteria C-2 and C-3; issue #40

## Context

Phase C proves the whole path from device to published file before the compressed media backend is chosen (Phase D). That needs a `MediaPipelinePort` implementation without a codec decision.

## Decision

1. `crates/media-wav` implements `MediaPipelinePort` for the microphone mode only and rejects every other configuration with `Unsupported`. It has no third-party dependency.
2. The device's sample format is written unchanged. The UI and the documentation call WAV an interim format; SPECIFICATION.md §6.3 stays the target (since ADR-0030: AAC in M4A on Windows, Opus in WebM on Linux).
3. One worker thread per recording owns the stream and the file. Commands travel on a bounded channel separate from audio.
4. Audio is placed by the core's `RecordingTimeline`. Paused audio is cut to the sample; marked loss becomes silence of the same length; an unmarked gap of more than one second fails with `PipelineOverrun` instead of hiding it. Differences up to 5 ms are treated as timestamp jitter.
5. The header is refreshed every five seconds, so a recording interrupted by a crash is a playable WAV file up to that point. The publication step is unchanged.
6. The header reserves room for a `ds64` chunk. Beyond 4 GiB the file becomes RF64 instead of overflowing its size fields.
7. A recording without any audio fails with `EncoderFailed`; an empty file is never published.

## Alternatives

- **`hound`:** no RF64, no header refresh during recording, and a new dependency for about 200 lines.
- **Wait for the GStreamer decision:** contradicts the risk-first order of ADR-0018.

## Consequences

Files are large (about 23 MB per minute for 48 kHz stereo `f32`). For more than two channels the plain header does not name a speaker layout. The crate is removed or kept as a diagnostic option when Phase D delivers the target formats.

## Validation

Shared media contract suite (`crates/media-wav/tests/contract.rs`), `framelet_media_wav::worker::tests::*`, `framelet_media_wav::wav::tests::*`, and inspection with `ffprobe` in the [container record](../../verification/evidence/2026-12-23-linux-container-microphone-wav.md).
