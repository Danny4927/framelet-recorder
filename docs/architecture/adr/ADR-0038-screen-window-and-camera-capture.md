# ADR-0038: Capture screens, windows, and cameras with GStreamer

- **Date:** 27 December 2026
- **Status:** Proposed
- **Amends:** ADR-0031 (a second crate may use GStreamer; more plugins), ADR-0028 (new `cargo vet` exemptions)
- **Related:** ADR-0003, ADR-0020, ADR-0034; REQ-MODE-SCREEN, REQ-MODE-CAM, REQ-CAP-01, REQ-CAP-05, REQ-DEV-02; roadmap B1, B2, E1, E2, F; issues #36, #37, #57

## Context

Screen and webcam recording need the capture interfaces of the operating system. Calling Windows Graphics Capture or Media Foundation directly is `unsafe`, which first-party code must not be. Roadmap spikes B1 and B2 asked whether a safe way exists. GStreamer is already approved and shipped for encoding, and its safe Rust bindings also offer capture elements.

## Decision

1. A new crate `crates/capture-gstreamer` implements `ScreenCapturePort`, `CameraCapturePort`, and `CameraPreviewPort`. It does not depend on `media-gstreamer`; both see only the core. `scripts/check-architecture.py` allows GStreamer in these two crates and nowhere else.
2. **Windows screens** are read with the desktop duplication API and **windows** with Windows Graphics Capture, both through `d3d11screencapturesrc`. The graphics card scales the picture to the chosen quality before it is copied to main memory.
3. **Linux** asks the XDG desktop portal through `ashpd`. The user chooses a screen or window in the dialog of the desktop, and `pipewiresrc` delivers exactly that stream. The permission is not stored: every recording asks again. Without a Wayland session screen modes are reported as unsupported. **X11 is not supported.**
4. **Cameras** come from Media Foundation (Windows) and V4L2 (Linux). Only a format the camera reports is requested: at least 30 pictures per second first, then the largest up to 1280 × 720, then uncompressed before JPEG.
5. The core gets `ScreenCapturePort::select`, called before anything is reserved. On Linux it shows the dialog. A dismissed dialog is `SelectionCancelled`: nothing was started and the window says so without an error.
6. One thread per open device passes pictures on. Preview and recording share a camera, because most cameras can be opened only once. The preview gets smaller copies, at most one is waiting, and it can be mirrored; the recording is never mirrored.
7. Every picture becomes an owned BGRA `VideoFrame`. Size, stride, and length are checked before memory is reserved.
8. Lost sources: a camera that sends nothing for five seconds counts as disconnected. A screen may be silent, because nothing changes; it is lost when GStreamer reports an error or the end.

## Permission on Windows

Windows has no picker that a desktop program can use without `unsafe` code, and desktop duplication shows no yellow border. Framelet therefore lists screens and windows itself, records only after "Aufnahme starten", and shows the running recording in its window. This is the usual behaviour of recorders on Windows, but it is weaker than the dialog on Linux. Camera and microphone access follow the privacy settings of Windows.

## Dependency review

| Package | Use | Licence | Notes |
|---|---|---|---|
| `gstreamer-video` 0.25.4 (and `-sys`) | layout of pictures | MIT or Apache-2.0 | same project and release as the approved `gstreamer` |
| `winsafe` 0.0.29 | Windows: titles and visibility of open windows, nothing else | MIT | safe API over Win32, about 3400 uses of `unsafe` inside; one maintainer; version below 0.1 |
| `ashpd` 0.14.3 | Linux: portal dialog | MIT | established portal library; only the feature for screen capture is enabled |
| `pollster` 1.0.3 | Linux: waits for the portal's answer on a worker | MIT or Apache-2.0 | was already in the lock file |
| `zbus` 6.9.0, `zbus_macros` 6.9.0, `zbus_utils` 6.2.0 | Linux, through `ashpd`: D-Bus | MIT | second major version next to 5.19.0, which Slint's accessibility uses |
| `zruntime` 0.2.5, `zocket` 0.2.2 | Linux, through `zbus` | MIT | from the `zbus` project; young crates with little public review |
| `windows-sys` and `windows-link` 0.101.0 | never built for Linux; `zbus` names them for Windows only | MIT or Apache-2.0 | from Microsoft |

Read: licence, origin, build scripts (none in the packages above except the GStreamer bindings), and amount of `unsafe`. **Not done:** `cargo audit`, `cargo deny`, and `cargo vet` were not available on the development computer. The eleven new `cargo vet` exemptions (and the one of `zcheapstr`, moved to 1.4.0) are not a review and need the maintainer's approval. RUSTSEC-2026-0724 (26 December 2026: a message with an unknown field cuts a program off from D-Bus) is fixed in `zbus` 6.9.0, which is used here. `zbus` 5.19.0, which Slint 1.18.1 brings for accessibility, is affected too, was there before, and has no corrected version 5; it stays until Slint moves on.

**Exception for RUSTSEC-2026-0724.** On 27 December 2026 the maintainer approved ignoring this advisory in `.cargo/audit.toml` and `deny.toml`. ADR-0025 rejected such exceptions, but there corrected versions existed; here none fits Slint. What stays open: on Linux, another program on the same bus can cut Slint's own D-Bus connections off, such as the one for accessibility. The screen portal is not affected, because it uses `zbus` 6.9.0. The exception applies to every version of `zbus`, so a return to an affected version 6 would not be reported. Remove it from both files as soon as Slint uses `zbus` 6.9.0 or newer.

No package opens a network connection: `zbus` talks to the session bus of the desktop.

Additional GStreamer plugins on Windows, all LGPL and from the same installer: `d3d11`, `jpeg` (uses libjpeg-turbo, BSD/IJG), and `videotestsrc`. Linux additionally needs `gstreamer1.0-pipewire`.

## Alternatives

| Alternative | Why not |
|---|---|
| `windows` crate | capture calls are `unsafe` |
| `windows-capture` | large `unsafe` parts and a second path for textures; one more capture library to maintain |
| `nokhwa` | another library per system, while Media Foundation and V4L2 are already in GStreamer |
| `lamco-wayland` and a separate PipeWire client (ADR-0006, ADR-0007) | more code of our own for what `pipewiresrc` does |

## Consequences

- One native runtime for capture and encoding; its security updates matter more (arc42 §11).
- Pictures pass through main memory. Measured cost: see the evidence.
- **The Linux part has not been compiled or run on Linux by the author of this change.** CI compiles it. E-3, E-5, F-4, and F-5 stay open.

## Validation

- `framelet_capture_gstreamer::tests::screen_adapter_fulfils_the_capture_contract`, `framelet_capture_gstreamer::tests::camera_adapter_fulfils_the_capture_contract`, `framelet_capture_gstreamer::tests::a_dismissed_question_is_reported_and_opens_nothing`, `framelet_capture_gstreamer::tests::preview_and_recording_share_one_camera`, `framelet_capture_gstreamer::frame::tests::every_small_layout_matches_a_pixel_by_pixel_copy`, `framelet_capture_gstreamer::modes::tests::the_largest_fluent_picture_within_the_limit_wins`.
- Opt-in device test `crates/capture-gstreamer/tests/devices.rs`.
- [Windows 11 run of all four modes](../../verification/evidence/2026-12-27-windows-all-modes.md).
