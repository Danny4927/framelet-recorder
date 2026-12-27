# Architecture Decision Records

ADRs record decisions that materially shape Framelet. Accepted records are immutable; supersede or amend them with a new ADR, and note the amendment in the amended record's status line.

| ID | Title | Status |
|---|---|---|
| [ADR-0001](ADR-0001-modular-monolith-and-ports-adapters.md) | Modular monolith and ports-and-adapters | Accepted |
| [ADR-0002](ADR-0002-core-owned-recording-lifecycle.md) | Core-owned recording lifecycle | Accepted |
| [ADR-0003](ADR-0003-safe-rust-and-platform-adapters.md) | Safe Rust and platform adapters | Accepted |
| [ADR-0004](ADR-0004-media-pipeline-selection-deferred.md) | Defer media pipeline selection | Accepted (defer) |
| [ADR-0005](ADR-0005-capture-media-contracts.md) | Owned media blocks and clock contracts | Accepted for PoC |
| [ADR-0006](ADR-0006-wayland-portal-poc.md) | Wayland portal PoC using lamco-wayland | Evaluation only |
| [ADR-0007](ADR-0007-lamco-pipewire-frame-delivery.md) | Do not use the lamco-pipewire 0.8.4 manager frame receiver | Accepted for PoC |
| [ADR-0008](ADR-0008-cpal-microphone-capture.md) | Evaluate CPAL for microphone capture | Evaluation only |
| [ADR-0009](ADR-0009-bounded-audio-block-transport.md) | Bounded worker-level audio block transport | Accepted for backend-neutral API |
| [ADR-0010](ADR-0010-binding-hexagonal-architecture-and-arc42.md) | Make hexagonal architecture and arc42 compliance binding | Accepted |
| [ADR-0011](ADR-0011-domain-driven-design.md) | Make Domain-Driven Design binding for the application domain | Accepted |
| [ADR-0012](ADR-0012-recording-core-port-boundaries.md) | Define granular Recording bounded-context ports | Accepted; decision 10 superseded by ADR-0017; decisions 3 and 4 amended by ADR-0020/ADR-0021; decision 7 amended by ADR-0023 |
| [ADR-0013](ADR-0013-media-pipeline-evaluation.md) | Evaluate GStreamer through an isolated media pipeline PoC | Proposed — evaluation only |
| [ADR-0014](ADR-0014-transactional-filesystem-storage.md) | Transactional filesystem recording storage | Accepted for the Phase 3 adapter slice; hand-off and abort semantics amended by ADR-0021 |
| [ADR-0015](ADR-0015-media-backend-evaluation-decision.md) | Complete media pipeline evaluation; keep production backend deferred | Accepted — evaluation decision only |
| [ADR-0016](ADR-0016-native-windows-title-bar.md) | Native dark Windows title bar | Accepted for the Windows desktop shell |
| [ADR-0017](ADR-0017-port-based-use-case-orchestration.md) | Orchestrate recording use cases through the granular ports | Accepted; supersedes ADR-0012 decision 10; call order amended by ADR-0020/ADR-0021 |
| [ADR-0018](ADR-0018-risk-first-resequencing-and-two-stage-media-decision.md) | Risk-first re-sequencing and a two-stage media backend decision | Accepted — planning/decision process |
| [ADR-0019](ADR-0019-slint-entry-points-deny-unsafe.md) | Slint-generated entry points use `deny(unsafe_code)` | Accepted — records existing exception |
| [ADR-0020](ADR-0020-bounded-data-plane-and-source-loss.md) | Core-owned bounded data plane, overload policy, and source loss | Accepted (2026-11-28, maintainer); amends ADR-0012 decision 3 and ADR-0017 decision 5 |
| [ADR-0021](ADR-0021-storage-media-hand-off-and-contract-suites.md) | Storage-to-media hand-off through the core, and shared port contract suites | Accepted (2026-11-28, maintainer); amends ADR-0012 decision 4, ADR-0014, ADR-0017 decision 5 |
| [ADR-0022](ADR-0022-cargo-mutants-mutation-testing.md) | Mutation testing of `framelet-core` with cargo-mutants | Accepted (2026-11-28, maintainer); decision 3 amended by ADR-0024 (full run weekly) |
| [ADR-0023](ADR-0023-toml-settings-persistence.md) | Persist recording settings as a TOML file in a dedicated settings adapter | Accepted; amends ADR-0012 decision 7 (settings port signature); decision 5 amended by ADR-0025 |
| [ADR-0025](ADR-0025-serde-pin-and-dependency-advisory-update.md) | Move the serde pin to 1.0.230 and update crates hit by advisories and yanks | Accepted (2026-12-11); amends ADR-0023 decision 5; cargo-vet handling is a recorded deviation (#74) |
| [ADR-0024](ADR-0024-github-issues-and-proof-of-delivery.md) | GitHub issues as the work queue, with proof of delivery in every issue | Accepted (2026-12-11, maintainer); supersedes the roadmap planning policy and former REQ-PROC-02 wording; amends ADR-0022 decision 3 |
| [ADR-0026](ADR-0026-audio-loss-discard-and-shared-clock.md) | Audio sample formats, audio-loss outcome, discard, countdown, and one shared clock | Accepted; amends ADR-0005, ADR-0012, ADR-0017, ADR-0020, ADR-0023 |
| [ADR-0027](ADR-0027-interim-wav-media-pipeline.md) | Interim WAV media pipeline for microphone recordings | Accepted; ended in the application by ADR-0034 |
| [ADR-0028](ADR-0028-cpal-microphone-adapter.md) | Production microphone adapter over CPAL | Accepted; supply-chain exceptions approved |
| [ADR-0029](ADR-0029-folder-dialog-and-videos-folder.md) | Native folder dialog and default videos folder | Accepted; amends ADR-0023 |
| [ADR-0030](ADR-0030-encoder-and-licence-matrix.md) | Encoder and licence matrix, default output formats | Accepted |
| [ADR-0031](ADR-0031-provisional-gstreamer-backend.md) | GStreamer as provisional media backend | Accepted (stage 1) |
| [ADR-0032](ADR-0032-gstreamer-microphone-adapter.md) | GStreamer adapter for microphone recordings, inside the restarted application | Accepted |
| [ADR-0033](ADR-0033-recoverability-of-failed-recordings.md) | Say what is left of a failed recording | Accepted; amends ADR-0021 |
| [ADR-0034](ADR-0034-restart-and-plugin-folder.md) | Restart at start, plugin folder, and the end of WAV in the application | Accepted |
| [ADR-0035](ADR-0035-overload-limits.md) | Limits when the encoder is too slow, and reporting of dropped video | Accepted |
| [ADR-0036](ADR-0036-project-licence.md) | Framelet is licensed under MIT or Apache-2.0 | Accepted |
| [ADR-0037](ADR-0037-recording-begins-with-first-audio.md) | A microphone recording begins with its first audio | Proposed |
| [ADR-0038](ADR-0038-screen-window-and-camera-capture.md) | Capture screens, windows, and cameras with GStreamer | Proposed; amends ADR-0031 and ADR-0028 |
| [ADR-0039](ADR-0039-video-timeline-composition-and-encoding.md) | Video timeline, camera bubble, and video encoding | Proposed |
| [ADR-0040](ADR-0040-recovery-of-interrupted-recordings.md) | Restore or discard interrupted recordings | Proposed; amends ADR-0014 and ADR-0033 |
| [ADR-0041](ADR-0041-packages.md) | Packages for Windows and Linux | Proposed |

Use the next sequential identifier. Each record states context, decision, alternatives, consequences, and validation.
