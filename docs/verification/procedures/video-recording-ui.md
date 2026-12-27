# Manual UI procedure: screen, webcam, and recovery (roadmap E, F, G)

Status: **written; not executed by a person.** An automated run of steps 2, 3, 6,
9, and 12 on Windows 11 is recorded in
[2026-12-27-windows-all-modes.md](../evidence/2026-12-27-windows-all-modes.md).

Covers REQ-MODE-SCREEN, REQ-MODE-CAM, REQ-MODE-PIP, REQ-CAP-01, REQ-SAFE-04,
REQ-ERR-03, REQ-ERR-04, REQ-ERR-05, REQ-PIP-04 to REQ-PIP-06, REQ-STOR-03,
REQ-TIME-04, REQ-UX-03, and criteria E-3 to E-5, F-3 to F-5, G-2, G-4. Do the steps of
[microphone-recording-ui.md](microphone-recording-ui.md) as well. Use
[TEMPLATE.md](../evidence/TEMPLATE.md); never commit recordings.

| # | Action | Expected |
|---|---|---|
| 1 | Start Framelet and choose each mode | Only the settings that matter for the mode are shown. No camera light in "Bildschirm" and "Mikrofon". |
| 2 | "Bildschirm", record 10 seconds with movement | Windows: the chosen screen. Linux: the desktop asks for a screen or window first. The file plays in two players. |
| 3 | Pause, change the screen, resume | What happened during the pause is missing; the picture is current at once after it. |
| 4 | Linux: dismiss the dialog of the desktop | "Auswahl abgebrochen, es wurde nichts aufgenommen", no error, no file. |
| 5 | Choose a single window; change its size; move another window in front | Only the window is recorded; it stays complete, with black borders if its shape changed. Closing it ends the recording and says so. |
| 6 | "Webcam" | The preview appears within a few seconds. The recording starts while the preview goes on. |
| 7 | Turn "Nur Vorschau spiegeln" on and off, record text held into the camera | Only the preview is mirrored; text is readable in the file. |
| 8 | Screen + webcam: every corner and size | Position in the preview and in the file agree. The camera picture is complete and not distorted. |
| 9 | Record with and without the microphone | The file has a sound track only with the microphone. |
| 10 | Unplug the camera during the preview and during a recording | A message names the camera. The recording ends without claiming success; the interrupted file is offered. |
| 11 | Unplug the optional microphone while recording the screen | The recording goes on; the window says that sound is missing, also after saving. |
| 12 | End the process during a recording; start again; restore, then repeat and discard | The recording is listed with time and size. Restored, it plays up to about the last second. Discarding asks first. |
| 13 | Forbid camera access in the system settings | The message names the missing permission and where to allow it. |
| 14 | Clap in front of the camera at the start and end of a 10-minute recording | Picture and sound are less than 100 ms apart both times. |
| 15 | Move the window and change settings during all steps | The window always reacts. |
