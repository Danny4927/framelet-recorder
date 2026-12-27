# ADR-0041: Packages for Windows and Linux

- **Date:** 27 December 2026
- **Status:** Proposed
- **Related:** ADR-0030, ADR-0031, ADR-0034, ADR-0036; REQ-MEDIA-04, REQ-SEC-03; roadmap D-5

## Decision

1. **Windows:** `packaging/windows/stage.ps1` collects the program, the plugins named in `plugins.txt`, every library they load, the Visual C++ runtime, and the licence texts. It reads the import tables of the files and stops if a library is missing. `framelet.iss` (Inno Setup) makes an installer from it.
2. The installer always installs for all users into the programs folder, because Framelet loads plugins from there and only administrators may write to it (REQ-SEC-03). A portable archive is not offered for that reason.
3. The program starts from that folder without a GStreamer installation: ADR-0034 already looks next to the program first.
4. **Debian and Ubuntu:** `packaging/linux/build-deb.sh` builds a package that depends on the distribution's GStreamer and PipeWire packages. **Arch Linux:** `packaging/linux/PKGBUILD` builds from a checkout; it is not published.
5. The application icon is one SVG file, drawn for Framelet, with a PNG and an ICO made from it. `build.rs` puts the ICO into the Windows program without a resource compiler. The setting symbols are SVG files of the same project. No third-party artwork is used.
6. CI builds both packages on every pull request, installs them in a clean system, and removes them. They are kept for seven days and not released.

## Before a release

- Sign the Windows installer; without a signature Windows warns.
- Confirm the patent terms for H.264 and AAC (ADR-0030).
- Collect the licence texts of the Rust packages; `NOTICE.txt` covers GStreamer only.
- Install and record on a clean Windows and Linux computer (D-5).

## Alternatives

- **MSIX:** its folder is protected as well, but installing it needs a signature.
- **WiX:** the same result with more description files.
- **`winresource` for the icon:** a dependency that needs an installed resource compiler, for about 40 lines of safe code.
- **Flatpak, AppImage:** see `docs/LINUX_INSTALLATION.md`.

## Validation

`framelet_media_gstreamer::plugin_policy::tests::the_plugins_of_the_windows_package_are_enough_for_every_format`; the collected folder recorded all modes without GStreamer in `PATH` ([evidence](../../verification/evidence/2026-12-27-windows-all-modes.md)). The installer, the `.deb`, and the PKGBUILD had not been built when this was written; the first two are proven by the CI jobs "package-windows" and "package-linux".
