# Framelet

**A lightweight, privacy-first screen recorder built with Rust.**

Framelet is a local-first desktop application for Windows and Linux. It focuses on four recording modes:

1. Screen recording
2. Microphone-only recording
3. Webcam recording
4. Screen recording with a webcam overlay

Framelet intentionally excludes cloud services, accounts, uploads, collaboration features, AI processing, and in-app video editing from its MVP.

## Project goals

- Minimal, easy-to-use desktop UI.
- Low idle and recording resource usage.
- Local recording files; no network dependency.
- Explicit, operating-system-mediated capture permissions.
- Rust-first implementation.
- No `unsafe` in first-party Rust code.
- Audited and deliberately limited dependencies.

## Supported platforms

- **Windows 10/11** — primary target.
- **Linux** — Wayland is a first-class target; X11 support is separately evaluated.

**macOS is explicitly out of scope and will not be supported.**

## MVP recording modes

| Mode | Video | Audio |
|---|---|---|
| Screen | Selected display/window/source | Optional microphone |
| Microphone | — | Selected microphone |
| Webcam | Selected camera | Optional microphone |
| Screen + webcam | Screen with composited camera bubble | Optional microphone |

System audio capture is out of scope.

## Status

**Microphone recording works from the desktop application:** device selection, optional countdown, start, pause, resume, stop, discard, a selectable output folder, and recovery of interrupted recordings. Files are M4A (AAC) on Windows and WebM (Opus) on Linux. It has been run on Linux with a virtual microphone; real devices and Windows are not validated yet. Screen, webcam, and picture-in-picture recording are not implemented and are shown as unavailable. GStreamer is the provisional media backend (ADR-0031). There is no installer yet. See the [implementation roadmap](docs/architecture/implementation-roadmap.md).

## Documentation

- [Architecture (arc42 + ADRs)](docs/architecture/README.md)
- [Transactional filesystem storage adapter](crates/storage/README.md)
- [Product and technical specification](SPECIFICATION.md)
- [Security policy and engineering rules](SECURITY.md)
- [Capture backend PoCs](docs/CAPTURE_POC.md)
- [GStreamer media pipeline PoC](poc/media-gstreamer/README.md)
- [Microphone PoC guide](poc/microphone-cpal/README.md)
- [Linux installation plan (Arch Linux / CachyOS)](docs/LINUX_INSTALLATION.md)
- [Real-device testing](docs/REAL_DEVICE_TESTING.md)
- [Contributor and AI-agent instructions](AGENTS.md)

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT license](LICENSE-MIT)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Framelet by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

Third-party components keep their own licenses; see [ADR-0036](docs/architecture/adr/ADR-0036-project-licence.md). The user interface is built with Slint, used under the Slint Royalty-free License 2.0:

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## Development workspace

Start the application with `cargo run -p framelet-desktop`. On Linux, building and testing needs the packages in `scripts/install-linux-build-deps.sh`. On Windows it needs GStreamer 1.28.10 (MSVC, with development files) and ffmpeg; `.github/actions/windows-gstreamer/action.yml` shows the installation, including the `PATH` and `PKG_CONFIG_PATH` settings.

Framelet also needs GStreamer at run time and uses only the plugins that belong to it (ADR-0034):

- **Linux:** the plugin packages "base" and "good" of the distribution; on Ubuntu `gstreamer1.0-plugins-base` and `gstreamer1.0-plugins-good`.
- **Windows:** the `bin` folder of the GStreamer installation in `PATH`. An installer that brings the needed files along is planned (roadmap D-5).

Requires Rust 1.92 or newer.

```bash
cargo build --workspace
cargo test --workspace
```
