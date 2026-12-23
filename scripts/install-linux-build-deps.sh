#!/usr/bin/env bash
# Install the native build dependencies for Slint, PipeWire, ALSA and GStreamer,
# and ffmpeg, which the media tests use to inspect recordings,
# on Debian/Ubuntu. Single source for CI (.github/actions/linux-build-deps) and
# for Claude Code cloud-session setup. Must run as root or with sudo.
set -euo pipefail

packages=(
  libxkbcommon-dev libwayland-dev libx11-xcb-dev libxcb1-dev libxcb-render0-dev
  libxcb-shape0-dev libxcb-xfixes0-dev libfontconfig1-dev libfreetype6-dev
  libpipewire-0.3-dev libasound2-dev
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good
  ffmpeg
)

sudo_cmd=()
if [ "$(id -u)" -ne 0 ]; then
  sudo_cmd=(sudo)
fi

"${sudo_cmd[@]}" apt-get update -o Acquire::Retries=3
"${sudo_cmd[@]}" apt-get install --yes -o Acquire::Retries=3 "${packages[@]}" || {
  echo "Package mirror returned a stale index; refreshing and retrying once."
  "${sudo_cmd[@]}" apt-get update -o Acquire::Retries=3
  "${sudo_cmd[@]}" apt-get install --yes -o Acquire::Retries=3 "${packages[@]}"
}
