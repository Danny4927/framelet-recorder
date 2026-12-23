# Evidence record: microphone recording with a virtual device in a Linux container

- **Requirement IDs:** REQ-MODE-MIC, REQ-TIME-08, REQ-LIFE-12, REQ-STOR-12, REQ-ERR-06 (supporting evidence only)
- **Roadmap criterion:** supports C-2; does **not** satisfy C-1, C-5, or C-6
- **Date:** 2026-12-23
- **Tester:** coding agent (Claude Code), not a human
- **Commit SHA / build profile:** 48bc9c3c99ca1f2bd746444033180420fd9b099a / release for steps 1 and 2; steps 3 to 7 ran on debug builds of the working tree shortly before that commit
- **Environment:** not a reference environment: Ubuntu 24.04.5 container, PipeWire 1.0.5, X11 under Xvfb with Openbox, software rendering
- **Hardware:** virtual machine, 4 CPUs
- **Devices:** none; a `pw-loopback` source fed with a 440 Hz sine tone
- **Runtime dependencies:** libpipewire 1.0.5

## Procedure and observed result

| # | Step | Result |
|---|---|---|
| 1 | Record 10 minutes, stop | Published WAV, `pcm_f32le`, 48 kHz, stereo. 600.23 s between the start and stop clicks, 600.27 s in the file. Every period of the tone has the expected length: no gap, no repeated block. Resident memory 32.8 MB from the first to the last sample; 4.4 s of CPU time |
| 2 | Kill the process with `SIGKILL` about 13 s after start, restart | The `.part` file holds 10.0 s and is readable by `ffprobe`; the restarted application reports one temporary file and leaves it unchanged |
| 3 | Record with countdown, pause 3 s, resume, stop | 9.94 s in the file, displayed time 00:09, pause not included; 440.02 Hz with exactly one phase jump, at the pause |
| 4 | Discard with confirmation | No file and no `.part` file remain |
| 5 | Close the window while recording | The recording is published, then the process ends |
| 6 | Remove the source while recording | "Nicht gespeichert: Das Mikrofon wurde getrennt …"; nothing published; the `.part` file is readable up to the loss; refreshing shows "Kein Mikrofon gefunden" |
| 7 | Choose a folder without a portal | With `zenity` its dialog opens and the window stays responsive; without any dialog program the message says that the folder is unchanged and why |

## Not covered

Real microphones, Windows, Wayland, the XDG portal dialog, denied permissions, a full disk, and power loss.

## Artifacts

None; recordings are not committed.

## Verdict

Pass for the steps listed, in this environment only.
