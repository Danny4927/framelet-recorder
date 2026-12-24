# ADR-0034: Restart at start, plugin folder, and the end of WAV in the application

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer
- **Related:** ADR-0027, ADR-0030, ADR-0031, ADR-0032; REQ-MEDIA-02, REQ-SEC-03; roadmap Phase D; issue #51

## Context

ADR-0031 allows the application to leave WAV once D-2 (its automated part) and D-3 are proven, which is now the case. ADR-0032 left three things to that change: the restart with a prepared environment, finding the plugin folder, and telling the user the format.

## Decision

1. **The application records only through `crates/media-gstreamer`.** There is no way back to WAV at run time: a second format would hide that GStreamer is missing. `crates/media-wav` stays in the workspace but is no longer part of the application; removing it is a separate change.
2. **Restart first.** `prepare_process` runs before anything else in `main`. On Linux the new program replaces the old one and keeps its process number. Windows cannot do that: the first process starts the second and ends, so its exit code says nothing about the recording program. A marker variable prevents a second restart; a marked process with other settings is refused, not restarted.
3. **Plugin folder by fixed rules, never from a setting.**
   - Linux: the first of `/usr/lib/<architecture>-linux-gnu`, `/usr/lib64`, `/usr/lib` whose `gstreamer-1.0` folder holds the core plugin.
   - Windows: the folder that belongs to the GStreamer library of the program. The library is looked for next to the program, then in `PATH`, as Windows does. Its plugins are beside it in `gstreamer-1.0` (the layout intended for D-5) or in `..\lib\gstreamer-1.0` (GStreamer's installer).
4. **New plugin cache for every start,** in a new folder of the temporary directory that only the user can open. It is removed once GStreamer has started. The restarted process refuses a cache that already exists or lies elsewhere.
5. **GStreamer starts on the recorder worker,** after the microphones are listed, because reading all plugins can take seconds. "Aufnahme starten" stays disabled until the format is known. The window shows the format, a warning on Windows without an AAC encoder, or why nothing can be recorded. Without GStreamer's plugins the application still opens.

## Alternatives

| Alternative | Why not |
|---|---|
| Fall back to WAV without GStreamer | Users would get another format without a reason they can see, and two pipelines would have to stay complete |
| Launcher program or script | One more file to ship and protect; starting the real program directly would skip it |
| Folder from a setting or an environment variable | This is what REQ-SEC-03 excludes |
| Keep the plugin cache between starts | A cache another program can change names files that GStreamer then loads |

## Limits

- The folder is as trustworthy as the place the GStreamer library was loaded from. On Windows, an unpacked development setup relies on `PATH`; the installer has to provide a folder only administrators can write to (D-5).
- If the GStreamer *library* itself is missing, the operating system refuses to start the program and shows its own message.
- Only the Ubuntu folder was tested. `/usr/lib64` (Fedora, openSUSE) and `/usr/lib` (Arch Linux) follow the usual layout of these systems. Other layouts, such as NixOS, are reported as missing.
- The plugin set is not limited to the list of ADR-0031 on Linux, where the folder belongs to the distribution. The Windows package will contain only that list.

## Consequences

- Trying the application out needs GStreamer: see the README. Without the Windows package of D-5 this is not a way to ship it.
- Interrupted recordings are `.part` files in the new format; older WAV ones stay readable.
- The interim format of ADR-0027 ends in the application.

## Validation

- `framelet_media_gstreamer::process::tests`: one restart with arguments kept and foreign settings removed, refusal without a loop, private folder and its removal, plugin folder rules of Windows. CI jobs "linux" and "windows".
- `framelet_desktop::recorder_view::tests::the_format_or_the_reason_against_recording_is_shown`, `framelet_desktop::recorder::tests::microphones_are_shown_before_the_encoders_start_once`.
- [Container run](../../verification/evidence/2026-12-23-linux-container-microphone-webm.md) of the whole application on Linux. The application window has not been run on Windows.
