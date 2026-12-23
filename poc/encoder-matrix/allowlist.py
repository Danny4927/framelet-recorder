"""Records every default format of ADR-0030 with only the plugins that ADR-0031 allows.

A folder is filled with the allowed plugins and the two test sources, GStreamer
is restricted to it, and a short file is written per format. Exit code 0 means
that every format this system supports was recorded and could be read back.
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import run

COMMON = ["coreelements", "app", "videoconvertscale", "audioconvert", "audioresample"]
WEBM = ["vpx", "opus", "matroska"]
MP4 = ["mediafoundation", "isomp4", "videoparsersbad", "audioparsers"]
TEST_SOURCES = ["videotestsrc", "audiotestsrc"]
FORMATS = {
    "WebM, VP9 and Opus": (WEBM, "vp9enc", "opusenc", "webm"),
    "WebM, Opus only": (WEBM, None, "opusenc", "webm"),
    "MP4, H.264 and AAC": (MP4, "mfh264enc", "mfaacenc", "mp4-fragmented"),
    "M4A, AAC only": (MP4, None, "mfaacenc", "mp4-fragmented"),
}


def main() -> int:
    shown = subprocess.run([run.gst("gst-inspect-1.0"), "coreelements"], capture_output=True, text=True, check=True).stdout
    installed = Path(re.search(r"Filename\s+(.+)", shown)[1].strip())
    failed = False
    print("| Format | Allowed plugins | Result |\n|---|---|---|")
    for name, (extra, video, audio, mux) in FORMATS.items():
        plugins = COMMON + extra
        if not (installed.parent / installed.name.replace("coreelements", extra[0])).exists():
            print(f"| {name} | {', '.join(plugins)} | not on this system |")
            continue
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temporary:
            folder = Path(temporary) / "plugins"
            folder.mkdir()
            for plugin in plugins + TEST_SOURCES:
                shutil.copyfile(installed.parent / installed.name.replace("coreelements", plugin), folder / installed.name.replace("coreelements", plugin))
            environment = {k: v for k, v in os.environ.items() if not k.upper().startswith("GST_")}
            environment |= {"GST_PLUGIN_SYSTEM_PATH_1_0": str(folder), "GST_REGISTRY_1_0": str(Path(temporary) / "registry.bin")}
            target = Path(temporary) / "recording"
            done = run.run(run.record(target, video, audio, mux, 2, "motion"), environment)
            streams = [s.get("codec_name", "?") for s in run.probe(target).get("streams", [])] if target.exists() else []
            good = done["exit"] == 0 and len(streams) == (2 if video else 1)
            failed |= not good
            print(f"| {name} | {', '.join(plugins)} | {'recorded: ' + ', '.join(streams) if good else 'FAILED ' + '; '.join(done['errors'])} |")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
