# ADR-0028: Production microphone adapter over CPAL

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer; the supply-chain exceptions below were approved on 23 December 2026
- **Builds on:** ADR-0008 (CPAL evaluation), ADR-0009 (callback ring), ADR-0020, ADR-0026
- **Related:** roadmap C1, criteria C-3 to C-6; REQ-FLOW-03 to REQ-FLOW-05, REQ-DEV-01, REQ-SEC-02; issues #39, #43, #44

## Context

The CPAL proof of concept showed that input devices can be read through a safe API on Windows and Linux. Production needs explicit device choice, format negotiation, a real-time-safe callback, and no silent loss.

## Decision

1. `crates/capture-audio` implements `MicrophoneCapturePort` with `cpal` pinned to `=0.18.2` and its `pipewire` feature on Linux. The library stays behind a private seam (`InputBackend`), so the capture contract suite runs without hardware.
2. **Data path:** callback → preallocated ring (2 seconds) → worker (10 ms poll) → core-owned `AudioSink`. The ring is first-party safe code over atomics; its production code is model-checked with `loom`.
3. **Only microphones are offered.** PipeWire sinks, monitors, other applications' capture streams, and pseudo default devices are filtered out; ALSA lists only `plughw` devices; WASAPI only capture endpoints. Loopback capture would be system audio, which is out of scope (REQ-SCOPE-01).
4. **Format:** 48 kHz if the device offers it, otherwise its default rate. Samples are converted to `f32` in the callback with plain arithmetic.
5. **Loss is explicit.** A full ring, a device overrun, a hole of more than 250 ms between callbacks, and non-finite samples are reported as lost frames.
6. **Device loss:** a disconnect or five seconds without any callback ends the stream as `SourceLost`. CPAL's PipeWire host also reports its own teardown as a disconnect; the adapter therefore announces that it is closing before it drops the stream.

### Real-time review of the callback (C-4)

The callback path is `AudioTap::deliver` → `Producer::push`, plus the flag setters of `StreamStatus`.

| Rule | Argument |
|---|---|
| No allocation | The ring's buffer is allocated before the stream is built; the path constructs no `Vec`, `String`, `Box`, or error value. |
| No lock, no wait | Only atomic loads and stores; a full ring returns at once and counts the loss. |
| No I/O, no logging | None on the path. |
| No panic | No indexing that can fail, no `unwrap`; checked by the workspace Clippy lints. |
| Bounded work | One pass over the samples the device delivered. |

An allocation-counting test would need an `unsafe impl GlobalAlloc`, which the project forbids. The argument above is the documented static argument C-4 allows; it needs the reviewer's confirmation.

## Dependency review

| Crate | Use | Licence | Remarks |
|---|---|---|---|
| `cpal` 0.18.2 | device access | Apache-2.0 | maintained by RustAudio; contains unsafe FFI to WASAPI, ALSA, and PipeWire |
| `pipewire`, `libspa` 0.10.1 | Linux, via `cpal` | MIT | freedesktop.org project; FFI; built with `system-deps` |
| `alsa` 0.11.0 | Linux, via `cpal` | Apache-2.0/MIT | FFI |
| `target-lexicon` 0.13.5 | build-time only, via `system-deps` | Apache-2.0 WITH LLVM-exception | licence allowed for this crate only |
| `loom` 0.7.2 | tests only | MIT | never in the application |

`cargo audit --deny unsound`, `cargo deny check`, and `cargo vet` pass. On 23 December 2026 the maintainer approved:

- 34 `cargo vet` exemptions for the exact versions added by this ADR and ADR-0029 and their transitive crates (crates used only by tests with `safe-to-run`). An exemption is **not** a review; the crates belong to the unaudited baseline.
- `Apache-2.0 WITH LLVM-exception` as an exception for `target-lexicon` only.

## Alternatives

- **CPAL without the `pipewire` feature:** avoids `target-lexicon` and the FFI crates above, but on PipeWire desktops the user sees raw ALSA hardware names, and a device in use by another program cannot be opened.
- **Direct `pipewire` and `wasapi` crates:** two adapters to maintain, no safety gain.
- **`rtrb` or `ringbuf`:** a dependency with internal `unsafe` for about 200 lines of safe code.

## Consequences

Tested here only against a virtual PipeWire source and scripted devices. On Windows the automated tests pass in CI; the application and a WASAPI device have not been run. C-5 and C-6 stay open until evidence records from real devices exist.

## Validation

`framelet_capture_audio::tests::microphone_adapter_fulfils_the_capture_contract`, `framelet_capture_audio::ring::loom_tests::records_are_never_torn_reordered_or_lost_silently`, `framelet_capture_audio::tests::*`, and the opt-in device test `crates/capture-audio/tests/device.rs` (`FRAMELET_MICROPHONE_TEST=<part of the name>`).
