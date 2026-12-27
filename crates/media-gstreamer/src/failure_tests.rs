#![forbid(unsafe_code)]
//! Roadmap D-3: a failure never becomes a completed recording, and what was
//! recorded is kept. The application core runs with this adapter, the real
//! storage adapter, and real files; only the microphone is a stand-in.
//!
//! The plugin rules are not the subject here, so the tests use the installed
//! GStreamer directly.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use framelet_capture_api::{AudioBlock, SourceId};
use framelet_core::contract::fakes::{
    FakeCapture, FakeCaptureControl, FakeClock, FakeEvents, Faults, Log,
};
use framelet_core::data_plane::{AudioDelivery, AudioSink};
use framelet_core::ports::{RecordingEvent, SelectedSource};
use framelet_core::{
    ApplicationError, PrepareRecording, RecordingApplication, RecordingCapability, RecordingMode,
    RecordingPorts, RecordingSources, RecordingState, RecordingUseCases, Recoverability,
};
use framelet_storage::FileSystemRecordingStorage;
use gstreamer as gst;

use super::*;

pub(crate) const ID: RecordingId = RecordingId::new(1);
const BLOCK: Duration = Duration::from_millis(10);

/// A new folder that is removed on drop.
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "framelet-media-failure-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn files(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

pub(crate) fn format() -> MicrophoneFormat {
    gst::init().unwrap();
    MicrophoneFormat::installed().unwrap()
}

/// A microphone recording into `folder`, driven like the desktop does.
pub(crate) struct Take {
    pub application: RecordingApplication,
    events: FakeEvents,
    pub microphone: FakeCaptureControl<AudioSink>,
    pub clock: FakeClock,
    folder: PathBuf,
}

impl Take {
    pub fn start(folder: &Path, encoding: &'static str) -> Self {
        gst::init().unwrap();
        let clock = FakeClock::default();
        let events = FakeEvents::new(Log::default());
        let capture = FakeCapture::microphone(Log::default(), Faults::default());
        let microphone = capture.control();
        let media = GStreamerMediaPipeline {
            clock: Arc::new(clock.clone()),
            encoding,
            video: None,
            next_session: 1,
            sessions: HashMap::new(),
        };
        let mut application = RecordingApplication::new(RecordingPorts {
            storage: Box::new(FileSystemRecordingStorage::new(folder).unwrap()),
            media: Box::new(media),
            screen: None,
            camera: None,
            microphone: Some(Box::new(capture)),
            events: Box::new(events.clone()),
        });
        application
            .prepare(PrepareRecording {
                recording_id: ID,
                configuration: RecordingConfiguration::new(RecordingMode::Microphone, false)
                    .unwrap(),
                sources: RecordingSources {
                    microphone: Some(SelectedSource {
                        id: SourceId::new("mic").unwrap(),
                        display_name: "Test".into(),
                    }),
                    ..RecordingSources::default()
                },
            })
            .unwrap();
        application.start(ID).unwrap();
        Self {
            application,
            events,
            microphone,
            clock,
            folder: folder.to_path_buf(),
        }
    }

