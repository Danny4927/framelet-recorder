#![forbid(unsafe_code)]
//! Contract and sharing tests with scripted sources; no device is opened.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use framelet_capture_api::{SourceDescriptor, SourceId, SourceKind, VideoFrame};
use framelet_core::contract::capture::{self, CAMERA_SURFACE, CaptureSubject, SCREEN_SURFACE};
use framelet_core::contract::fakes::synthetic_frame;
use framelet_core::data_plane::{Received, StreamEnd, StreamMonitor, VideoSink, video_channel};
use framelet_core::ports::{
    CameraCapturePort, CameraPreviewPort, CaptureSessionId, PortError, PreviewViewer,
    ScreenCapturePort, SelectedSource,
};

use crate::feed::{Backend, Picture, PictureSource};
use crate::{Cameras, ScreenCapture};

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The far end of every source that was opened, by name.
#[derive(Clone, Default)]
struct Script {
    opened: Arc<Mutex<HashMap<String, Sender<Picture>>>>,
    openings: Arc<Mutex<usize>>,
}

impl Script {
    /// `false` when the source is closed.
    fn send(&self, source: &str, picture: Picture) -> bool {
        let opened = self.opened.lock().unwrap();
        opened
            .get(source)
            .is_some_and(|sender| sender.send(picture).is_ok())
    }

    fn openings(&self) -> usize {
        *self.openings.lock().unwrap()
    }

    fn is_open(&self, source: &str) -> bool {
        self.send(source, Picture::Nothing)
    }
}

struct Scripted(Receiver<Picture>);

impl PictureSource for Scripted {
    fn next(&mut self, timeout: Duration) -> Picture {
        match self.0.recv_timeout(timeout) {
            Ok(picture) => picture,
            Err(RecvTimeoutError::Timeout) => Picture::Nothing,
            Err(RecvTimeoutError::Disconnected) => panic!("the script went away"),
        }
    }
}

struct ScriptedBackend {
    script: Script,
    kind: SourceKind,
}

impl Backend for ScriptedBackend {
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        Ok(vec![SourceDescriptor {
            id: source("a").id,
            name: "A".into(),
            kind: self.kind,
        }])
    }

    fn select(&mut self, source: &SelectedSource) -> Result<SelectedSource, PortError> {
        if source.id.as_str() == "dismissed" {
            return Err(PortError::SelectionCancelled);
        }
        Ok(source.clone())
    }

    fn open(&mut self, source: &SourceId) -> Result<Box<dyn PictureSource>, PortError> {
        if source.as_str() == "missing" {
            return Err(PortError::SourceUnavailable);
        }
        let (sender, receiver) = channel();
        *self.script.openings.lock().unwrap() += 1;
        self.script
            .opened
            .lock()
            .unwrap()
            .insert(source.as_str().into(), sender);
        Ok(Box::new(Scripted(receiver)))
    }
}

fn source(id: &str) -> SelectedSource {
    SelectedSource {
        id: SourceId::new(id).unwrap(),
        display_name: id.into(),
    }
}

fn backend(kind: SourceKind) -> (Script, Box<dyn Backend>) {
    let script = Script::default();
    let backend = ScriptedBackend {
        script: script.clone(),
        kind,
    };
    (script, Box::new(backend))
}

trait VideoPort {
    fn begin(&mut self, source: &SelectedSource, sink: VideoSink) -> Started;
    fn end(&mut self, session: &CaptureSessionId) -> Result<(), PortError>;
}
type Started = Result<CaptureSessionId, PortError>;

impl VideoPort for ScreenCapture {
    fn begin(&mut self, source: &SelectedSource, sink: VideoSink) -> Started {
        ScreenCapturePort::start(self, source, sink)
    }
    fn end(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        ScreenCapturePort::stop(self, session)
    }
}

impl VideoPort for Cameras {
    fn begin(&mut self, source: &SelectedSource, sink: VideoSink) -> Started {
        CameraCapturePort::start(self, source, sink)
    }
    fn end(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        CameraCapturePort::stop(self, session)
    }
}

struct Subject<P> {
    script: Script,
    port: P,
    monitor: Option<StreamMonitor>,
}

impl<P: VideoPort> CaptureSubject for Subject<P> {
    type Sink = VideoSink;

    fn source(&mut self) -> SelectedSource {
        source("a")
    }
    fn missing_source(&mut self) -> SelectedSource {
        source("missing")
    }
    fn start(&mut self, source: &SelectedSource, sink: VideoSink) -> Started {
        self.monitor = Some(sink.monitor());
        self.port.begin(source, sink)
    }
    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        self.port.end(session)
    }
    fn produce(&mut self, _session: &CaptureSessionId, count: usize) {
        let monitor = self.monitor.clone().unwrap();
        for sequence in 0..count {
            let before = monitor.stats().accepted;
            let frame = synthetic_frame(sequence as u64);
            // After stop the source is closed and nothing can be delivered.
            if self.script.send("a", Picture::Frame(frame)) {
                wait_until("the picture", || monitor.stats().accepted > before);
            }
        }
    }
    fn lose_source(&mut self, _session: &CaptureSessionId) {
        let lost = Picture::Lost(PortError::SourceUnavailable);
        assert!(self.script.send("a", lost));
        let monitor = self.monitor.clone().unwrap();
        wait_until("the loss", || monitor.stats().end.is_some());
    }
}

