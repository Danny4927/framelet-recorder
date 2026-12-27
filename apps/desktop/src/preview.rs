#![forbid(unsafe_code)]
//! Camera preview worker: opens and closes the previewed camera off the UI
//! thread, because a camera may take seconds to answer.
//!
//! Only the latest wish counts. A user who clicks through the cameras gets
//! the last one, and there is no queue that could grow.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use framelet_capture_api::{PixelFormat, VideoFrame};
use framelet_core::ports::{CameraPreviewPort, PortError, PreviewViewer, SelectedSource};

/// A picture as the window shows it: packed RGB.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewPicture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Message to the window. Called on worker threads; must not block.
pub enum PreviewUpdate {
    /// No camera is previewed.
    Off,
    /// The camera is being opened.
    Starting,
    /// The camera cannot be previewed, or no longer.
    Failed(PortError),
    /// The next picture. [`Shown`] tells when the window has taken it.
    Picture(PreviewPicture, Shown),
}

/// Dropped when a picture was shown or thrown away; then the next one may be
/// sent. So at most one picture waits for a busy window.
pub struct Shown(Arc<AtomicBool>);

impl Drop for Shown {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

type Publish = Arc<dyn Fn(PreviewUpdate) + Send + Sync>;

#[derive(Default)]
struct Wish {
    source: Option<SelectedSource>,
    /// Counts the wishes, so that asking again retries a failed camera.
    number: u64,
    quit: bool,
}

#[derive(Default)]
struct Board {
    wish: Mutex<Wish>,
    changed: Condvar,
    /// The running preview ended by itself.
    broken: AtomicBool,
    /// Mirrored, as people know themselves. Never affects a recording.
    mirrored: AtomicBool,
}

impl Board {
    fn lock(&self) -> MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// UI side of the preview worker.
pub struct Preview {
    board: Arc<Board>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Preview {
    /// Starts the worker. No camera is touched before [`Self::show`].
    pub fn spawn(cameras: Box<dyn CameraPreviewPort>, publish: Publish) -> std::io::Result<Self> {
        let board = Arc::new(Board::default());
        let worker = std::thread::Builder::new()
            .name("framelet-preview".into())
            .spawn({
                let board = Arc::clone(&board);
                move || run(cameras, &board, &publish)
            })?;
        Ok(Self {
            board,
            worker: Mutex::new(Some(worker)),
        })
    }

    /// Previews `source`, or nothing. Keeps a running preview of the same
    /// camera; retries one that failed. Never blocks.
    pub fn show(&self, source: Option<SelectedSource>) {
        let mut wish = self.board.lock();
        wish.source = source;
        wish.number = wish.number.wrapping_add(1);
        self.board.changed.notify_one();
    }

    /// Mirrors the preview from the next picture on.
    pub fn set_mirrored(&self, mirrored: bool) {
        self.board.mirrored.store(mirrored, Ordering::Relaxed);
    }

    /// Releases the camera and waits for the worker. Called after the event
    /// loop ended, so blocking is allowed.
    pub fn finish(&self) {
        self.board.lock().quit = true;
        self.board.changed.notify_one();
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            // A panicked worker has already released the camera.
            let _ = worker.join();
        }
    }
}

fn run(mut cameras: Box<dyn CameraPreviewPort>, board: &Arc<Board>, publish: &Publish) {
    let mut seen = 0;
    let mut running: Option<SelectedSource> = None;
    loop {
        let wanted = {
            let mut wish = board.lock();
            while wish.number == seen && !wish.quit {
                wish = board
                    .changed
                    .wait(wish)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if wish.quit {
                break;
            }
            seen = wish.number;
            wish.source.clone()
        };
        if wanted == running && (running.is_none() || !board.broken.load(Ordering::Acquire)) {
            continue;
        }
        if running.take().is_some() {
            cameras.stop_preview();
        }
        let Some(source) = wanted else {
            publish(PreviewUpdate::Off);
            continue;
        };
        publish(PreviewUpdate::Starting);
        board.broken.store(false, Ordering::Release);
        let viewer = Viewer {
            board: Arc::clone(board),
            publish: Arc::clone(publish),
            waiting: Arc::default(),
        };
        match cameras.start_preview(&source, Arc::new(viewer)) {
            Ok(()) => running = Some(source),
            Err(error) => publish(PreviewUpdate::Failed(error)),
        }
    }
    cameras.stop_preview();
}

struct Viewer {
    board: Arc<Board>,
    publish: Publish,
    waiting: Arc<AtomicBool>,
}

impl PreviewViewer for Viewer {
    fn show(&self, frame: VideoFrame) {
        if self.waiting.swap(true, Ordering::AcqRel) {
            return;
        }
        let shown = Shown(Arc::clone(&self.waiting));
        if let Some(picture) = picture_of(&frame, self.board.mirrored.load(Ordering::Relaxed)) {
            (self.publish)(PreviewUpdate::Picture(picture, shown));
        }
    }

    fn ended(&self, reason: PortError) {
        self.board.broken.store(true, Ordering::Release);
        (self.publish)(PreviewUpdate::Failed(reason));
    }
}

/// Converts a frame for the window. `None` only for a frame whose buffer does
/// not match its description, which [`VideoFrame::new`] prevents.
fn picture_of(frame: &VideoFrame, mirrored: bool) -> Option<PreviewPicture> {
    let metadata = &frame.metadata;
    let bytes_per_pixel = usize::try_from(metadata.pixel_format.bytes_per_pixel()).ok()?;
    let width = usize::try_from(metadata.width).ok()?;
    let stride = usize::try_from(metadata.stride).ok()?;
    let height = usize::try_from(metadata.height).ok()?;
    let row_bytes = width.checked_mul(bytes_per_pixel)?;
    let mut rgb = Vec::with_capacity(width.checked_mul(height)?.checked_mul(3)?);
    let colours = |pixel: &[u8]| match (metadata.pixel_format, pixel) {
        (PixelFormat::Bgra8, [blue, green, red, ..]) => [*red, *green, *blue],
        (PixelFormat::Rgba8, [red, green, blue, ..]) => [*red, *green, *blue],
        _ => [0; 3],
    };
    for row in frame.data.chunks(stride).take(height) {
        let pixels = row.get(..row_bytes)?.chunks_exact(bytes_per_pixel);
        if mirrored {
            rgb.extend(pixels.rev().flat_map(colours));
        } else {
            rgb.extend(pixels.flat_map(colours));
        }
    }
    Some(PreviewPicture {
        width: metadata.width,
        height: metadata.height,
        rgb,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use framelet_capture_api::{SourceId, VideoFrameMetadata};

    use super::*;

    fn source(name: &str) -> SelectedSource {
        SelectedSource {
            id: SourceId::new(name).unwrap(),
            display_name: name.into(),
        }
    }

    /// Two pixels side by side, blue then red, with a padded row.
    fn frame() -> VideoFrame {
        VideoFrame::new(
            VideoFrameMetadata {
                width: 2,
                height: 1,
                stride: 12,
                pixel_format: PixelFormat::Bgra8,
                timestamp: Duration::ZERO,
                sequence: 0,
            },
            vec![255, 0, 0, 255, 0, 0, 255, 255, 9, 9, 9, 9],
        )
        .unwrap()
    }

    enum Call {
        Start(String, Arc<dyn PreviewViewer>),
        Stop,
    }

    struct FakeCameras(Sender<Call>);

    impl CameraPreviewPort for FakeCameras {
        fn start_preview(
            &mut self,
            source: &SelectedSource,
            viewer: Arc<dyn PreviewViewer>,
        ) -> Result<(), PortError> {
            let name = source.display_name.clone();
            let refused = name == "busy";
            self.0.send(Call::Start(name, viewer)).unwrap();
            if refused {
                return Err(PortError::PermissionDenied);
            }
            Ok(())
        }

        fn stop_preview(&mut self) {
            let _ = self.0.send(Call::Stop);
        }
    }

    struct Setup {
        preview: Preview,
        calls: Receiver<Call>,
        updates: Receiver<PreviewUpdate>,
    }

    impl Setup {
        fn new() -> Self {
            let (call, calls) = channel();
            let (update, updates) = channel();
            let update = Mutex::new(update);
            let preview = Preview::spawn(
                Box::new(FakeCameras(call)),
                Arc::new(move |message| {
                    let _ = update.lock().unwrap().send(message);
                }),
            )
            .unwrap();
            Self {
                preview,
                calls,
                updates,
            }
        }

        fn started(&self) -> (String, Arc<dyn PreviewViewer>) {
            match self.calls.recv_timeout(Duration::from_secs(10)).unwrap() {
                Call::Start(name, viewer) => (name, viewer),
                Call::Stop => panic!("unexpected stop"),
            }
        }

        fn stopped(&self) {
            let call = self.calls.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(matches!(call, Call::Stop));
        }

        fn update(&self) -> PreviewUpdate {
            self.updates.recv_timeout(Duration::from_secs(10)).unwrap()
        }
    }

    #[test]
    fn mirroring_swaps_left_and_right_and_padding_is_dropped() {
        let plain = picture_of(&frame(), false).unwrap();
        assert_eq!((plain.width, plain.height), (2, 1));
        assert_eq!(plain.rgb, [0, 0, 255, 255, 0, 0]);
        assert_eq!(
            picture_of(&frame(), true).unwrap().rgb,
            [255, 0, 0, 0, 0, 255]
        );
    }

    #[test]
    fn the_wanted_camera_is_opened_and_released() {
        let setup = Setup::new();
        setup.preview.show(Some(source("a")));
        assert_eq!(setup.started().0, "a");
        assert!(matches!(setup.update(), PreviewUpdate::Starting));
        // The same wish again changes nothing; another camera replaces it.
        setup.preview.show(Some(source("a")));
        setup.preview.show(Some(source("b")));
        setup.stopped();
        assert_eq!(setup.started().0, "b");
        assert!(matches!(setup.update(), PreviewUpdate::Starting));
        setup.preview.show(None);
        setup.stopped();
        assert!(matches!(setup.update(), PreviewUpdate::Off));
        setup.preview.finish();
        setup.stopped();
    }

    #[test]
    fn a_busy_window_gets_one_picture_at_a_time() {
        let setup = Setup::new();
        setup.preview.show(Some(source("a")));
        let (_, viewer) = setup.started();
        assert!(matches!(setup.update(), PreviewUpdate::Starting));
        viewer.show(frame());
        viewer.show(frame());
        let first = setup.update();
        assert!(matches!(first, PreviewUpdate::Picture(..)));
        assert!(setup.updates.try_recv().is_err());
        drop(first);
        viewer.show(frame());
        assert!(matches!(setup.update(), PreviewUpdate::Picture(..)));
        setup.preview.finish();
    }

    #[test]
    fn a_failed_camera_is_reported_and_retried_on_request() {
        let setup = Setup::new();
        setup.preview.show(Some(source("busy")));
        setup.started();
        assert!(matches!(setup.update(), PreviewUpdate::Starting));
        assert!(matches!(
            setup.update(),
            PreviewUpdate::Failed(PortError::PermissionDenied)
        ));
        setup.preview.show(Some(source("a")));
        let (_, viewer) = setup.started();
        viewer.ended(PortError::SourceUnavailable);
        setup.preview.show(Some(source("a")));
        setup.stopped();
        assert_eq!(setup.started().0, "a");
        setup.preview.finish();
    }
}
