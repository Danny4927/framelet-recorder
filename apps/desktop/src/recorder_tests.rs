#![forbid(unsafe_code)]
//! Recorder worker tests with the core's fakes and a manual clock.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use framelet_capture_api::SourceId;
use framelet_core::RecordingMode;
use framelet_core::contract::fakes::{
    FakeCapture, FakeCaptureControl, FakeClock, FakeMedia, FakeStorage, Faults, Log,
};
use framelet_core::data_plane::AudioSink;
use framelet_core::ports::SelectedSource;

use super::*;

const FORMATS: RecordingFormats = RecordingFormats {
    sound: RecordingFormat {
        name: "Sound",
        is_fallback: false,
    },
    video: Some(RecordingFormat {
        name: "Video",
        is_fallback: false,
    }),
};

fn selected() -> Option<SelectedSource> {
    Some(SelectedSource {
        id: SourceId::new("mic").unwrap(),
        display_name: "Fake".into(),
    })
}

struct FakeBackend {
    log: Log,
    faults: Faults,
    capture: Arc<Mutex<Option<FakeCaptureControl<AudioSink>>>>,
    next: u64,
}

impl RecordingBackend for FakeBackend {
    fn prepare_media(&mut self) -> Result<RecordingFormats, MediaProblem> {
        self.log.push("backend.prepare_media");
        if self.faults.is_set("backend.prepare_media") {
            return Err(MediaProblem::NotInstalled);
        }
        Ok(FORMATS)
    }

    fn sources(&mut self, kind: SourceKind) -> Result<Vec<SourceDescriptor>, PortError> {
        self.log.push(format!("backend.sources {kind:?}"));
        Ok(vec![SourceDescriptor {
            id: SourceId::new("mic").unwrap(),
            name: "Fake".into(),
            kind,
        }])
    }

    fn ports(
        &mut self,
        configuration: &RecordingConfiguration,
        _directory: &OutputDirectory,
        events: Box<dyn RecordingEventPublisher>,
    ) -> Result<RecordingPorts, PortError> {
        if self.faults.is_set("backend.ports") {
            return Err(PortError::PermissionDenied);
        }
        let microphone = FakeCapture::microphone(self.log.clone(), self.faults.clone());
        *self.capture.lock().unwrap() = Some(microphone.control());
        Ok(RecordingPorts {
            storage: Box::new(FakeStorage::new(self.log.clone(), self.faults.clone())),
            media: Box::new(FakeMedia::new(self.log.clone(), self.faults.clone())),
            screen: configuration
                .requires_source(SourceKind::Screen)
                .then(|| Box::new(FakeCapture::screen(self.log.clone(), self.faults.clone())) as _),
            camera: configuration
                .requires_source(SourceKind::Camera)
                .then(|| Box::new(FakeCapture::camera(self.log.clone(), self.faults.clone())) as _),
            microphone: Some(Box::new(microphone)),
            events,
        })
    }

    fn next_id(&mut self) -> RecordingId {
        self.next += 1;
        RecordingId::new(self.next)
    }
}

struct Setup {
    recorder: Recorder,
    updates: Receiver<RecorderUpdate>,
    pending: VecDeque<RecorderUpdate>,
    clock: FakeClock,
    log: Log,
    faults: Faults,
    capture: Arc<Mutex<Option<FakeCaptureControl<AudioSink>>>>,
}

impl Setup {
    fn new() -> Self {
        let mut setup = Self::starting(Faults::default());
        setup.wait(|update| matches!(update, RecorderUpdate::Media(Ok(_))));
        setup
    }

    /// The worker has just been started and may not have found anything yet.
    fn starting(faults: Faults) -> Self {
        let log = Log::default();
        let clock = FakeClock::default();
        let capture = Arc::default();
        let backend = FakeBackend {
            log: log.clone(),
            faults: faults.clone(),
            capture: Arc::clone(&capture),
            next: 0,
        };
        let (sender, updates) = channel();
        let recorder = Recorder::spawn(
            Box::new(backend),
            Arc::new(clock.clone()),
            Box::new(move |update| {
                let _ = sender.send(update);
            }),
        )
        .unwrap();
        Self {
            recorder,
            updates,
            pending: VecDeque::new(),
            clock,
            log,
            faults,
            capture,
        }
    }

