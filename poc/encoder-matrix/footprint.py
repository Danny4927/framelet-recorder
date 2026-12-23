#!/usr/bin/env python3
"""Packaging footprint of each output profile (roadmap B3).

Adds up the plugin files a recorder needs and every non-system library they
load, found with `ldd` (Linux) or `objdump` (Windows). Standard library only.
"""

from __future__ import annotations

import platform
import re
import shutil
import subprocess
import sys
from pathlib import Path

WINDOWS = platform.system() == "Windows"
COMMON = ["coreelements", "app", "videoconvertscale", "audioconvert", "audioresample", "typefindfunctions"]
PROFILES = {
    "common only": [],
    "MP4: Media Foundation H.264 + AAC": ["mediafoundation", "isomp4", "videoparsersbad", "audioparsers"],
    "MP4: OpenH264 + VO-AAC": ["openh264", "voaacenc", "isomp4", "videoparsersbad", "audioparsers"],
    "MP4: OpenH264 + FDK-AAC": ["openh264", "fdkaac", "isomp4", "videoparsersbad", "audioparsers"],
    "MP4: x264 + VO-AAC": ["x264", "voaacenc", "isomp4", "videoparsersbad", "audioparsers"],
    "WebM: VP8/VP9 + Opus": ["vpx", "opus", "matroska"],
    "WebM: AV1 (libaom) + Opus": ["aom", "opus", "matroska", "videoparsersbad"],
    "WebM: AV1 (SVT) + Opus": ["svtav1", "opus", "matroska", "videoparsersbad"],
}
# Provided by every supported distribution; never bundled.
SYSTEM = re.compile(r"^(ld-linux|lib(c|m|dl|rt|pthread|resolv|gcc_s|stdc\+\+)\.so)")


def plugin_directory() -> Path:
    text = subprocess.run([shutil.which("gst-inspect-1.0") or "gst-inspect-1.0", "coreelements"], capture_output=True, text=True, check=True).stdout
    return Path(re.search(r"Filename\s+(.+)", text)[1].strip()).parent


def libraries(file: Path, search: Path) -> set[Path]:
    if WINDOWS:
        text = subprocess.run(["objdump", "-p", str(file)], capture_output=True, text=True).stdout
        return {search / name for name in re.findall(r"DLL Name: (\S+)", text) if (search / name).exists()}
    text = subprocess.run(["ldd", str(file)], capture_output=True, text=True).stdout
    return {Path(path).resolve() for name, path in re.findall(r"(\S+) => (/\S+)", text) if not SYSTEM.match(name)}


def main() -> int:
    plugins = plugin_directory()
    search = plugins.parent.parent / "bin"
    print("| Profile | Files | MB |\n|---|---|---|")
    for profile, extra in PROFILES.items():
        names = [f"gst{n}.dll" if WINDOWS else f"libgst{n}.so" for n in COMMON + extra]
        missing = [n for n in names if not (plugins / n).exists()]
        if missing:
            print(f"| {profile} | not available: {', '.join(missing)} | — |")
            continue
        found: set[Path] = set()
        todo = [plugins / n for n in names]
        while todo:
            file = todo.pop()
            if file not in found:
                found.add(file)
                todo.extend(libraries(file, search))
        print(f"| {profile} | {len(found)} | {sum(f.stat().st_size for f in found) / 1e6:.1f} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
