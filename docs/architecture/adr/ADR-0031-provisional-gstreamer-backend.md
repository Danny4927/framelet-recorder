# ADR-0031: GStreamer as provisional media backend

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer, including the changed order of the ADR-0018 gates
- **Stage:** 1 of 2 (ADR-0018); production approval stays with Phase H
- **Amends:** ADR-0018 decision 2, stage 1 (order of the gates); replaces the deferral in ADR-0004 and ADR-0015 for stage 1 only
- **Related:** ADR-0013, ADR-0020, ADR-0021, ADR-0030; REQ-SEC-02, REQ-SEC-03; roadmap D-1; issue #50

## Context

ADR-0030 fixes the formats: MP4 with H.264 and AAC through Media Foundation on Windows, WebM with VP9 and Opus on Linux. A backend must provide both, through a safe Rust API, and must be replaceable.

## Decision

1. **GStreamer through `gstreamer-rs`** is the provisional backend.
2. **One crate:** only the future `crates/media-gstreamer` may depend on it. `scripts/check-architecture.py` enforces this for GStreamer, GLib, and FFmpeg packages, also when a dependency is renamed. The isolated evaluation `poc/media-gstreamer` is the only exception. No backend type crosses the media port.
3. **Exact versions** (table below). Rust crates are pinned with `=`.
4. **Fixed plugin set** (table below). The adapter checks at start that every element exists and that no other folder supplied a plugin.
5. **Plugin folder:** see "Plugin loading".
6. **Files are written unbuffered** (`filesink buffer-mode=unbuffered`), with MP4 fragments of one second. With the default 64 KiB buffer, a killed M4A recording lost up to four seconds and was empty at first; unbuffered, the loss was about one second. Measured on Linux with sound only; D-2 repeats it for video and on Windows.
7. **No GStreamer dependency is added by this ADR.** It arrives with the adapter in D-2, together with its `cargo vet` entries, which need the maintainer's approval.

### Change to the order in ADR-0018

ADR-0018 asks for a stress test and a clean-machine installation *before* the backend may be used in the adapter crate. Both need the adapter to exist. New order: the adapter is built first; the desktop application switches from WAV to it only after D-2 and D-3 are proven; D-4 and D-5 must pass before Phase D closes. If one fails, only the adapter is replaced.

## Versions

| Part | Version | Source | Licence |
|---|---|---|---|
| `gstreamer`, `gstreamer-video` | 0.25.4 | crates.io, 21 September 2026 | MIT or Apache-2.0 |
| `gstreamer-app` | 0.25.2 | crates.io, 11 May 2026 | MIT or Apache-2.0 |
| GStreamer for Windows | 1.28.10, MSVC x86_64 | official installer; its SHA-256 is pinned in `encoder-matrix.yml` and was equal to the value published next to the installer on 23 December 2026 | LGPL-2.1-or-later (core and the plugins below) |
| GStreamer for Linux | 1.24 or later, from the distribution | tested with Ubuntu 24.04, 1.24.2-1ubuntu0.3 | as above |

On Windows the needed files are shipped with Framelet, unchanged and as separate DLLs. On Linux the package depends on the distribution's GStreamer packages, so security fixes arrive with system updates.

## Plugin set

| Plugin | Elements | Windows | Linux | Plugin licence | Contains or uses |
|---|---|---|---|---|---|
| coreelements | queue, filesink | yes | yes | LGPL | — |
| app | appsrc | yes | yes | LGPL | — |
| videoconvertscale | videoconvert | yes | yes | LGPL | — |
| audioconvert, audioresample | same names | yes | yes | LGPL | — |
| mediafoundation | mfh264enc, mfaacenc | yes | — | LGPL | encoders of Windows |
| isomp4 | mp4mux | yes | — | LGPL | — |
| videoparsersbad, audioparsers | h264parse, aacparse | yes | — | LGPL | — |
| vpx | vp9enc, vp8enc | fallback | yes | LGPL | libvpx, BSD-3-Clause |
| opus | opusenc | fallback | yes | LGPL | libopus, BSD |
| matroska | webmmux | fallback | yes | LGPL | — |

No GPL plugin is included. Recording with nothing but these plugins worked for all four outputs ([evidence](../../verification/evidence/2026-12-23-media-backend.md)).

**Redistribution on Windows:** the LGPL asks for the licence texts, a notice, the source or an offer for it, and that users can replace the libraries. Separate DLLs meet the last point. The BSD libraries need their notices. This is an engineering reading, not legal advice; the notices are part of D-5. The patent question for H.264 and AAC stays open (ADR-0030).

