# Evidence record: all recording modes on Windows 11

- **Requirement IDs:** REQ-MODE-SCREEN, REQ-MODE-MIC, REQ-MODE-CAM, REQ-MODE-PIP, REQ-STOR-03, REQ-MEDIA-01, REQ-MEDIA-02
- **Roadmap criterion:** supports D-2, D-5, E-5, F-5, G-4; completes none of them
- **Date:** 2026-12-27
- **Tester:** Claude Code (automated through Windows UI Automation)
- **Commit SHA / build profile:** working copy based on 95e9ca3 / release
- **Environment:** ENV-W11; Windows 11 Pro, build 26300; one display, 1920 × 1080
- **Hardware:** Intel Core i7-9850H, Intel UHD Graphics 630, 32 GB
- **Devices:** built-in camera (1280 × 720 at 30 pictures per second), built-in Realtek microphone
- **Runtime dependencies:** GStreamer 1.28.10 MSVC x86_64

## Procedure

1. Settings and output folder in a temporary place.
2. For each mode: choose it, press "Aufnahme starten", wait for the countdown, record, pause for about two seconds, resume, "Stoppen und speichern". Inspect the file with `gst-discoverer-1.0`.
3. The same with the folder made by `packaging/windows/stage.ps1`, started with only the Windows folders in `PATH`.
4. End the process forcibly during a screen recording, start again, restore the recording. Repeat and discard it.
5. Stop a countdown. Close the window during a recording.

## Expected result

Every file holds exactly the chosen sources in MP4 or M4A, without the pause. Nothing is reported as saved before it is. An interrupted recording can be restored.

## Observed result

Run 3, the packaged program:

| Mode | File | Duration | Stop to saved | Processor time | Memory |
|---|---|---|---|---|---|
| Screen, microphone | H.264 1920 × 1080, 30/s; AAC 48 kHz stereo | 7.27 s | 280 ms | 6.7 s | 366 MB |
| Microphone | AAC 48 kHz stereo (M4A) | 8.00 s | 152 ms | 0.6 s | 175 MB |
| Webcam, microphone | H.264 1280 × 720, 30/s; AAC | 7.20 s | 168 ms | 6.5 s | 253 MB |
| Screen + webcam | H.264 1920 × 1080, 30/s | 7.23 s | 166 ms | 10.2 s | 379 MB |

- No warning about lost sound or dropped pictures in any run.
- Start to running: 3.2 to 5.6 s in two runs, including the countdown of 3 s.
- A repeated run of the package had the microphone switched the other way round in the three modes with a picture; each file had a sound track exactly when the microphone was on.
- After the forced end the next start listed the recording. Restored, 150 pictures (5 of about 6 s) could be decoded. The file header names 1 s, so players may show a wrong length. Discarding removed the file.
- Stopping the countdown left no file. Closing the window saved the recording before the program ended.
- The packaged folder is 42 MB. An earlier package without `videotestsrc` reported that no video encoder works; the plugin list and a test were added.

Processor time is the total of all cores for about 9 s of recording and pause, preview included.

## Limits

No captured content was looked at, so picture quality, lip synchronization, and the picture of single windows are not judged. Not tested: playback in two players, a USB camera or microphone, unplugging, 4K or several displays, long recordings, Windows 10, a clean computer, and the installer.

## Verdict

Pass with deviations: supports the listed criteria but is no complete proof for any of them.