    /// Sends noise-like audio of this length; returns false as soon as the
    /// pipeline takes no more.
    pub fn play(&mut self, length: Duration) -> bool {
        let end = self.clock.now() + length;
        let mut noise = 1_u32;
        while self.clock.now() < end {
            let samples: Vec<f32> = (0..480)
                .map(|_| {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (noise >> 16) as f32 / 65_536.0 - 0.5
                })
                .collect();
            let block = AudioBlock::new(48_000, 1, self.clock.now(), None, samples).unwrap();
            self.clock.advance(BLOCK);
            let delivery = self
                .microphone
                .with_sink(|sink| {
                    while sink.monitor().stats().queued > 100 {
                        if sink.monitor().stats().consumer_closed {
                            return AudioDelivery::Closed;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    sink.try_send(block)
                })
                .unwrap();
            if delivery == AudioDelivery::Closed {
                return false;
            }
        }
        true
    }

    /// Waits until the core notices by itself that the pipeline has failed.
    fn wait_for_failure(&mut self) -> ApplicationError {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.application.process_source_losses(ID) {
                Ok(RecordingState::Recording) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(state) => panic!("{state:?} instead of a failure"),
                Err(error) => return error,
            }
        }
    }

    /// Asserts that `error` ended the recording without success and returns
    /// the kept file with what was reported about it.
    pub fn assert_failed(&self, error: &ApplicationError) -> (PathBuf, Recoverability) {
        match error {
            ApplicationError::CapabilityFailed { failure, .. } => {
                assert_eq!(failure.capability, RecordingCapability::MediaPipeline);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(self.application.state(ID), Ok(RecordingState::Failed));
        let session = self.application.session(ID).unwrap();
        assert!(session.artifact().is_none());
        let history = self.events.history();
        assert!(
            !history
                .iter()
                .any(|event| matches!(event, RecordingEvent::Completed { .. })),
            "{history:?}"
        );
        let Some(RecordingEvent::Failed { recoverability, .. }) = history.last() else {
            panic!("{history:?}");
        };
        (assert_only_a_candidate(&self.folder), *recoverability)
    }
}

/// Nothing was published, and the next start finds the unfinished file.
fn assert_only_a_candidate(folder: &Path) -> PathBuf {
    let storage = FileSystemRecordingStorage::new(folder).unwrap();
    let candidates = storage.find_orphaned_temporary_files().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(files(folder), candidates);
    candidates[0].clone()
}

/// Decoded length in seconds; errors about the missing end are expected.
pub(crate) fn playable_seconds(file: &Path) -> f64 {
    let done = Process::new("ffmpeg")
        .args(["-v", "quiet", "-i"])
        .arg(file)
        .args(["-f", "s16le", "-ac", "1", "-ar", "48000", "-"])
        .output()
        .expect("ffmpeg is required for this test");
    done.stdout.len() as f64 / 96_000.0
}

/// Proves that the harness can succeed, so the failures below mean something.
#[test]
fn an_undisturbed_recording_is_completed() {
    let folder = Folder::new();
    let mut take = Take::start(&folder.0, format().encoding());
    assert!(take.play(Duration::from_secs(1)));
    assert_eq!(take.application.stop(ID), Ok(RecordingState::Completed));
    let published = files(&folder.0);
    assert_eq!(published.len(), 1);
    assert!(playable_seconds(&published[0]) > 0.9);
}

#[test]
fn an_encoder_error_ends_the_recording_without_success() {
    // `identity` fails in place of the encoder after 300 blocks (3 s).
    let encoding = match format() {
        MicrophoneFormat::M4a => {
            "identity error-after=300 ! mfaacenc ! aacparse ! mp4mux fragment-duration=1000"
        }
        MicrophoneFormat::WebmOpus => "identity error-after=300 ! opusenc ! webmmux",
    };
    let folder = Folder::new();
    let mut take = Take::start(&folder.0, encoding);
    assert!(
        !take.play(Duration::from_secs(60)),
        "the producer must learn that the recording ended"
    );
    let error = take.wait_for_failure();
    let (file, recoverability) = take.assert_failed(&error);
    assert_eq!(recoverability, Recoverability::Possible);
    let seconds = playable_seconds(&file);
    assert!(seconds > 1.0, "{seconds} s of 3 s");
}

/// No audio ever arrived: the user is not told that something was kept.
#[test]
fn a_recording_without_audio_leaves_nothing_to_recover() {
    let folder = Folder::new();
    let mut take = Take::start(&folder.0, format().encoding());
    let error = take.application.stop(ID).unwrap_err();
    let (file, recoverability) = take.assert_failed(&error);
    assert_eq!(recoverability, Recoverability::Nothing);
    assert_eq!(fs::metadata(file).unwrap().len(), 0);
}

/// Runs the test `name` again as a separate process that records into
/// `folder`.
fn victim(program: &mut Process, name: &str, folder: &Path) -> std::process::Child {
    program
        .args(["--exact", &format!("failure_tests::{name}"), "--nocapture"])
        .env(VICTIM, folder)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

const VICTIM: &str = "FRAMELET_TEST_FAILURE_VICTIM";

/// The file system refuses to let the file grow while recording.
#[cfg(target_os = "linux")]
#[test]
fn a_write_error_ends_the_recording_without_success() {
    const NAME: &str = "a_write_error_ends_the_recording_without_success";
    if let Some(folder) = std::env::var_os(VICTIM) {
        let mut take = Take::start(Path::new(&folder), format().encoding());
        assert!(!take.play(Duration::from_secs(600)));
        let error = take.wait_for_failure();
        let (file, recoverability) = take.assert_failed(&error);
        assert_eq!(recoverability, Recoverability::Possible);
        let seconds = playable_seconds(&file);
        assert!(seconds > 1.0, "{seconds} s");
        println!("\nchecked");
        return;
    }
    format(); // writes GStreamer's plugin list before files are limited
    let folder = Folder::new();
    // 256 blocks of 512 bytes; with the signal ignored, writing fails.
    let mut shell = Process::new("sh");
    shell
        .args(["-c", "trap '' XFSZ; ulimit -f 256; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap());
    let done = victim(&mut shell, NAME, &folder.0)
        .wait_with_output()
        .unwrap();
    let output = String::from_utf8_lossy(&done.stdout);
    assert!(
        done.status.success() && output.contains("\nchecked"),
        "{output}"
    );
}

#[test]
fn a_file_that_is_not_finished_in_time_is_no_success() {
    // `identity` delays every block, so the end arrives far too late.
    let encoding = match format() {
        MicrophoneFormat::M4a => "identity sleep-time=400000 ! mfaacenc ! aacparse ! mp4mux",
        MicrophoneFormat::WebmOpus => "identity sleep-time=400000 ! opusenc ! webmmux",
    };
    let folder = Folder::new();
    let mut take = Take::start(&folder.0, encoding);
    assert!(take.play(Duration::from_millis(900)));
    let started = Instant::now();
    let error = take.application.stop(ID).unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "waiting must end: {:?}",
        started.elapsed()
    );
    assert!(error.to_string().contains("finished in time"), "{error}");
    take.assert_failed(&error);
}

#[test]
fn a_killed_process_leaves_only_the_unfinished_file() {
    if let Some(folder) = std::env::var_os(VICTIM) {
        let mut take = Take::start(Path::new(&folder), format().encoding());
        assert!(take.play(Duration::from_secs(10)));
        // The encoder has at most about two seconds left in the queues.
        std::thread::sleep(Duration::from_secs(1));
        println!("\nrecording");
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let folder = Folder::new();
    let mut process = victim(
        &mut Process::new(std::env::current_exe().unwrap()),
        "a_killed_process_leaves_only_the_unfinished_file",
        &folder.0,
    );
    let running = BufReader::new(process.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .any(|line| line == "recording");
    process.kill().unwrap();
    process.wait().unwrap();
    assert!(running, "the recording did not start");
    let seconds = playable_seconds(&assert_only_a_candidate(&folder.0));
    assert!(seconds > 7.0, "{seconds} s of 10 s");
}
