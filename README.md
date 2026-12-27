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

**All four modes work from the desktop application:** choice of screen, window, camera, and microphone, camera preview, quality, position and size of the camera picture, optional countdown, start, pause, resume, stop, discard, a selectable output folder, and restoring interrupted recordings. Files are MP4 or M4A (H.264, AAC) on Windows and WebM (VP9, Opus) on Linux.

**Tested so far:** all modes on one Windows 11 computer ([record](docs/verification/evidence/2026-12-27-windows-all-modes.md)). On Linux only the microphone mode has been run, with a virtual device; screen and webcam recording there is implemented but untested, and screen recording needs Wayland. There is no release yet; `packaging/` holds the scripts for a Windows installer and Linux packages. See the [implementation roadmap](docs/architecture/implementation-roadmap.md).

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

- **Linux:** the plugin packages "base" and "good" of the distribution; on Ubuntu `gstreamer1.0-plugins-base` and `gstreamer1.0-plugins-good`. Screen recording also needs `gstreamer1.0-pipewire` and the portal of the desktop, for example `xdg-desktop-portal-gnome` or `xdg-desktop-portal-kde`.
- **Windows:** the `bin` folder of the GStreamer installation in `PATH`. The installer brings the needed files along (ADR-0040).

Requires Rust 1.92 or newer.

```bash
cargo build --workspace
cargo test --workspace
```

Packages:

- **Windows:** `packaging/windows/stage.ps1` collects the program and its libraries; `packaging/windows/framelet.iss` makes the installer with Inno Setup 6.
- **Debian and Ubuntu:** `sh packaging/linux/build-deb.sh target/release/framelet-desktop 0.1.0 target/package`.
- **Arch Linux:** `makepkg` in `packaging/linux`.
