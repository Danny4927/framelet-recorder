#![forbid(unsafe_code)]
//! Runs tests in a process prepared by [`PluginPolicy`], which sees only the
//! plugins ADR-0031 allows, and inspects files with ffmpeg's tools.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use framelet_media_gstreamer::{MediaRuntime, PluginPolicy};
use gstreamer as gst;

/// Work folder of the running test; set only in the prepared process.
const WORK: &str = "FRAMELET_TEST_WORK";

const PLUGINS: [&str; 6] = [
    "coreelements",
    "app",
    "audioconvert",
    "audioresample",
    "videoconvertscale",
    "videotestsrc",
];
const FORMAT_PLUGINS: [&str; 3] = ["opus", "matroska", "vpx"];
const WINDOWS_PLUGINS: [&str; 4] = [
    "mediafoundation",
    "isomp4",
    "audioparsers",
    "videoparsersbad",
];

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A new folder that is removed on drop.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "framelet-gstreamer-{}-{}-{nonce}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn policy(work: &Path) -> PluginPolicy {
    PluginPolicy {
        plugin_folder: work.join("plugins"),
        registry_file: work.join("registry.bin"),
    }
}

/// Copies the allowed plugins of `sets` into the plugin folder.
fn install(work: &Path, sets: &[&[&str]]) {
    gst::init().unwrap();
    let core = gst::Registry::get()
        .find_plugin("coreelements")
        .and_then(|plugin| plugin.filename())
        .expect("GStreamer is not installed");
    let name = core.file_name().unwrap().to_str().unwrap();
    let folder = policy(work).plugin_folder;
    fs::create_dir_all(&folder).unwrap();
    for plugin in sets.iter().copied().flatten() {
        let file = name.replace("coreelements", plugin);
        fs::copy(core.with_file_name(&file), folder.join(&file))
            .unwrap_or_else(|error| panic!("{file}: {error}"));
    }
}

/// Command that runs the test `name` alone in a prepared process.
pub fn prepared(name: &str, work: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--nocapture"]);
    policy(work).apply(&mut command);
    command.env(WORK, work);
    command
}

fn run(name: &str, sets: &[&[&str]], body: impl FnOnce(MediaRuntime, &Path)) {
    if let Some(work) = std::env::var_os(WORK) {
        let work = PathBuf::from(work);
        let runtime = policy(&work).initialize().unwrap();
        body(runtime, &work);
        // Proves to the parent that the body really ran.
        fs::write(work.join("finished"), b"").unwrap();
        return;
    }
    let folder = Folder::new();
    install(folder.path(), sets);
    let done = prepared(name, folder.path()).output().unwrap();
    assert!(
        done.status.success() && folder.path().join("finished").exists(),
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
}

/// Runs `body` as the test `name` with the plugins of this platform.
pub fn in_prepared_process(name: &str, body: impl FnOnce(MediaRuntime, &Path)) {
    if cfg!(windows) {
        run(name, &[&PLUGINS, &WINDOWS_PLUGINS], body);
    } else {
        run(name, &[&PLUGINS, &FORMAT_PLUGINS], body);
    }
}

/// Like [`in_prepared_process`], but without a system encoder on any platform.
pub fn without_system_encoder(name: &str, body: impl FnOnce(MediaRuntime, &Path)) {
    run(name, &[&PLUGINS, &FORMAT_PLUGINS], body);
}

fn tool(name: &str, arguments: &[&str], file: &Path) -> Output {
    let mut command = Command::new(name);
    for argument in arguments {
        if *argument == "FILE" {
            command.arg(file);
        } else {
            command.arg(argument);
        }
    }
    command
        .output()
        .unwrap_or_else(|error| panic!("{name} is required for this test: {error}"))
}

/// What ffprobe reports about a file, as `key=value` lines.
pub fn probe(file: &Path) -> Vec<String> {
    let entries = "stream=codec_name,codec_type,sample_rate,channels:format=format_name,nb_streams";
    let arguments = [
        "-v",
        "error",
        "-show_entries",
        entries,
        "-of",
        "default=noprint_wrappers=1",
        "FILE",
    ];
    let done = tool("ffprobe", &arguments, file);
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success() && errors.is_empty(), "{errors}");
    String::from_utf8_lossy(&done.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Duration in seconds that the container declares.
pub fn declared_duration(file: &Path) -> f64 {
    let arguments = [
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "csv=p=0",
        "FILE",
    ];
    let done = tool("ffprobe", &arguments, file);
    let text = String::from_utf8_lossy(&done.stdout).trim().to_owned();
    text.parse().unwrap_or_else(|_| panic!("duration: {text}"))
}

/// Decodes the first channel of the whole file to samples at 48 kHz.
pub fn decode(file: &Path) -> Vec<f32> {
    let arguments = [
        "-v",
        "error",
        "-i",
        "FILE",
        "-f",
        "f32le",
        "-af",
        "pan=mono|c0=c0",
        "-ar",
        "48000",
        "-",
    ];
    let done = tool("ffmpeg", &arguments, file);
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    done.stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect()
}
