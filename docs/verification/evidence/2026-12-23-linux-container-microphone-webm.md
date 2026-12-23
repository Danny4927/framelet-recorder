# Evidence record: WebM recording from the application in a Linux container

- **Requirement IDs:** REQ-MODE-MIC, REQ-MEDIA-02, REQ-SEC-03, REQ-STOR-12 (supporting evidence only)
- **Roadmap criterion:** supports D-2; does **not** satisfy its playback part, nor C-1, C-5, or C-6
- **Date:** 2026-12-23
- **Tester:** coding agent (Claude Code), not a human
- **Commit SHA / build profile:** 9467e360a0a3216a3c3fa5b20d572e2c86d84a5c / debug; built from the working tree shortly before that commit
- **Environment:** not a reference environment: Ubuntu 24.04 container, PipeWire, X11 under Xvfb, software rendering
- **Hardware:** virtual machine
- **Devices:** none; a `pw-loopback` source fed with a 440 Hz sine tone
- **Runtime dependencies:** GStreamer 1.24.2 of the distribution

## Procedure and observed result

| # | Step | Result |
|---|---|---|
| 1 | Start the application, look at the process | One process with the marker and exactly two GStreamer settings: the distribution's plugin folder and a private cache. The cache folder is gone afterwards. The window says "Aufnahmen werden als WebM gespeichert." |
| 2 | Record, pause for two seconds, resume, stop | `recording-….webm`, Opus, two channels, 7.3 s; the pause is not included; the tone is audible in the level measurement (mean -27 dB) |
| 3 | Record about 21 s, stop | 21.1 s in the file, 380 kB |
| 4 | Kill the process with `SIGKILL` about 6 s after start | The `.part` file decodes up to 6.1 s |
| 5 | Discard with confirmation | No file and no `.part` file remain |
| 6 | Hide the plugin folder behind an empty one, start | The window opens, says that GStreamer is missing and what to install; "Aufnahme starten" is disabled |

## Not covered

Playback in a media player, real microphones, Windows, Wayland, and other distributions.

## Artifacts

None; recordings are not committed.

## Verdict

Pass for the steps listed, in this environment only.
