# ADR-0030: Encoder and licence matrix, default output formats

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer. The legal check and the desktop runs listed under "Still open" are not part of the acceptance
- **Outcome:** Go with scope change (the default format differs per operating system)
- **Related:** ADR-0004, ADR-0015, ADR-0018; REQ-MEDIA-01 to REQ-MEDIA-04, REQ-SEC-02; roadmap B3; issue #38

> This is an engineering assessment, not legal advice. Statements about patents repeat what the cited sources say.

## Context

SPECIFICATION.md §6.3 prefers MP4 with H.264 and AAC on both systems and requires a software fallback. It was unknown which encoders exist, whether they may be redistributed, and how they behave. Every candidate was run on Linux and on Windows Server 2025 ([Linux](../../verification/evidence/2026-12-23-linux-encoder-matrix.md), [Windows](../../verification/evidence/2026-12-23-windows-encoder-matrix.md)).

Framelet itself has no licence yet (README: "TBD"). That matters for GPL encoders.

## Matrix

Speed: 1080p30, screen-like / full-motion content, 4 virtual CPUs, multiple of real time including the test source. More than 1 is needed for live recording. Ranges cover three Windows runs, on different runner machines; the third is given for Media Foundation, OpenH264, and VP9 only.

| Encoder | Linux | Windows | Code licence | Patents and redistribution | Speed Linux | Speed Windows |
|---|---|---|---|---|---|---|
| Media Foundation H.264 | — | part of Windows | operating system | Framelet ships no codec. No Microsoft statement found on whether applications need their own licence | — | 4.0–6.7 / 1.6–2.7 |
| OpenH264 | distribution package | can be bundled | BSD-2-Clause | (licence text read) Cisco covers the H.264 pool fees only for **its own binary**, downloaded separately to the user's device and switchable by the user | 2.4 / 1.2 | **0.7**–1.2 / **0.3–0.5** |
| x264 | distribution package | can be bundled | **GPL-2.0-or-later** (or commercial) | distributing it with Framelet would require a GPL-compatible Framelet; H.264 patents apply | 4.0 / 2.5 | 2.4–3.9 / 1.4–2.2 |
| VP8 (libvpx) | yes | can be bundled | BSD-3-Clause | patent grant by Google in the licence | 3.0 / 1.8 | 3.7–5.2 / 1.5–2.1 |
| VP9 (libvpx) | yes | can be bundled | BSD-3-Clause | patent grant by Google; Sisvel offers a VP9 pool and disputes "royalty-free" (unverified) | 5.0 / 2.2 | 3.3–5.6 / 1.1–1.9 |
| AV1 (SVT) | yes | can be bundled | BSD-3-Clause-Clear | AOMedia patent licence; Sisvel also offers an AV1 pool (unverified) | 4.1 / 1.7 | 2.0–3.3 / **0.8**–1.4 |
| AV1 (libaom) | yes | not in the installer | BSD-2-Clause | as above | 1.9 / **0.3** | — |
| VA-API, NVENC | not present on the test machine | not present | driver | hardware; not tested | — | — |

| Audio encoder | Linux | Windows | Code licence | Patents and redistribution |
|---|---|---|---|---|
| Media Foundation AAC | — | part of Windows | operating system | as Media Foundation H.264 |
| FDK-AAC | separate package | not in the installer | own licence, "NO PATENT LICENSE" | Via LA states that developers of end-user AAC encoders need a licence (unverified) |
| VO-AAC | yes | can be bundled | Apache-2.0 | as FDK-AAC |
| FFmpeg AAC | yes | can be bundled | LGPL plugin, depends on the FFmpeg build | as FDK-AAC |
| Opus | yes | can be bundled | BSD | published as royalty-free; no licence text on patents was checked |

GStreamer core, base, good, and most bad plugins are LGPL and must stay replaceable (dynamic linking).

**Unverified** fees, taken from search results and not from the documents themselves; do not quote them: AVC pool, no royalty up to 100,000 units a year in terms that ran until 31 December 2025, current terms not verified; AAC, a one-time fee of $15,000 ($1,000 for small entities) and $0.98 per unit for the first 500,000 units. Whether a free desktop program is exempt is not stated.

### Findings that affect the design

1. **A normal MP4 file is lost when the process dies.** Fragmented MP4, Matroska, and WebM stayed readable, also with the chosen encoders (Media Foundation, VP9), to within about one and a half seconds with video. **Correction, 23 December 2026:** an M4A file with sound only can lose four seconds, and is empty at first, because of a write buffer; ADR-0031 turns it off.
2. **Odd window sizes** (1365 × 767) are rejected by x264, SVT-AV1, and Media Foundation. OpenH264 silently cuts one row and column. VP8, VP9, and libaom keep the size.
3. **OpenH264** and libaom in real-time mode missed the target bitrate on full-motion content by factors of 4 and 14.
4. **Opus** accepts 48 kHz but not 44.1 or 96 kHz, so resampling is needed.
5. **VP9 has little reserve** on four slow virtual CPUs with full-motion content (1.1 times real time). VP8 is faster there and is the candidate for a lower-load setting.
6. A missing encoder is reported before any output file exists, within one second. With the Media Foundation or OpenH264 plugin hidden, WebM recording still works.

## Decision