## Plugin loading (REQ-SEC-03)

By default GStreamer also takes plugins from a folder in the user's home directory and runs their code while scanning. A test confirms it: a planted copy of a plugin is used **instead of** the installed one. The same happens on Linux and on Windows, and stops with the settings below ([evidence](../../verification/evidence/2026-12-23-media-backend.md)).

GStreamer reads its folders from environment variables only, before it starts. Changing the environment of the running process is `unsafe` in Rust 2024 and therefore not allowed here. So:

1. The process that uses GStreamer is started with a prepared environment: all `GST_*` variables removed, the plugin folder set to the installation folder, and a private, new plugin cache.
2. Before `gst::init`, the adapter checks that exactly these settings are present. Otherwise it reports a typed error and GStreamer never runs.
3. After `gst::init`, it checks that every registered plugin comes from that folder.

`poc/media-gstreamer/src/plugin_policy.rs` implements and tests this as a prototype; production code does not enforce it until D-2 moves it into `crates/media-gstreamer`. The Rust tests run on Linux; on Windows the same settings were checked with `poc/encoder-matrix/plugin_paths.py`. The tests include a planted plugin, an added search path, a foreign cache, and a missing element. Which process this is, the restarted application or a separate media process, is decided in D-2. A separate process would also protect the application from a crash in a codec.

Limits: the installation folder must be writable by administrators only, which D-5 has to prove. Someone who can already change the program or its environment is not stopped.

## Dependency review

| Question | Finding |
|---|---|
| Why needed | No reviewed pure Rust stack encodes H.264 through the system and VP9 and Opus, and writes MP4 and WebM |
| Maintenance | Rust crates released in May and September 2026; GStreamer 1.28.10 released on 10 December 2026, according to the project's site as shown in search results |
| Licences | 46 packages in the Rust tree, all under MIT, Apache-2.0, Unlicense, or Unicode-3.0; `cargo deny` licences and sources pass with the repository's `deny.toml` |
| RustSec | `cargo audit` on the evaluation's lock file: 67 packages, no finding on 23 December 2026 |
| Native advisories | GStreamer publishes many. The Windows runtime must be updated with every security release; Framelet has no update check, so this means a new Framelet release |
| Unsafe code and FFI | The `*-sys` crates are FFI bindings and the safe crates contain `unsafe` internally. First-party code stays under `forbid(unsafe_code)`; the evaluation shows that this is enough |
| Platforms | Linux: evaluation tests in CI. Windows: the encoders and the allowed plugin set run on a runner with 1.28.10; the Rust bindings have not been built there yet |

## Evidence for the ADR-0018 gates

| Gate | State |
|---|---|
| Recording in the target format with inspection | done with GStreamer's tools ([Linux](../../verification/evidence/2026-12-23-linux-encoder-matrix.md), [Windows](../../verification/evidence/2026-12-23-windows-encoder-matrix.md)); through Rust only VP8 and Vorbis; D-2 |
| Encoder, sink, timeout, and interruption failures | missing encoder, sink error, killed process, and missing end of stream observed; encoder error during a recording open; D-3 |
| Bounded queue under stress | bounded queue tested in the evaluation; sustained load open; D-4 |
| Clean-machine installation | open; D-5 |

## Alternatives

| Alternative | Why not |
|---|---|
| FFmpeg (`ffmpeg-next` 9.1.0, `rsmpeg` 0.18.0) | Can do both formats. Licence depends on the build options, so Framelet would have to build and maintain FFmpeg for Windows itself. No evaluation exists |
| Media Foundation directly, something else on Linux | The Windows API is `unsafe` to call, which is forbidden in first-party code; two backends to maintain |
| Pure Rust | No system H.264 encoder and no complete, reviewed VP9 encoder were found in the earlier comparison (ADR-0015); not re-examined |
| Keep WAV | Large files, no video |

## Consequences

- Framelet for Windows grows by about 18 MB of native files, and somewhat more with the WebM fallback.
- D-2 starts with the adapter crate and the choice of the process.
- The core, the ports, and the other adapters do not change.
- Going back means removing one crate and the packaging files; until D-2 is proven, WAV stays the application's output.

## Sources

- [GStreamer](https://gstreamer.freedesktop.org/) and [1.28 release notes](https://gstreamer.freedesktop.org/releases/1.28/), read as search results
- crates.io index entries of the crates named above
- Plugin licences as reported by `gst-inspect-1.0`
