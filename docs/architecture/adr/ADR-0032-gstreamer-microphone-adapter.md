# ADR-0032: GStreamer adapter for microphone recordings, inside the restarted application

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer
- **Related:** ADR-0020, ADR-0021, ADR-0027, ADR-0030, ADR-0031; REQ-MEDIA-02, REQ-MEDIA-03, REQ-SEC-03; roadmap D-2; issue #51

## Context

ADR-0031 chose GStreamer and left two things to D-2: the adapter itself, and which process runs GStreamer. The WAV pipeline (ADR-0027) already placed audio on the recording timeline; a second pipeline must not do this differently.

## Decision

1. **`crates/media-gstreamer`** implements `MediaPipelinePort` for the microphone mode and rejects every other configuration with `Unsupported`.
2. **Format by what is installed:** AAC in fragmented MP4 (`.m4a`) if the system's AAC encoder is registered, otherwise Opus in WebM (`.webm`). Only Windows has that encoder. Both encode on the CPU; no hardware encoder is used or assumed. The composition root learns the format before recording and has to show the fallback on Windows (ADR-0030).
3. **The core places the audio.** The new aggregate `framelet_core::audio_track::AudioTrack` decides silence, overlap, and errors for each block. Both pipelines use it, with the rules of ADR-0027, decision 4.
4. **Encoder input:** always 48 kHz and 32-bit float. Mono and stereo are kept. More channels are mixed to mono in equal parts, because devices report no reliable speaker layout.
5. **Bounded:** at most one second of audio waits in GStreamer; beyond that the core's queue fills and marks losses. No progress for five seconds, or ten seconds without completing the file, is an `EncoderFailed`.
6. **GStreamer runs in the application's own process.** At its start the application starts itself again with the environment of the `PluginPolicy` (ADR-0031). `PluginPolicy::initialize` refuses any other environment and returns the `MediaRuntime`, without which no pipeline can be created.
7. **The desktop application still records WAV.** ADR-0031 allows the switch only after D-3. The restart of decision 6, finding the plugin folder, and showing the format belong to that change.

## Why not a separate media process

It would survive a crash inside a codec. But every video frame would have to be copied to it, about 190 MB per second for 1080p at 60 frames in NV12. Shared memory needs `unsafe` code, which is forbidden, and the bounded queues, timestamps, and errors would need a protocol of their own. The gain is limited: files are written in pieces, so a crash costs about the last second. If crashes turn out to be common, only this adapter and the composition root change.

## Alternatives

| Alternative | Why not |
|---|---|
| Copy the placement code of the WAV pipeline | Two versions of a business rule, in adapters |
| `appsink` and writing the file in Rust | The muxers go back and rewrite parts of the file; this would have to be rebuilt |
| Keep the device's sample rate | Opus rejects 44.1 and 96 kHz; the nearest accepted rate can lose high tones |
| `gstreamer::Bus::timed_pop_filtered` with a zero timeout to look for errors | In 0.25.4 it returns without looking, so a full disk went unnoticed. `pop_filtered` is used; `full_storage_is_reported_as_such` covers it |

## Dependency review

ADR-0031 reviewed the backend. Direct dependencies now are `gstreamer` `=0.25.4` and `gstreamer-app` `=0.25.2`; `gstreamer-video` follows with video. They bring 18 packages that no imported audit covers and that have `cargo vet` exemptions, approved by the maintainer on 23 December 2026:

| Packages | Licence | Role |
|---|---|---|
| `gstreamer`, `gstreamer-app`, `gstreamer-base` | MIT or Apache-2.0 | safe API |
| `gstreamer-sys`, `gstreamer-app-sys`, `gstreamer-base-sys` | MIT | FFI |
| `glib`, `glib-macros`, `glib-sys`, `gobject-sys`, `gio-sys` | MIT | object system of GStreamer |
| `system-deps` | MIT or Apache-2.0 | build time, finds the native libraries |
| `atomic_refcell`, `kstring`, `muldiv`, `num-integer`, `num-rational`, `option-operations` | MIT or Apache-2.0; `muldiv` MIT | small helpers of the above |

`cargo deny check` and `cargo audit --deny unsound` pass with the unchanged configuration. The `*-sys` packages are FFI by nature and the safe crates contain `unsafe`; they have not been audited line by line. `ffmpeg` is a test tool only and is not shipped.

Building the workspace now needs GStreamer's development files, on Windows as well. CI installs the pinned version (`.github/actions/windows-gstreamer`).

## Consequences

- The plugin rules moved from the evaluation (`poc/media-gstreamer/src/plugin_policy.rs`, named in ADR-0031) into the crate.
- The session handling of the two pipelines looks alike until WAV is removed or kept as a diagnostic option.
- A quota error (`EDQUOT`) arrives as a general write error, because GStreamer does not distinguish it; WAV reports it as full storage.
- If the operating system blocks a write forever, stopping GStreamer can block too.

## Validation

- Shared media contract suite and synthetic recordings, inspected with `ffprobe` and decoded with `ffmpeg`: `crates/media-gstreamer/tests/recording.rs`. Each test runs in a process prepared by the policy that sees only the allowed plugins.
- Plugin rules: `framelet_media_gstreamer::plugin_policy::tests`. The two tests with a planted plugin run on Linux; on Windows only GStreamer itself was checked this way (`poc/encoder-matrix/plugin_paths.py`), not this crate.
- Placement: `framelet_core::audio_track::tests`, and the unchanged worker tests of the WAV pipeline.
- Open: playback in two players per system, real devices, D-3 to D-6.