1. **Windows default: MP4 with H.264 and AAC from Media Foundation.** Framelet ships no H.264 or AAC encoder. The system's software encoder is the fallback REQ-MEDIA-03 asks for; it was the one tested. Microphone only: M4A with AAC.
2. **Linux default: WebM with VP9 and Opus.** All parts are in the main plugin sets, may be redistributed, and were faster than real time. Microphone only: WebM with Opus.
3. **WebM is also the fallback on Windows** when Media Foundation is missing, for example on N editions without the Media Feature Pack. Framelet says so before recording starts.
4. **MP4 is written fragmented** while recording, so a crash does not destroy it.
5. **Not bundled:** x264 (GPL), OpenH264 (Cisco's terms need a separate download, which conflicts with the no-network rule, and it was too slow on Windows), FDK-AAC, and any other AAC encoder.
6. Odd sizes are padded to even sizes before encoding, in one place, never cropped.
7. Hardware encoders are a later option, chosen only after a successful trial run.

## Consequences

- SPECIFICATION.md §4.5 and §6.3, the traceability matrix, and Phase D follow this decision. Until Phase D delivers it, the application still writes WAV (ADR-0027).
- Linux users get files that some video editors and Windows players may not open without an extra codec. Microsoft lists VP9 as a Store extension for Media Player.
- Added package size: about 17 MB of native files on Linux for WebM. On Windows about 17 MB for MP4; WebM as a fallback adds the VPX, Opus, and Matroska files.
- The media backend (GStreamer or another) is still undecided; that is ADR-0018 stage 1 in Phase D. The matrix used GStreamer as test driver only.

## Alternatives

- **MP4 on both systems with encoders from the Linux distribution:** uniform format, but H.264 and AAC packages differ per distribution and may be missing, so WebM would be needed anyway. Possible later as an option.
- **WebM on both systems:** simplest and without H.264 or AAC, but the worst compatibility for Windows users.
- **x264 with Framelet under the GPL:** best H.264 quality, a uniform format, and Slint is also available under GPL-3.0. It fixes the project's licence for good, and the H.264 and AAC patents remain.
- **AV1:** smaller files, but slower than VP9 here and with weaker player support.

## Still open

- Which licence Framelet gets.
- Legal check of H.264 and AAC use through Media Foundation.
- A run on a Windows N edition without Media Foundation; so far only the plugin file was hidden.
- The rest of the dependency review: maintenance and advisories for the versions that ship.
- The same runs on Windows 10 and 11 desktops and on real Linux desktops, including playback of fragmented MP4 and WebM in the players people use.

## Dependency review (B-3) — partial

Reviewed: need, licence, native boundary, behaviour, and package size per operating system. **Not finished:** maintenance and release activity of every project, and a complete advisory check. Both must be done for the exact versions that ship, in D-1. RustSec does not cover these native libraries.

| Component | Linux version (Ubuntu 24.04) | Windows version | Implementation | Security information found on 23 December 2026 |
|---|---|---|---|---|
| GStreamer and plugins | 1.24.2-1ubuntu0.3 | 1.26.10 | C, called through FFI | Ubuntu ships fixes, the latest from 16 December 2026. Search results name 1.28.10 (10 December 2026) as the current stable release, with 13 new advisories. **1.26.10 is outdated and must not ship** |
| libvpx (VP8, VP9) | 1.14.0-1ubuntu2.3 | in the GStreamer installer | C and assembly | CVE-2026-2447 and CVE-2025-5283 fixed in the Ubuntu package; state of the Windows file unknown |
| libopus | 1.4-1build1 | in the installer | C and assembly | no CVE in the package changelog; upstream not checked |
| Media Foundation | — | part of Windows | operating system, called through the GStreamer plugin | updated through Windows Update |
| OpenH264 | 2.4.1 | in the installer | C++ and assembly | not chosen; upstream not checked |
| x264 | 0.164.3108 | in the installer | C and assembly | not chosen; upstream not checked |
| SVT-AV1 | 1.7.0 | in the installer | C and assembly | not chosen; upstream not checked |
| libaom | 3.8.2-2ubuntu0.2 | — | C and assembly | not chosen; CVE-2026-56208 and CVE-2026-56209 fixed in the Ubuntu package |
| FDK-AAC | 2.0.2 | — | C++ | not chosen; upstream not checked |
| VO-AAC | 0.1.3 | in the installer | C and assembly | not chosen; upstream not checked |

No Rust dependency was added; the spike is a Python script using the installed GStreamer tools. A media crate would bring a large native surface that must stay behind safe bindings.

## Sources

- Cisco: OpenH264 `BINARY_LICENSE.txt` and FAQ, <http://www.openh264.org/BINARY_LICENSE.txt>, <https://www.openh264.org/faq.html>; full text read from the Ubuntu package `libopenh264-cisco7`
- Licence files of the Ubuntu packages `libx264-164`, `libfdk-aac2`, `libvpx9`, `libopus0`, `libsvtav1enc1d1`, `libvo-aacenc0`
- Via LA: <https://via-la.com/wp-content/uploads/2025/09/avcweb.pdf>, <https://www.via-la.com/licensing-programs/aac/>
- Sisvel: <https://sisvel.com/licensing-programmes/audio-and-video-coding-decoding/video-coding-platform>
- Microsoft: <https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder>, <https://support.microsoft.com/en-us/windows/codecs-in-media-player-d5c2cdcd-83a2-4805-abb0-c6888138e456>
- GStreamer: <https://gstreamer.freedesktop.org/documentation/deploying/windows.html>

The web pages could not be opened from the development environment; their content is known from search results only and should be checked before relying on a figure.