fn screen() -> Subject<ScreenCapture> {
    let (script, backend) = backend(SourceKind::Screen);
    Subject {
        script,
        port: ScreenCapture::with_backend(backend),
        monitor: None,
    }
}

fn camera() -> Subject<Cameras> {
    let (script, backend) = backend(SourceKind::Camera);
    Subject {
        script,
        port: Cameras::with_backend(backend),
        monitor: None,
    }
}

#[test]
fn screen_adapter_fulfils_the_capture_contract() {
    capture::run_all(screen);
    SCREEN_SURFACE.exercise(&mut screen().port, video_channel(4).unwrap().0);
}

#[test]
fn camera_adapter_fulfils_the_capture_contract() {
    capture::run_all(camera);
    CAMERA_SURFACE.exercise(&mut camera().port, video_channel(4).unwrap().0);
}

#[test]
fn a_dismissed_question_is_reported_and_opens_nothing() {
    let mut subject = screen();
    assert_eq!(
        subject.port.select(&source("dismissed")),
        Err(PortError::SelectionCancelled)
    );
    assert_eq!(subject.port.select(&source("a")), Ok(source("a")));
    assert_eq!(subject.script.openings(), 0);
}

#[derive(Default)]
struct Viewer {
    shown: Mutex<Vec<VideoFrame>>,
    ended: Mutex<Vec<PortError>>,
}

impl Viewer {
    fn count(&self) -> usize {
        self.shown.lock().unwrap().len()
    }
}

impl PreviewViewer for Viewer {
    fn show(&self, frame: VideoFrame) {
        self.shown.lock().unwrap().push(frame);
    }
    fn ended(&self, reason: PortError) {
        self.ended.lock().unwrap().push(reason);
    }
}

#[test]
fn preview_and_recording_share_one_camera() {
    let Subject {
        script, mut port, ..
    } = camera();
    let viewer = Arc::new(Viewer::default());
    port.start_preview(&source("a"), viewer.clone()).unwrap();
    script.send("a", Picture::Frame(synthetic_frame(1)));
    wait_until("the preview", || viewer.count() == 1);

    let (sink, mut stream) = video_channel(4).unwrap();
    let session = port.clone().begin(&source("a"), sink).unwrap();
    script.send("a", Picture::Frame(synthetic_frame(2)));
    wait_until("both", || {
        viewer.count() == 2 && stream.stats().accepted == 1
    });
    assert_eq!(script.openings(), 1, "the camera is opened only once");

    // Ending the preview leaves the recording alone, and the other way round.
    port.stop_preview();
    port.stop_preview();
    script.send("a", Picture::Frame(synthetic_frame(3)));
    wait_until("the recording", || stream.stats().accepted == 2);
    assert_eq!(viewer.count(), 2);
    port.start_preview(&source("a"), viewer.clone()).unwrap();
    port.end(&session).unwrap();
    script.send("a", Picture::Frame(synthetic_frame(4)));
    wait_until("the preview", || viewer.count() == 3);
    assert!(matches!(stream.try_recv(), Received::Item(_)));
    assert!(matches!(stream.try_recv(), Received::Item(_)));
    assert_eq!(stream.try_recv(), Received::Ended(StreamEnd::Stopped));

    assert!(script.is_open("a"));
    port.stop_preview();
    assert!(!script.is_open("a"), "the unused camera is released");
    assert_eq!(script.openings(), 1);
    assert!(viewer.ended.lock().unwrap().is_empty());
}

#[test]
fn a_lost_camera_tells_everyone_and_can_be_opened_again() {
    let Subject {
        script, mut port, ..
    } = camera();
    let viewer = Arc::new(Viewer::default());
    let (sink, mut stream) = video_channel(4).unwrap();
    let session = port.begin(&source("a"), sink).unwrap();
    port.start_preview(&source("a"), viewer.clone()).unwrap();
    script.send("a", Picture::Lost(PortError::SourceUnavailable));
    wait_until("the loss", || !viewer.ended.lock().unwrap().is_empty());
    assert_eq!(stream.try_recv(), Received::Ended(StreamEnd::SourceLost));
    assert_eq!(
        *viewer.ended.lock().unwrap(),
        [PortError::SourceUnavailable]
    );

    port.start_preview(&source("a"), viewer.clone()).unwrap();
    assert_eq!(script.openings(), 2);
    script.send("a", Picture::Frame(synthetic_frame(1)));
    wait_until("the preview", || viewer.count() == 1);
    assert_eq!(port.end(&session), Ok(()));
    // Changing the camera closes the old one.
    port.start_preview(&source("b"), viewer.clone()).unwrap();
    assert!(!script.is_open("a"));
    assert!(script.is_open("b"));
    drop(port);
    assert!(!script.is_open("b"));
}

#[test]
fn a_failed_preview_shows_nothing_and_leaves_nothing_open() {
    let Subject {
        script, mut port, ..
    } = camera();
    let viewer = Arc::new(Viewer::default());
    port.start_preview(&source("a"), viewer.clone()).unwrap();
    assert_eq!(
        port.start_preview(&source("missing"), viewer.clone()),
        Err(PortError::SourceUnavailable)
    );
    assert!(!script.is_open("a"));
    assert_eq!(viewer.count(), 0);
}
