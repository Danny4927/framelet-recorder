# Evidence record: plugin loading, plugin set, and crash loss of the media backend

- **Requirement IDs:** REQ-SEC-03, REQ-MEDIA-01, REQ-MEDIA-02 (supporting evidence)
- **Roadmap criterion:** D-1; not a reference environment
- **Date:** 2026-12-23
- **Tester:** coding agent (Claude Code) on Linux; GitHub Actions on Windows
- **Commit SHA / build profile:** e9fe64f (scripts)
- **Environment:** Ubuntu 24.04.5 container; windows-latest runner, Windows Server 2025 build 26100
- **Hardware:** virtual machines, 4 CPUs, no graphics hardware
- **Devices:** none; synthetic pictures and tones
- **Runtime dependencies:** GStreamer 1.24.2 (Ubuntu); GStreamer 1.28.10 MSVC, installer SHA-256 `7C43AD886D746267F818E84AEADDAFCA1F7D41099A35EF0762B7BEF181D3DF11`, matching the published checksum

## Procedure

1. `python3 poc/encoder-matrix/plugin_paths.py` (Windows: `--use-real-profile`)
2. `python3 poc/encoder-matrix/allowlist.py`
3. Windows: complete encoder matrix with 1.28.10, [workflow run](https://github.com/Danny4927/framelet-recorder/actions/runs/51425782478)
4. Linux, crash loss: `gst-launch-1.0 -q audiotestsrc is-live=true samplesperbuffer=1024 volume=0.3 ! audioconvert ! audio/x-raw,rate=48000,channels=2 ! queue ! <encoder> ! <muxer> ! filesink location=<file> buffer-mode=<mode>`, killed with SIGKILL; `ffprobe` reads the last packet. M4A: `voaacenc bitrate=128000 ! aacparse ! mp4mux fragment-duration=1000`. WebM: `opusenc bitrate=128000 ! webmmux`.

## Expected result

Restricted, GStreamer ignores the user's plugin folder; the allowed plugins are enough for both formats; a killed recording stays readable.

## Observed result

Plugin folders, the same on Linux and Windows:

| Start | Uses the plugin from the user folder |
|---|---|
| default settings | yes |
| restricted | no |

Allowed plugins only, Windows (Linux: both WebM rows recorded, MP4 rows not available):

| Format | Allowed plugins | Result |
|---|---|---|
| WebM, VP9 and Opus | coreelements, app, videoconvertscale, audioconvert, audioresample, vpx, opus, matroska | recorded: vp9, opus |
| WebM, Opus only | coreelements, app, videoconvertscale, audioconvert, audioresample, vpx, opus, matroska | recorded: opus |
| MP4, H.264 and AAC | coreelements, app, videoconvertscale, audioconvert, audioresample, mediafoundation, isomp4, videoparsersbad, audioparsers | recorded: h264, aac |
| M4A, AAC only | coreelements, app, videoconvertscale, audioconvert, audioresample, mediafoundation, isomp4, videoparsersbad, audioparsers | recorded: aac |

Native files on Windows, 1.28.10:

| Profile | Files | MB |
|---|---|---|
| common only | 22 | 9.5 |
| MP4: Media Foundation H.264 + AAC | 32 | 18.0 |
| MP4: OpenH264 + VO-AAC | 32 | 13.0 |
| MP4: OpenH264 + FDK-AAC | not available: gstfdkaac.dll | — |
| MP4: x264 + VO-AAC | 32 | 14.4 |
| WebM: VP8/VP9 + Opus | 28 | 13.6 |
| WebM: AV1 (libaom) + Opus | not available: gstaom.dll | — |
| WebM: AV1 (SVT) + Opus | 31 | 28.7 |

Killed audio recordings on Linux, readable until (seconds):

| Format | Writing | killed after 3 s | 6 s | 7.5 s | 11 s |
|---|---|---|---|---|---|
| M4A, 1 s fragments | default | **empty file** | 3.9 | 3.9 | 7.8 |
| M4A, 1 s fragments | unbuffered | 1.9 | 5.9 | 6.8 | 10.8 |
| WebM | default | 2.5 | 5.5 | 7.0 | 10.5 |
| WebM | unbuffered | 2.9 | 5.9 | 7.4 | 10.9 |

By default `filesink` collects 64 KiB before it writes. At 128 kbit/s that is four seconds of sound.

The encoder results with 1.28.10 match 1.26.10: the same elements, the same odd-size rejections, the same failure behaviour. Speeds, screen / motion: Media Foundation 4.9 / 1.9, VP9 4.2 / 1.3 times real time.

## Artifacts

[Raw report, Windows, 1.28.10](2026-12-23-encoder-matrix/windows-gstreamer-1.28.10.json). The media files are not committed.

## Verdict

Pass with deviations: default buffering loses up to four seconds of an M4A recording; unbuffered writing keeps the loss near one second. Only a killed process was tested, not a power failure. Unbuffered writing was not measured for video or on Windows.
