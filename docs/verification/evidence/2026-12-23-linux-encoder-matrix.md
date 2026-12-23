# Evidence record: encoder matrix on Linux

- **Requirement IDs:** REQ-MEDIA-01, REQ-MEDIA-02, REQ-MEDIA-03, REQ-SEC-02 (supporting evidence)
- **Roadmap criterion:** B-2 and B-4 for spike B3; not a reference environment
- **Date:** 2026-12-23
- **Tester:** coding agent (Claude Code), not a human
- **Commit SHA / build profile:** a69bbd3 (scripts)
- **Environment:** Ubuntu 24.04.5 container, no graphics hardware
- **Hardware:** virtual machine, 4 CPUs
- **Devices:** none; synthetic pictures and tones
- **Runtime dependencies:** GStreamer 1.24.2 and codec libraries from the Ubuntu packages

## Procedure

1. Install the packages listed in `poc/encoder-matrix/README.md`.
2. `python3 poc/encoder-matrix/run.py --output-dir <new directory>`
3. `python3 poc/encoder-matrix/footprint.py`

## Expected result

Every encoder that is present produces a file that can be read back completely; missing encoders and interrupted recordings behave predictably.

## Observed result

"Real time" includes the test source. "Audio frames" are codec packets. SSIM compares with a lossless copy of the source; encoders that miss the target bitrate are not comparable by SSIM.

| Element | Present | Plugin licence | Module, version |
|---|---|---|---|
| openh264enc | yes | BSD | gst-plugins-bad 1.24.2 |
| x264enc | yes | GPL | gst-plugins-ugly 1.24.1 |
| mfh264enc | no | — | — |
| vah264enc | no | — | — |
| nvh264enc | no | — | — |
| vp8enc | yes | LGPL | gst-plugins-good 1.24.2 |
| vp9enc | yes | LGPL | gst-plugins-good 1.24.2 |
| av1enc | yes | LGPL | gst-plugins-bad 1.24.2 |
| svtav1enc | yes | LGPL | gst-plugins-bad 1.24.2 |
| mfaacenc | no | — | — |
| fdkaacenc | yes | LGPL | gst-plugins-bad 1.20.0 |
| voaacenc | yes | LGPL | gst-plugins-bad 1.24.2 |
| avenc_aac | yes | LGPL | gst-libav 1.24.1 |
| opusenc | yes | LGPL | gst-plugins-base 1.24.2 |
| vorbisenc | yes | LGPL | gst-plugins-base 1.24.2 |
| flacenc | yes | LGPL | gst-plugins-good 1.24.2 |
| mp4mux | yes | LGPL | gst-plugins-good 1.24.2 |
| matroskamux | yes | LGPL | gst-plugins-good 1.24.2 |
| webmmux | yes | LGPL | gst-plugins-good 1.24.2 |

Source alone: screen: 7.7x real time, motion: 3.4x real time

| Video encoder | Content | Real time | CPU s | MB | Frames | SSIM |
|---|---|---|---|---|---|---|
| openh264enc | screen | 2.36x | 5.37 | 1.17 | 300 | 0.9987 |
| openh264enc | motion | 1.17x | 12.87 | 40.73 | 300 | 0.995 |
| openh264enc | odd_1365x767 | — | 0.26 | 0.09 | 30 | — |
| openh264enc | 4k | 0.78x | 6.47 | 0.92 | 120 | — |
| x264enc | screen | 4.02x | 7.29 | 2.15 | 300 | 1.0 |
| x264enc | motion | 2.48x | 13.69 | 6.63 | 300 | 0.9992 |
| x264enc | odd_1365x767 | — | 0.04 | 0.0 | FAILED ['ERROR: from element /GstPipeline:pipeline0/GstX264Enc:x264enc0: Can not initialize x264 encoder.'] | — |
| x264enc | 4k | 1.07x | 11.05 | 1.0 | 120 | — |
| vp8enc | screen | 3.01x | 7.53 | 2.2 | 300 | 0.9998 |
| vp8enc | motion | 1.81x | 17.64 | 10.42 | 300 | 0.9984 |
| vp8enc | odd_1365x767 | — | 0.57 | 0.16 | 30 | — |
| vp8enc | 4k | 1.64x | 7.57 | 3.99 | 120 | — |
| vp9enc | screen | 4.97x | 5.27 | 4.73 | 300 | 1.0 |
| vp9enc | motion | 2.15x | 13.98 | 11.8 | 300 | 0.9994 |
| vp9enc | odd_1365x767 | — | 0.37 | 0.24 | 30 | — |
| vp9enc | 4k | 1.52x | 6.61 | 2.26 | 120 | — |
| av1enc | screen | 1.86x | 13.5 | 4.26 | 300 | 1.0 |
| av1enc | motion | 0.33x | 60.66 | 144.06 | 300 | 1.0 |
| av1enc | odd_1365x767 | — | 0.78 | 0.26 | 30 | — |
| av1enc | 4k | 0.6x | 19.44 | 3.18 | 120 | — |
| svtav1enc | screen | 4.11x | 7.69 | 4.63 | 300 | 0.9996 |
| svtav1enc | motion | 1.65x | 19.27 | 9.94 | 300 | 0.9995 |
| svtav1enc | odd_1365x767 | — | 0.03 | 0.0 | FAILED ['Svt[error]: Error Instance 1: Source Width must be even for YUV_420 colorspace'] | — |
| svtav1enc | 4k | 1.06x | 11.88 | 1.74 | 120 | — |

