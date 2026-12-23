# Evidence record: encoder matrix on Windows

- **Requirement IDs:** REQ-MEDIA-01, REQ-MEDIA-02, REQ-MEDIA-03, REQ-SEC-02 (supporting evidence)
- **Roadmap criterion:** B-2 and B-4 for spike B3; not a reference environment
- **Date:** 2026-12-23
- **Tester:** GitHub Actions, workflow `encoder-matrix.yml`
- **Commit SHA / build profile:** cf54043746dafdf1b7748fe87c8b80ebfb83faf7
- **Environment:** windows-latest runner, Windows Server 2025, build 26100; not a Windows 10 or 11 desktop
- **Hardware:** AMD EPYC 7763, 4 virtual CPUs, no graphics hardware
- **Devices:** none; synthetic pictures and tones
- **Runtime dependencies:** GStreamer 1.26.10 MSVC installer, SHA-256 `A863BF3FAA49E9F33BD3CC42967B473482D4DC98655ED95CBA1AC59F26FB0CFB`, matching the published checksum

## Procedure

1. The [workflow run](https://github.com/Danny4927/framelet-recorder/actions/runs/51406473871) installs GStreamer and runs both scripts.
2. An [earlier run](https://github.com/Danny4927/framelet-recorder/actions/runs/51404914827) of the same scripts on an AMD EPYC 9V45 gave higher speeds: Media Foundation 6.0 / 2.5, VP9 5.0 / 1.7, OpenH264 1.1 / 0.4 times real time.

## Expected result

Every encoder that is present produces a file that can be read back completely; missing encoders and interrupted recordings behave predictably.

## Observed result

"Real time" includes the test source. "Audio frames" are codec packets. SSIM compares with a lossless copy of the source; encoders that miss the target bitrate are not comparable by SSIM.

| Element | Present | Plugin licence | Module, version |
|---|---|---|---|
| openh264enc | yes | BSD | gst-plugins-bad 1.26.10 |
| x264enc | yes | GPL | gst-plugins-ugly 1.26.10 |
| mfh264enc | yes | LGPL | gst-plugins-bad 1.26.10 |
| vah264enc | no | — | — |
| nvh264enc | no | — | — |
| vp8enc | yes | LGPL | gst-plugins-good 1.26.10 |
| vp9enc | yes | LGPL | gst-plugins-good 1.26.10 |
| av1enc | no | — | — |
| svtav1enc | yes | LGPL | gst-plugins-bad 1.26.10 |
| mfaacenc | yes | LGPL | gst-plugins-bad 1.26.10 |
| fdkaacenc | no | — | — |
| voaacenc | yes | LGPL | gst-plugins-bad 1.26.10 |
| avenc_aac | yes | LGPL | gst-libav 1.26.10 |
| opusenc | yes | LGPL | gst-plugins-base 1.26.10 |
| vorbisenc | yes | LGPL | gst-plugins-base 1.26.10 |
| flacenc | yes | LGPL | gst-plugins-good 1.26.10 |
| mp4mux | yes | LGPL | gst-plugins-good 1.26.10 |
| matroskamux | yes | LGPL | gst-plugins-good 1.26.10 |
| webmmux | yes | LGPL | gst-plugins-good 1.26.10 |

Source alone: screen: 5.0x real time, motion: 2.0x real time

| Video encoder | Content | Real time | CPU s | MB | Frames | SSIM |
|---|---|---|---|---|---|---|
| openh264enc | screen | 0.72x | — | 1.23 | 300 | 0.9987 |
| openh264enc | motion | 0.29x | — | 40.73 | 300 | 0.995 |
| openh264enc | odd_1365x767 | — | — | 0.1 | 30 | — |
| openh264enc | 4k | 0.22x | — | 0.96 | 120 | — |
| x264enc | screen | 2.43x | — | 2.2 | 300 | 1.0 |
| x264enc | motion | 1.36x | — | 6.63 | 300 | 0.9992 |
| x264enc | odd_1365x767 | — | — | 0.0 | FAILED ['ERROR: from element /GstPipeline:pipeline0/GstX264Enc:x264enc0: Can not initialize x264 encoder.'] | — |
| x264enc | 4k | 0.68x | — | 1.08 | 120 | — |
| mfh264enc | screen | 4.01x | — | 1.85 | 300 | 0.9994 |
| mfh264enc | motion | 1.56x | — | 10.73 | 300 | 0.9987 |
| mfh264enc | odd_1365x767 | — | — | 0.0 | FAILED ['WARNING: erroneous pipeline: could not link queue0 to mfh264enc0'] | — |
| mfh264enc | 4k | 1.07x | — | 1.56 | 120 | — |
| vp8enc | screen | 3.7x | — | 2.11 | 300 | 0.9822 |
| vp8enc | motion | 1.5x | — | 10.32 | 300 | 0.9986 |
| vp8enc | odd_1365x767 | — | — | 0.16 | 30 | — |
| vp8enc | 4k | 1.36x | — | 3.23 | 120 | — |
| vp9enc | screen | 3.33x | — | 4.73 | 300 | 1.0 |
| vp9enc | motion | 1.05x | — | 11.8 | 300 | 0.9994 |
| vp9enc | odd_1365x767 | — | — | 0.24 | 30 | — |
| vp9enc | 4k | 1.14x | — | 2.3 | 120 | — |
| svtav1enc | screen | 2.02x | — | 4.77 | 300 | 0.999 |
| svtav1enc | motion | 0.76x | — | 9.02 | 300 | 0.9995 |
| svtav1enc | odd_1365x767 | — | — | 0.0 | FAILED ['Svt[error]: Error Instance 1: Source Width must be even for YUV_420 colorspace'] | — |
| svtav1enc | 4k | 0.44x | — | 1.6 | 120 | — |

| Audio encoder | Input rate | Result | kbit/s |
|---|---|---|---|
| mfaacenc | 16000 | ok | 38 |
| mfaacenc | 44100 | ok | 142 |
| mfaacenc | 48000 | ok | 143 |
| mfaacenc | 96000 | ok | 349 |
| voaacenc | 16000 | ok | 133 |
| voaacenc | 44100 | ok | 141 |
| voaacenc | 48000 | ok | 142 |
| voaacenc | 96000 | ok | 156 |
| avenc_aac | 16000 | ok | 80 |
| avenc_aac | 44100 | ok | 142 |
| avenc_aac | 48000 | ok | 142 |
| avenc_aac | 96000 | ok | 157 |
| opusenc | 16000 | ok | 145 |
| opusenc | 44100 | rejected | — |
| opusenc | 48000 | ok | 145 |
| opusenc | 96000 | rejected | — |
| vorbisenc | 16000 | ok | 30 |
| vorbisenc | 44100 | ok | 44 |
| vorbisenc | 48000 | ok | 49 |
| vorbisenc | 96000 | rejected | — |
| flacenc | 16000 | ok | 298 |
| flacenc | 44100 | ok | 714 |
| flacenc | 48000 | ok | 756 |
| flacenc | 96000 | ok | 1128 |

| File | Written | Read back | Video frames | Audio frames |
|---|---|---|---|---|
| openh264enc+mfaacenc.mp4 | True | True | 90 | 141 |
| x264enc+mfaacenc.mp4 | True | True | 90 | 141 |
| mfh264enc+mfaacenc.mp4 | True | True | 90 | 141 |
| vp8enc+opusenc.webm | True | True | 90 | 151 |
| vp9enc+opusenc.webm | True | True | 90 | 151 |
| svtav1enc+opusenc.webm | True | True | 90 | 151 |
| openh264enc+opusenc.mp4 | True | True | 90 | 151 |
| openh264enc+opusenc.mkv | True | True | 90 | 151 |
| audio-only+opusenc.mp4 | True | True | — | 151 |
| audio-only+mfaacenc.mp4 | True | True | — | 141 |
| audio-only+voaacenc.mp4 | True | True | — | 141 |
| audio-only+avenc_aac.mp4 | True | True | — | 142 |
| audio-only+flacenc.mp4 | False | False | — | unreadable |
| audio-only+opusenc.webm | True | True | — | 151 |

| Killed after 8 s | Read back | Video frames | Audio frames | Bytes |
|---|---|---|---|---|
| openh264enc+mfaacenc.mp4 | False | unreadable | unreadable | 731558 |
| openh264enc+mfaacenc.mp4-fragmented | True | 199 | 322 | 669129 |
| openh264enc+opusenc.mkv | True | 222 | 370 | 731174 |
| vp8enc+opusenc.webm | True | 236 | 393 | 1143212 |
| audio-only+mfaacenc.mp4 | False | — | unreadable | 65872 |
| audio-only+mfaacenc.mp4-fragmented | True | — | 182 | 65734 |
| audio-only+opusenc.webm | True | — | 375 | 124034 |

| Failure | Exit code | Seconds | Message |
|---|---|---|---|
| unknown element | 1 | 0.047 | WARNING: erroneous pipeline: no element "framelet_no_such_encoder" |
| output folder missing | 4294967295 | 0.054 | ERROR: from element /GstPipeline:pipeline0/GstFileSink:filesink0: Could not open file "<out>/missing/x.mkv" for writing.; system error: No such file or directory; ERROR: pipeline doesn't want to preroll. |


Native files needed per format (system C and C++ libraries excluded):

| Profile | Files | MB |
|---|---|---|
| common only | 22 | 9.3 |
| MP4: Media Foundation H.264 + AAC | 32 | 16.5 |
| MP4: OpenH264 + VO-AAC | 32 | 12.7 |
| MP4: OpenH264 + FDK-AAC | not available: gstfdkaac.dll | — |
| MP4: x264 + VO-AAC | 32 | 14.1 |
| WebM: VP8/VP9 + Opus | 28 | 13.3 |
| WebM: AV1 (libaom) + Opus | not available: gstaom.dll | — |
| WebM: AV1 (SVT) + Opus | 31 | 25.1 |

### Third run: interruption and missing encoder

[Workflow run](https://github.com/Danny4927/framelet-recorder/actions/runs/51409291448) at commit ab52eb6 on an AMD EPYC 9V45 96-Core Processor, Windows Server 2025. It repeats the matrix and adds Media Foundation and VP9 to the interruption test. The GStreamer plugin file for Media Foundation is hidden for one recording as MP4 encoder and one as WebM. Speeds: Media Foundation 6.7 / 2.7, VP9 5.6 / 1.9, OpenH264 1.2 / 0.5 times real time.

| Killed after 8 s | Read back | Video frames | Audio frames | Bytes |
|---|---|---|---|---|
| openh264enc+mfaacenc.mp4 | False | unreadable | unreadable | 732451 |
| openh264enc+mfaacenc.mp4-fragmented | True | 199 | 322 | 670739 |
| openh264enc+opusenc.mkv | True | 224 | 373 | 736969 |
| vp8enc+opusenc.webm | True | 229 | 381 | 1245668 |
| audio-only+mfaacenc.mp4 | False | — | unreadable | 65872 |
| audio-only+mfaacenc.mp4-fragmented | True | — | 367 | 131476 |
| audio-only+opusenc.webm | True | — | 375 | 124034 |
| vp9enc+opusenc.webm | True | 213 | 355 | 2165721 |
| mfh264enc+mfaacenc.mp4 | False | unreadable | unreadable | 1031081 |
| mfh264enc+mfaacenc.mp4-fragmented | True | 204 | 322 | 939618 |

| Failure | Exit code | Seconds | Message |
|---|---|---|---|
| unknown element | 1 | 0.03 | WARNING: erroneous pipeline: no element "framelet_no_such_encoder" |
| mfh264enc plugin file missing | 1 | 0.829 | WARNING: erroneous pipeline: no element "mfh264enc" |
| mfh264enc plugin file missing, WebM instead | 0 | 1.663 |  |
| output folder missing | 4294967295 | 0.035 | ERROR: from element /GstPipeline:pipeline0/GstFileSink:filesink0: Could not open file "<out>/missing/x.mkv" for writing.; system error: No such file or directory; ERROR: pipeline doesn't want to preroll. |

## Artifacts

[Raw report of the third run](2026-12-23-encoder-matrix/windows-run-3.json).

[Raw report with `ffprobe` output](2026-12-23-encoder-matrix/windows.json). The media files are not committed.

## Verdict

Pass with deviations: Media Foundation, x264, and SVT-AV1 reject odd picture sizes; OpenH264 is slower than real time with full-motion content. Hiding the plugin file is not the same as a Windows N edition without Media Foundation; that was not tested.