    /// Returns the first update that matches, skipping others.
    fn wait(&mut self, matches: impl Fn(&RecorderUpdate) -> bool) -> RecorderUpdate {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let update = self.pending.pop_front().unwrap_or_else(|| {
                let left = deadline.saturating_duration_since(Instant::now());
                self.updates.recv_timeout(left).expect("expected update")
            });
            if matches(&update) {
                return update;
            }
        }
    }

    fn wait_phase(&mut self, phase: Phase) -> RecorderStatus {
        match self.wait(
            |update| matches!(update, RecorderUpdate::Status(status) if status.phase == phase),
        ) {
            RecorderUpdate::Status(status) => status,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn outcome(&mut self) -> Outcome {
        self.wait_phase(Phase::Idle).outcome.expect("outcome")
    }

    fn start(&self, countdown: bool) {
        self.start_mode(RecordingMode::Microphone, false, countdown);
    }

    fn start_mode(&self, mode: RecordingMode, microphone: bool, countdown: bool) {
        let path = if cfg!(windows) { r"C:\v" } else { "/v" };
        let configuration = RecordingConfiguration::new(mode, microphone).unwrap();
        let source = |kind| configuration.requires_source(kind).then(selected).flatten();
        assert!(self.recorder.send(RecorderCommand::Start {
            sources: RecordingSources {
                screen: source(SourceKind::Screen),
                camera: source(SourceKind::Camera),
                microphone: source(SourceKind::Microphone),
            },
            configuration,
            directory: OutputDirectory::new(path).unwrap(),
            countdown,
        }));
    }

    fn send(&self, command: RecorderCommand) {
        assert!(self.recorder.send(command));
    }

    fn called(&self, name: &str) -> bool {
        self.log.calls().iter().any(|call| call.contains(name))
    }
}

#[test]
fn microphones_are_shown_before_the_encoders_start_once() {
    for fault in ["none", "backend.prepare_media"] {
        let faults = Faults::default();
        faults.add(fault);
        let mut setup = Setup::starting(faults);
        setup.wait(|update| {
            matches!(
                update,
                RecorderUpdate::Sources(SourceKind::Microphone, Ok(_))
            )
        });
        let expected = if fault == "none" {
            Ok(FORMATS)
        } else {
            Err(MediaProblem::NotInstalled)
        };
        let update = setup.wait(|_| true);
        assert_eq!(update, RecorderUpdate::Media(expected));
        setup.recorder.finish();
        let calls = setup.log.calls();
        assert_eq!(
            calls,
            [
                "backend.sources Microphone",
                "backend.prepare_media",
                "backend.sources Screen",
                "backend.sources Camera"
            ]
        );
    }
}

#[test]
fn a_recording_is_saved_and_its_location_shown_only_at_the_end() {
    let mut setup = Setup::new();
    setup.start(false);
    assert_eq!(setup.wait_phase(Phase::Preparing).outcome, None);
    assert_eq!(setup.wait_phase(Phase::Recording).outcome, None);
    setup.send(RecorderCommand::Stop);
    assert_eq!(setup.wait_phase(Phase::Finishing).outcome, None);
    match setup.outcome() {
        Outcome::Saved { location, losses } => {
            assert!(!location.is_empty());
            assert_eq!(losses, Losses::default());
        }
        other => panic!("unexpected {other:?}"),
    }
    // The worker is ready for the next recording.
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.recorder.finish();
}

#[test]
fn countdown_counts_down_before_any_device_is_opened() {
    let mut setup = Setup::new();
    setup.start(true);
    setup.wait_phase(Phase::Countdown { seconds_left: 3 });
    setup.clock.advance(Duration::from_millis(1500));
    setup.wait_phase(Phase::Countdown { seconds_left: 2 });
    assert!(!setup.called("microphone.start"), "{:?}", setup.log.calls());
    setup.clock.advance(Duration::from_millis(1500));
    setup.wait_phase(Phase::Recording);
    assert!(setup.called("microphone.start"));
    setup.recorder.finish();
}

#[test]
fn stopping_the_countdown_records_nothing() {
    let mut setup = Setup::new();
    setup.start(true);
    setup.wait_phase(Phase::Countdown { seconds_left: 3 });
    setup.send(RecorderCommand::Stop);
    assert_eq!(setup.outcome(), Outcome::NotStarted);
    assert!(!setup.called("microphone.start"));
    assert!(setup.called("storage.abort"));
    setup.recorder.finish();
}

#[test]
fn elapsed_time_excludes_pauses() {
    let mut setup = Setup::new();
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.clock.advance(Duration::from_secs(5));
    setup.wait(
        |update| matches!(update, RecorderUpdate::Status(s) if s.elapsed == Duration::from_secs(5)),
    );
    setup.send(RecorderCommand::Pause);
    setup.wait_phase(Phase::Paused);
    setup.clock.advance(Duration::from_secs(60));
    setup.send(RecorderCommand::Resume);
    assert_eq!(
        setup.wait_phase(Phase::Recording).elapsed,
        Duration::from_secs(5)
    );
    setup.clock.advance(Duration::from_secs(2));
    setup.send(RecorderCommand::Stop);
    assert_eq!(
        setup.wait_phase(Phase::Finishing).elapsed,
        Duration::from_secs(7)
    );
    setup.recorder.finish();
}

#[test]
fn discard_removes_the_recording_and_claims_no_file() {
    let mut setup = Setup::new();
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.send(RecorderCommand::Discard);
    assert_eq!(setup.outcome(), Outcome::Discarded(None));
    assert!(setup.called("storage.abort"));
    assert!(!setup.called("storage.publish"));
    setup.recorder.finish();
}

#[test]
fn a_lost_microphone_ends_the_recording_with_a_failure() {
    let mut setup = Setup::new();
    setup.faults.add("storage.begin.written");
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    if let Some(control) = setup.capture.lock().unwrap().as_ref() {
        control.lose_all();
    }
    match setup.outcome() {
        Outcome::Failed {
            error: ApplicationError::SourceLost { .. },
            recoverability: Some(Recoverability::Possible),
        } => {}
        other => panic!("unexpected {other:?}"),
    }
    assert!(!setup.called("storage.publish"));
    setup.recorder.finish();
}

#[test]
fn a_crashed_pipeline_ends_the_recording_without_a_command() {
    for (fault, expected) in [
        ("storage.begin.written", Recoverability::Possible),
        ("none", Recoverability::Nothing),
        ("storage.keep", Recoverability::Unknown),
    ] {
        let mut setup = Setup::new();
        for fault in ["media.start.crash", "media.drain", fault] {
            setup.faults.add(fault);
        }
        setup.start(false);
        match setup.outcome() {
            Outcome::Failed {
                recoverability: Some(actual),
                ..
            } => assert_eq!(actual, expected, "{fault}"),
            other => panic!("{fault}: unexpected {other:?}"),
        }
        assert!(!setup.called("storage.publish"));
        setup.recorder.finish();
    }
}

#[test]
fn failures_before_capture_keep_nothing() {
    for fault in [
        "backend.ports",
        "storage.begin",
        "media.prepare",
        "media.start",
    ] {
        let mut setup = Setup::new();
        setup.faults.add(fault);
        setup.start(false);
        match setup.outcome() {
            Outcome::Failed {
                recoverability: None,
                ..
            } => {}
            other => panic!("{fault}: unexpected {other:?}"),
        }
        setup.recorder.finish();
    }
}

#[test]
fn a_failed_pause_is_reported_and_the_recording_continues() {
    let mut setup = Setup::new();
    setup.faults.add("media.pause");
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.send(RecorderCommand::Pause);
    setup.wait(|update| {
        matches!(
            update,
            RecorderUpdate::Status(RecorderStatus {
                phase: Phase::Recording,
                outcome: Some(Outcome::CommandFailed(_)),
                ..
            })
        )
    });
    setup.send(RecorderCommand::Stop);
    assert!(matches!(setup.outcome(), Outcome::Saved { .. }));
    setup.recorder.finish();
}

#[test]
fn shutdown_saves_an_active_recording_first() {
    let mut setup = Setup::new();
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.send(RecorderCommand::Shutdown);
    assert!(matches!(setup.outcome(), Outcome::Saved { .. }));
    assert_eq!(
        setup.wait(|update| matches!(update, RecorderUpdate::ShutDown { .. })),
        RecorderUpdate::ShutDown { clean: true }
    );
    assert!(setup.called("storage.publish"));
    setup.recorder.finish();
}

#[test]
fn shutdown_reports_a_recording_that_could_not_be_saved() {
    let mut setup = Setup::new();
    setup.faults.add("storage.publish");
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.send(RecorderCommand::Shutdown);
    assert_eq!(
        setup.wait(|update| matches!(update, RecorderUpdate::ShutDown { .. })),
        RecorderUpdate::ShutDown { clean: false }
    );
}

#[test]
fn commands_that_do_not_fit_the_state_are_harmless() {
    let mut setup = Setup::new();
    for command in [
        RecorderCommand::Pause,
        RecorderCommand::Resume,
        RecorderCommand::Stop,
        RecorderCommand::Discard,
    ] {
        setup.send(command);
    }
    setup.start(false);
    setup.wait_phase(Phase::Recording);
    setup.start(false);
    setup.send(RecorderCommand::Resume);
    setup.send(RecorderCommand::Refresh(SourceKind::Camera));
    setup.send(RecorderCommand::Stop);
    assert!(matches!(setup.outcome(), Outcome::Saved { .. }));
    let begun = setup.log.calls();
    let begun = begun.iter().filter(|call| call.contains("storage.begin"));
    assert_eq!(begun.count(), 1);
    setup.recorder.finish();
}

#[test]
fn every_mode_opens_exactly_its_sources() {
    use RecordingMode::{Microphone, Screen, ScreenAndWebcam, Webcam};
    for (mode, microphone, expected) in [
        (Microphone, false, &["microphone"][..]),
        (Screen, false, &["screen"]),
        (Screen, true, &["screen", "microphone"]),
        (Webcam, true, &["camera", "microphone"]),
        (ScreenAndWebcam, false, &["screen", "camera"]),
    ] {
        let mut setup = Setup::new();
        setup.start_mode(mode, microphone, false);
        setup.wait_phase(Phase::Recording);
        for source in ["screen", "camera", "microphone"] {
            assert_eq!(
                setup.called(&format!("{source}.start")),
                expected.contains(&source),
                "{mode:?} {source}"
            );
        }
        setup.send(RecorderCommand::Stop);
        assert!(matches!(setup.outcome(), Outcome::Saved { .. }), "{mode:?}");
        setup.recorder.finish();
    }
}

#[test]
fn a_lost_optional_microphone_is_shown_and_the_recording_goes_on() {
    let mut setup = Setup::new();
    setup.start_mode(RecordingMode::Screen, true, false);
    assert!(!setup.wait_phase(Phase::Recording).microphone_lost);
    if let Some(control) = setup.capture.lock().unwrap().as_ref() {
        control.lose_all();
    }
    setup.wait(|update| {
        matches!(
            update,
            RecorderUpdate::Status(RecorderStatus {
                phase: Phase::Recording,
                microphone_lost: true,
                ..
            })
        )
    });
    setup.send(RecorderCommand::Stop);
    match setup.outcome() {
        Outcome::Saved { losses, .. } => assert!(losses.microphone),
        other => panic!("unexpected {other:?}"),
    }
    setup.recorder.finish();
}

#[test]
fn a_dismissed_screen_question_records_nothing() {
    let mut setup = Setup::new();
    setup.faults.add("screen.select");
    setup.start_mode(RecordingMode::Screen, false, false);
    match setup.outcome() {
        Outcome::Failed {
            error: ApplicationError::CapabilityFailed { failure, .. },
            recoverability: None,
        } => assert_eq!(failure.error, PortError::SelectionCancelled),
        other => panic!("unexpected {other:?}"),
    }
    assert!(!setup.called("storage.begin"));
    setup.recorder.finish();
}