| Audio encoder | Input rate | Result | kbit/s |
|---|---|---|---|
| fdkaacenc | 16000 | ok | 137 |
| fdkaacenc | 44100 | ok | 143 |
| fdkaacenc | 48000 | ok | 144 |
| fdkaacenc | 96000 | ok | 157 |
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
| flacenc | 16000 | ok | 152 |
| flacenc | 44100 | ok | 320 |
| flacenc | 48000 | ok | 325 |
| flacenc | 96000 | ok | 364 |

| File | Written | Read back | Video frames | Audio frames |
|---|---|---|---|---|
| openh264enc+fdkaacenc.mp4 | True | True | 90 | 143 |
| x264enc+fdkaacenc.mp4 | True | True | 90 | 143 |
| vp8enc+opusenc.webm | True | True | 90 | 151 |
| vp9enc+opusenc.webm | True | True | 90 | 151 |
| av1enc+opusenc.webm | True | True | 90 | 151 |
| svtav1enc+opusenc.webm | True | True | 90 | 151 |
| openh264enc+opusenc.mp4 | True | True | 90 | 151 |
| openh264enc+opusenc.mkv | True | True | 90 | 151 |
| av1enc+opusenc.mp4 | True | True | 90 | 151 |
| audio-only+fdkaacenc.mp4 | True | True | — | 143 |
| audio-only+voaacenc.mp4 | True | True | — | 141 |
| audio-only+avenc_aac.mp4 | True | True | — | 142 |
| audio-only+opusenc.mp4 | True | True | — | 151 |
| audio-only+flacenc.mp4 | False | False | — | unreadable |
| audio-only+opusenc.webm | True | True | — | 151 |

| Killed after 8 s | Read back | Video frames | Audio frames | Bytes |
|---|---|---|---|---|
| openh264enc+fdkaacenc.mp4 | False | unreadable | unreadable | 732196 |
| openh264enc+fdkaacenc.mp4-fragmented | True | 198 | 322 | 598256 |
| openh264enc+opusenc.mkv | True | 223 | 371 | 704365 |
| vp8enc+opusenc.webm | True | 231 | 384 | 1224632 |
| audio-only+fdkaacenc.mp4 | False | — | unreadable | 65584 |
| audio-only+fdkaacenc.mp4-fragmented | True | — | 368 | 131542 |
| audio-only+opusenc.webm | True | — | 375 | 124033 |

| Failure | Exit code | Seconds | Message |
|---|---|---|---|
| unknown element | 1 | 0.01 | WARNING: erroneous pipeline: no element "framelet_no_such_encoder" |
| openh264enc plugin file missing | 1 | 0.321 | WARNING: erroneous pipeline: no element "openh264enc" |
| output folder missing | 255 | 0.013 | ERROR: from element /GstPipeline:pipeline0/GstFileSink:filesink0: Could not open file "<out>/missing/x.mkv" for writing.; system error: No such file or directory; ERROR: pipeline doesn't want to preroll. |


Native files needed per format (system C and C++ libraries excluded):

| Profile | Files | MB |
|---|---|---|
| common only | 30 | 12.5 |
| MP4: Media Foundation H.264 + AAC | not available: libgstmediafoundation.so | — |
| MP4: OpenH264 + VO-AAC | 40 | 15.6 |
| MP4: OpenH264 + FDK-AAC | 40 | 16.2 |
| MP4: x264 + VO-AAC | 40 | 16.5 |
| WebM: VP8/VP9 + Opus | 36 | 16.9 |
| WebM: AV1 (libaom) + Opus | 38 | 19.8 |
| WebM: AV1 (SVT) + Opus | 38 | 21.5 |

### Second run: interruption and missing encoder

`python3 poc/encoder-matrix/run.py --failures-only --output-dir <new directory>` at commit ab52eb6, same container. It adds the chosen VP9 encoder and shows that WebM can still be recorded when the H.264 plugin is missing.

| Killed after 8 s | Read back | Video frames | Audio frames | Bytes |
|---|---|---|---|---|
| openh264enc+fdkaacenc.mp4 | False | unreadable | unreadable | 732196 |
| openh264enc+fdkaacenc.mp4-fragmented | True | 193 | 322 | 606272 |
| openh264enc+opusenc.mkv | True | 224 | 373 | 684421 |
| vp8enc+opusenc.webm | True | 231 | 384 | 1243295 |
| audio-only+fdkaacenc.mp4 | False | — | unreadable | 65584 |
| audio-only+fdkaacenc.mp4-fragmented | True | — | 368 | 131542 |
| audio-only+opusenc.webm | True | — | 375 | 124033 |
| vp9enc+opusenc.webm | True | 213 | 355 | 2259384 |

| Failure | Exit code | Seconds | Message |
|---|---|---|---|
| unknown element | 1 | 0.01 | WARNING: erroneous pipeline: no element "framelet_no_such_encoder" |
| openh264enc plugin file missing | 1 | 0.33 | WARNING: erroneous pipeline: no element "openh264enc" |
| openh264enc plugin file missing, WebM instead | 0 | 0.504 |  |
| output folder missing | 255 | 0.012 | ERROR: from element /GstPipeline:pipeline0/GstFileSink:filesink0: Could not open file "<out>/missing/x.mkv" for writing.; system error: No such file or directory; ERROR: pipeline doesn't want to preroll. |

## Artifacts

[Raw report of the second run](2026-12-23-encoder-matrix/linux-failures.json).

[Raw report with `ffprobe` output](2026-12-23-encoder-matrix/linux.json). The media files are not committed.

## Verdict

Pass with deviations: x264 and SVT-AV1 reject odd picture sizes; OpenH264 returned 1364 × 766 for 1365 × 767; OpenH264 and libaom overshoot the bitrate; hardware encoders were not available.
