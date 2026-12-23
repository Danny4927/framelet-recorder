#!/usr/bin/env python3
"""Encoder matrix spike (roadmap B3): runs every candidate encoder for real.

Drives `gst-launch-1.0` with synthetic pictures and tones only; no camera,
screen, microphone, or network is used. Results go to a JSON file and a
Markdown table on standard output. Standard library only, Python 3.10+.

    python run.py --output-dir <empty or new directory> [--seconds 10] [--quick]

`ffprobe`/`ffmpeg` are optional; without them files are checked by decoding
them with GStreamer, and quality is not measured.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

BITRATE = 8_000_000
AUDIO_BITRATE = 128_000
FPS = 30
TIMEOUT = 300
K = BITRATE // 1000
I420 = "video/x-raw,format=I420"
NV12 = "video/x-raw,format=NV12"

# name -> (codec, element chain with real-time settings, input caps)
VIDEO = {
    "openh264enc": ("h264", f"openh264enc usage-type=screen rate-control=bitrate bitrate={BITRATE} complexity=low multi-thread=0 gop-size=60 ! h264parse", I420),
    "x264enc": ("h264", f"x264enc bitrate={K} speed-preset=veryfast key-int-max=60 ! h264parse", I420),
    "mfh264enc": ("h264", f"mfh264enc bitrate={K} gop-size=60 ! h264parse", NV12),
    "vah264enc": ("h264", f"vah264enc bitrate={K} ! h264parse", NV12),
    "nvh264enc": ("h264", f"nvh264enc bitrate={K} ! h264parse", NV12),
    "vp8enc": ("vp8", f"vp8enc target-bitrate={BITRATE} deadline=1 cpu-used=8 threads=4 keyframe-max-dist=60", I420),
    "vp9enc": ("vp9", f"vp9enc target-bitrate={BITRATE} deadline=1 cpu-used=8 threads=4 row-mt=true tile-columns=2 keyframe-max-dist=60", I420),
    "av1enc": ("av1", f"av1enc target-bitrate={K} usage-profile=realtime cpu-used=9 threads=4 row-mt=true ! av1parse", I420),
    "svtav1enc": ("av1", f"svtav1enc target-bitrate={K} preset=12 ! av1parse", I420),
}
AUDIO = {
    "mfaacenc": ("aac", f"mfaacenc bitrate={AUDIO_BITRATE} ! aacparse"),
    "fdkaacenc": ("aac", f"fdkaacenc bitrate={AUDIO_BITRATE} ! aacparse"),
    "voaacenc": ("aac", f"voaacenc bitrate={AUDIO_BITRATE} ! aacparse"),
    "avenc_aac": ("aac", f"avenc_aac bitrate={AUDIO_BITRATE} ! aacparse"),
    "opusenc": ("opus", f"opusenc bitrate={AUDIO_BITRATE}"),
    "vorbisenc": ("vorbis", f"vorbisenc bitrate={AUDIO_BITRATE}"),
    "flacenc": ("flac", "flacenc ! flacparse"),
}
MUX = {
    "mp4": "mp4mux",
    "mp4-fragmented": "mp4mux fragment-duration=1000",
    "mkv": "matroskamux",
    "webm": "webmmux",
}
SOURCES = {
    # Large flat areas, sharp edges, text, steady movement: like a desktop.
    "screen": 'videotestsrc num-buffers={n} pattern=smpte100 horizontal-speed=6{live} ! {caps} ! timeoverlay font-desc="Sans 24"',
    # Every pixel changes in every frame: worst case.
    "motion": "videotestsrc num-buffers={n} pattern=zone-plate kx2=12 ky2=12 kt=4{live} ! {caps}",
}


def gst(tool: str) -> str:
    found = shutil.which(tool)
    if not found:
        sys.exit(f"{tool} not found: install GStreamer and add its bin directory to PATH")
    return found


def split(pipeline: str) -> list[str]:
    """Splits a pipeline description into arguments (only double quotes are used)."""
    return [part.replace('"', "") for part in re.findall(r'(?:[^\s"]|"[^"]*")+', pipeline)]


def run(pipeline: str, env: dict | None = None) -> dict:
    """Runs a pipeline to its end and returns outcome, wall time and CPU time."""
    before = os.times()
    start = time.perf_counter()
    try:
        done = subprocess.run([gst("gst-launch-1.0"), "-q", *split(pipeline)], capture_output=True, text=True, errors="replace", timeout=TIMEOUT, env=env)
        code, text = done.returncode, done.stderr + done.stdout
    except subprocess.TimeoutExpired:
        code, text = None, "timeout"
    after = os.times()
    cpu = after.children_user + after.children_system - before.children_user - before.children_system
    errors = [line.strip() for line in text.splitlines() if re.search(r"ERROR|erroneous|no element|could not link|not-negotiated", line, re.I)]
    return {"ok": code == 0, "exit": code, "wall_s": round(time.perf_counter() - start, 3), "cpu_s": round(cpu, 2) if cpu else None, "errors": errors[:3]}


def inspect(element: str) -> dict | None:
    done = subprocess.run([gst("gst-inspect-1.0"), element], capture_output=True, text=True, errors="replace")
    if done.returncode:
        return None
    info = {}
    for key in ("License", "Version", "Source module", "Filename", "Long-name"):
        match = re.search(rf"^\s+{key}\s+(.+)$", done.stdout, re.M)
        if match:
            info[key.lower().replace(" ", "_")] = Path(match[1].strip()).name if key == "Filename" else match[1].strip()
    return info


def location(path: Path) -> str:
    return f'location="{path.as_posix()}"'


def source(kind: str, frames: int, width: int, height: int, pixel: str, live: bool = False) -> str:
    caps = f"{pixel},width={width},height={height},framerate={FPS}/1"
    return SOURCES[kind].format(n=frames, caps=caps, live=" is-live=true" if live else "")


def tone(seconds: float, rate: int = 48_000, live: bool = False) -> str:
    buffers = max(1, round(seconds * rate / 1024))
    return f"audiotestsrc num-buffers={buffers} samplesperbuffer=1024 freq=440 volume=0.3{' is-live=true' if live else ''} ! audioconvert ! audio/x-raw,rate={rate},channels=2"


def probe(path: Path) -> dict:
    """Reads the file back completely and counts what can be decoded."""
    if not path.exists() or path.stat().st_size == 0:
        return {"readable": False, "bytes": 0}
    result: dict = {"bytes": path.stat().st_size}
    if shutil.which("ffprobe"):
        done = subprocess.run(["ffprobe", "-v", "error", "-count_frames", "-show_entries", "stream=codec_name,codec_type,profile,width,height,sample_rate,channels,nb_read_frames:format=duration,format_name", "-of", "json", str(path)], capture_output=True, text=True, errors="replace")
        data = json.loads(done.stdout or "{}")
        streams = data.get("streams", [])
        result.update(readable=done.returncode == 0 and any(int(s.get("nb_read_frames") or 0) for s in streams), by="ffprobe", streams=streams, format=data.get("format", {}), messages=done.stderr.strip().splitlines()[:2])
    else:
        done = subprocess.run([gst("gst-launch-1.0"), "-q", *split(f"filesrc {location(path)} ! decodebin name=d ! fakesink sync=false")], capture_output=True, text=True, errors="replace", timeout=TIMEOUT)
        result.update(readable=done.returncode == 0, by="gstreamer", messages=done.stderr.strip().splitlines()[:2])
    return result


def ssim(path: Path, reference: Path) -> float | None:
    done = subprocess.run(["ffmpeg", "-hide_banner", "-i", str(path), "-i", str(reference), "-lavfi", "[0:v]setpts=N[a];[1:v]setpts=N[b];[a][b]ssim", "-f", "null", "-"], capture_output=True, text=True, errors="replace")
    match = re.search(r"All:([0-9.]+)", done.stderr)
    return round(float(match[1]), 4) if match else None


def record(target: Path, video: str | None, audio: str | None, mux: str, seconds: float, kind: str = "screen", size=(1920, 1080), live: bool = False) -> str:
    parts = [f"{MUX[mux]} name=m ! filesink {location(target)}"]
    if video:
        _, chain, pixel = VIDEO[video]
        parts.append(f"{source(kind, round(seconds * FPS), *size, pixel, live)} ! queue ! {chain} ! queue ! m.")
    if audio:
        parts.append(f"{tone(seconds, live=live)} ! audioconvert ! queue ! {AUDIO[audio][1]} ! queue ! m.")
    return " ".join(parts)


def interrupted(pipeline: str, target: Path, after: float) -> dict:
    """Kills the process without any chance to finalize, like a crash."""
    process = subprocess.Popen([gst("gst-launch-1.0"), "-q", *split(pipeline)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(after)
    alive = process.poll() is None
    process.kill()
    process.wait()
    return {"was_running": alive, **probe(target)}


def without_plugin(filename: str, pipeline: str) -> dict:
    """Runs a pipeline with one plugin file hidden."""
    shown = subprocess.run([gst("gst-inspect-1.0"), "coreelements"], capture_output=True, text=True).stdout
    plugins = Path(re.search(r"Filename\s+(.+)", shown)[1].strip()).parent
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as hidden:
        for plugin in [*plugins.glob("*.so"), *plugins.glob("*.dll")]:
            if plugin.name != Path(filename).name:
                # Symbolic links need extra rights on Windows.
                if plugin.suffix == ".dll":
                    shutil.copy(plugin, hidden)
                else:
                    (Path(hidden) / plugin.name).symlink_to(plugin)
        env = {**os.environ, "GST_PLUGIN_SYSTEM_PATH_1_0": hidden, "GST_REGISTRY": str(Path(hidden) / "registry.bin")}
        return run(pipeline, env)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--quick", action="store_true", help="skip 4K and the quality measurement")
    parser.add_argument("--failures-only", action="store_true", help="only kill recordings and hide encoders")
    args = parser.parse_args()
    out = args.output_dir
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        sys.exit(f"{out} is not empty")

    version = subprocess.run([gst("gst-launch-1.0"), "--version"], capture_output=True, text=True).stdout.splitlines()
    report: dict = {"system": platform.platform(), "cpus": os.cpu_count(), "gstreamer": version[1] if len(version) > 1 else "?", "seconds": args.seconds, "video_bitrate": BITRATE, "elements": {}, "video": {}, "audio": {}, "files": {}, "interrupted": {}, "failures": {}}
    for name in [*VIDEO, *AUDIO, "mp4mux", "matroskamux", "webmmux"]:
        report["elements"][name] = inspect(name)
    have_video = [name for name in VIDEO if report["elements"][name]]
    have_audio = [name for name in AUDIO if report["elements"][name]]
    frames = args.seconds * FPS

    report["baseline"] = {kind: run(f"{source(kind, frames, 1920, 1080, I420)} ! queue ! fakesink sync=false") for kind in SOURCES}
    references = {}
    if not args.quick and not args.failures_only and shutil.which("ffmpeg") and inspect("avenc_ffv1"):
        for kind in SOURCES:
            references[kind] = out / f"reference-{kind}.mkv"
            run(f"{source(kind, frames, 1920, 1080, I420)} ! queue ! avenc_ffv1 ! matroskamux ! filesink {location(references[kind])}")

    for name in [] if args.failures_only else have_video:
        entry = report["video"][name] = {}
        for kind in SOURCES:
            target = out / f"{name}-{kind}.mkv"
            result = run(record(target, name, None, "mkv", args.seconds, kind))
            result["realtime"] = round(args.seconds / result["wall_s"], 2)
            result["file"] = probe(target)
            if kind in references:
                result["ssim"] = ssim(target, references[kind])
            entry[kind] = result
        # Window capture produces arbitrary sizes.
        target = out / f"{name}-odd.mkv"
        entry["odd_1365x767"] = {**run(record(target, name, None, "mkv", 1, size=(1365, 767))), "file": probe(target)}
        if not args.quick:
            target = out / f"{name}-4k.mkv"
            result = run(record(target, name, None, "mkv", 4, size=(3840, 2160)))
            entry["4k"] = {**result, "realtime": round(4 / result["wall_s"], 2), "file": probe(target)}

    for name in [] if args.failures_only else have_audio:
        entry = report["audio"][name] = {}
        for rate in (16_000, 44_100, 48_000, 96_000):
            target = out / f"{name}-{rate}.mka"
            entry[str(rate)] = {**run(f"{tone(5, rate)} ! audioconvert ! {AUDIO[name][1]} ! matroskamux ! filesink {location(target)}"), "file": probe(target)}

    def first(codec: str, table: dict, available: list[str]) -> str | None:
        return next((n for n in available if table[n][0] == codec), None)

    aac, opus = first("aac", AUDIO, have_audio), first("opus", AUDIO, have_audio)
    combinations = [(v, aac, "mp4") for v in have_video if VIDEO[v][0] == "h264"]
    combinations += [(v, opus, "webm") for v in have_video if VIDEO[v][0] in ("vp8", "vp9", "av1")]
    h264 = first("h264", VIDEO, have_video)
    combinations += [(h264, opus, "mp4"), (h264, opus, "mkv"), ("av1enc" if "av1enc" in have_video else None, opus, "mp4")]
    combinations += [(None, n, "mp4") for n in have_audio if AUDIO[n][0] in ("aac", "opus", "flac")] + [(None, opus, "webm")]
    for video, audio, mux in [] if args.failures_only else combinations:
        if audio is None:
            continue
        name = f"{video or 'audio-only'}+{audio}.{mux}"
        target = out / name
        report["files"][name] = {**run(record(target, video, audio, mux, 3)), "file": probe(target)}

    crash = [(h264, aac, "mp4"), (h264, aac, "mp4-fragmented"), (h264, opus, "mkv"), ("vp8enc" if "vp8enc" in have_video else None, opus, "webm"), (None, aac, "mp4"), (None, aac, "mp4-fragmented"), (None, opus, "webm")]
    if "vp9enc" in have_video:
        crash.append(("vp9enc", opus, "webm"))
    if "mfh264enc" in have_video:
        crash += [("mfh264enc", aac, "mp4"), ("mfh264enc", aac, "mp4-fragmented")]
    for video, audio, mux in crash:
        if audio is None:
            continue
        name = f"{video or 'audio-only'}+{audio}.{mux}"
        target = out / f"killed-{name}"
        report["interrupted"][name] = interrupted(record(target, video, audio, mux, 60, size=(1280, 720), live=True), target, 8)

    report["failures"]["unknown element"] = run("videotestsrc num-buffers=1 ! framelet_no_such_encoder ! fakesink")
    hide = "mfh264enc" if "mfh264enc" in have_video else h264
    if hide:
        plugin = report["elements"][hide]["filename"]
        target = out / "hidden-plugin.mkv"
        hidden = without_plugin(plugin, record(target, hide, None, "mkv", 1))
        report["failures"][f"{hide} plugin file missing"] = {**hidden, "output_bytes": target.stat().st_size if target.exists() else None}
        if "vp9enc" in have_video and opus:
            target = out / "hidden-plugin-fallback.webm"
            fallback = without_plugin(plugin, record(target, "vp9enc", opus, "webm", 1))
            report["failures"][f"{hide} plugin file missing, WebM instead"] = {**fallback, "file": probe(target)}
    report["failures"]["output folder missing"] = run(record(out / "missing" / "x.mkv", None, opus, "mkv", 1)) if opus else None

    (out / "report.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    print_tables(report)
    return 0


def frames_of(entry: dict, kind: str) -> str:
    for stream in entry["file"].get("streams", []):
        if stream.get("codec_type") == kind:
            return str(stream.get("nb_read_frames", "?"))
    return "readable" if entry["file"].get("readable") else "unreadable"


def print_tables(report: dict) -> None:
    def row(*cells) -> None:
        print("| " + " | ".join("—" if c is None else str(c) for c in cells) + " |")

    print(f"{report['system']}, {report['cpus']} CPUs, {report['gstreamer']}\n")
    print("| Element | Present | Plugin licence | Module, version |\n|---|---|---|---|")
    for name, info in report["elements"].items():
        row(name, "yes" if info else "no", (info or {}).get("license"), f"{info.get('source_module')} {info.get('version')}" if info else None)
    print("\nSource alone:", {k: f"{report['seconds'] / v['wall_s']:.1f}x real time" for k, v in report["baseline"].items()})
    print("\n| Video encoder | Content | Real time | CPU s | MB | Frames | SSIM |\n|---|---|---|---|---|---|---|")
    for name, kinds in report["video"].items():
        for kind, e in kinds.items():
            row(name, kind, f"{e['realtime']}x" if "realtime" in e else None, e["cpu_s"], round(e["file"]["bytes"] / 1e6, 2), frames_of(e, "video") if e["ok"] else f"FAILED {e['errors'][:1]}", e.get("ssim"))
    print("\n| Audio encoder | Input rate | Result | kbit/s |\n|---|---|---|---|")
    for name, rates in report["audio"].items():
        for rate, e in rates.items():
            row(name, rate, "ok" if e["ok"] and e["file"].get("readable") else "rejected", round(e["file"]["bytes"] * 8 / 5000) if e["ok"] else None)
    print("\n| File | Written | Read back | Video frames | Audio frames |\n|---|---|---|---|---|")
    for name, e in report["files"].items():
        row(name, e["ok"], e["file"].get("readable"), frames_of(e, "video") if not name.startswith("audio-only") else None, frames_of(e, "audio"))
    print("\n| Killed after 8 s | Read back | Video frames | Audio frames | Bytes |\n|---|---|---|---|---|")
    for name, e in report["interrupted"].items():
        wrapped = {"file": e}
        row(name, e.get("readable"), frames_of(wrapped, "video") if not name.startswith("audio-only") else None, frames_of(wrapped, "audio"), e["bytes"])
    print("\n| Failure | Exit code | Seconds | Message |\n|---|---|---|---|")
    for name, e in report["failures"].items():
        if e:
            row(name, e["exit"], e["wall_s"], "; ".join(e["errors"]))


if __name__ == "__main__":
    raise SystemExit(main())
