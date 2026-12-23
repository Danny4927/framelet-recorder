# ADR-0029: Native folder dialog and default videos folder

- **Date:** 23 December 2026
- **Status:** Proposed — implemented on the Phase C branch, awaiting the maintainer's acceptance
- **Amends:** ADR-0023 (its rejected Known Folder lookup is now used for the videos folder; the settings file location is unchanged)
- **Related:** REQ-STOR-04, REQ-STOR-06; issues #45, #47

## Context

Users need to choose where recordings go, and the default must be the platform's videos folder. The previous lookup used `LOCALAPPDATA` on Windows and ignored `user-dirs.dirs` on Linux.

## Decision

1. `crates/folder-dialog` implements the core port `OutputDirectoryPicker` with `rfd` `=0.18.0`, default features off, `xdg-portal` on: the common item dialog on Windows, the XDG desktop portal on Linux, `zenity` as fallback.
2. The call blocks and runs on a worker thread. The result passes through the core's `OutputDirectory` validation before it is saved.
3. `rfd` reports "cancelled" and "no dialog available" alike. The message to the user covers both.
4. The dialog is not attached to the main window, because the window handle may not leave the UI thread.
5. `framelet_settings::default_output_directory` resolves `Videos/Framelet`. Windows: the `Videos` known folder through `known-folders` `=1.4.2`, including relocated folders. Linux: absolute `XDG_VIDEOS_DIR`, else the entry in `user-dirs.dirs`, else `$HOME/Videos`. The file is parsed, never executed.

## Dependency review

| Crate | Licence | Remarks |
|---|---|---|
| `rfd` 0.18.0 | MIT | contains unsafe code (COM on Windows, D-Bus C API on Linux); its macOS and web dependencies are only in the lockfile and never built for supported targets |
| `pollster` 1.0.3 | MIT OR Apache-2.0 | small executor used by `rfd` |
| `known-folders` 1.4.2 | Apache-2.0 OR MIT | thin wrapper over `SHGetKnownFolderPath`; empty on other systems |

The crates are unaudited and exempted in `cargo vet`; see [ADR-0028](ADR-0028-cpal-microphone-adapter.md).

## Alternatives

- **`ashpd` plus a Windows crate:** distinguishes cancellation from a missing portal, but adds a larger asynchronous dependency tree and a second dialog implementation.
- **`dirs`:** depends on `option-ext` under MPL-2.0, which is not on the licence allow list.
- **A text field for the path:** poor usability and more validation errors.

## Validation

`framelet_folder_dialog::tests::*`, `framelet_desktop::settings_jobs::tests::*`, `framelet_settings::videos::xdg::tests::*`, and on Windows `framelet_settings::videos::windows_tests::known_videos_folder_is_the_default`. The `zenity` fallback and the missing-dialog message were seen in a container. The portal dialog and the Windows dialog have not been run.
