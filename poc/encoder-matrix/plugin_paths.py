"""Shows which folders GStreamer takes plugins from (REQ-SEC-03, ADR-0031).

Plants a copy of a real plugin in the user's own plugin folder, then asks
GStreamer which file it uses: once with default settings and once restricted to
the installation folder with a private plugin cache. Exit code 0 means that the
default does use the planted file and the restricted start does not.

On Linux a temporary home directory is used. Windows ignores the environment
for this folder, so the file goes into the real profile and is removed again;
this needs --use-real-profile and is meant for a disposable machine.
"""

import argparse
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ELEMENT = "vorbisenc"


def used_file(env: dict) -> Path:
    tool = shutil.which("gst-inspect-1.0") or sys.exit("gst-inspect-1.0 not found")
    shown = subprocess.run([tool, ELEMENT], env=env, capture_output=True, text=True, errors="replace", check=True).stdout
    return Path(re.search(r"^\s+Filename\s+(.+)$", shown, re.M)[1].strip())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--use-real-profile", action="store_true")
    args = parser.parse_args()
    windows = platform.system() == "Windows"
    if windows and not args.use_real_profile:
        sys.exit("Windows needs --use-real-profile; it writes into %LOCALAPPDATA%")

    clean = {name: value for name, value in os.environ.items() if not name.upper().startswith("GST_")}
    installed = used_file(clean)
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temporary:
        if windows:
            user_data = Path(os.environ["LOCALAPPDATA"])
        else:
            clean = {name: value for name, value in clean.items() if name not in ("XDG_DATA_HOME", "XDG_CACHE_HOME")}
            clean["HOME"] = temporary
            user_data = Path(temporary) / ".local/share"
        folder = user_data / "gstreamer-1.0" / "plugins"
        planted = folder / installed.name
        if planted.exists():
            sys.exit(f"{planted} exists already; nothing changed")
        folder.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(installed, planted)
        try:
            default = used_file(clean)
            restricted = used_file(
                {
                    **clean,
                    "GST_PLUGIN_SYSTEM_PATH_1_0": str(installed.parent),
                    "GST_REGISTRY_1_0": str(Path(temporary) / "registry.bin"),
                }
            )
        finally:
            planted.unlink()
    in_user_folder = lambda file: file.parent.name == "plugins"
    print("| Start | Uses the plugin from the user folder |")
    print("|---|---|")
    print(f"| default settings | {'yes' if in_user_folder(default) else 'no'} |")
    print(f"| restricted | {'yes' if in_user_folder(restricted) else 'no'} |")
    return 0 if in_user_folder(default) and not in_user_folder(restricted) else 1


if __name__ == "__main__":
    raise SystemExit(main())
