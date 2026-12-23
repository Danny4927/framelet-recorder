# Encoder matrix spike (roadmap B3)

Runs every candidate video and audio encoder with synthetic pictures and tones, reads the
files back, kills recordings half-way, and hides an encoder to see the error. The conclusions are in
[ADR-0030](../../docs/architecture/adr/ADR-0030-encoder-and-licence-matrix.md).

```bash
python3 poc/encoder-matrix/run.py --output-dir /tmp/framelet-matrix   # about 4 minutes
python3 poc/encoder-matrix/run.py --failures-only --output-dir /tmp/framelet-failures   # under 2 minutes
python3 poc/encoder-matrix/footprint.py                               # package size per format
python3 poc/encoder-matrix/plugin_paths.py                           # which plugin folders are used
python3 poc/encoder-matrix/allowlist.py                              # record with the allowed plugins only
```

Needs Python 3.10+, the GStreamer command-line tools, and the plugin sets to be tested; `ffmpeg` and
`ffprobe` are optional. On Ubuntu: `gstreamer1.0-tools`, `gstreamer1.0-plugins-{base,good,bad,ugly}`,
`gstreamer1.0-libav`, `gstreamer1.0-fdkaac`. On Windows see
`.github/workflows/encoder-matrix.yml`, which runs the spike on a GitHub runner.

Limits: the scripts drive GStreamer's own tools and are not a media adapter. No camera, screen,
microphone, or network is used. Speeds include the test source. The output files are not played in
real players.
