#![forbid(unsafe_code)]
//! Moves pictures from open sources to whoever watches them.
//!
//! Every open source has one thread. Several takers may share a source: the
//! camera preview goes on while the same camera is recorded, because most
//! cameras can be opened only once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use framelet_capture_api::{SourceDescriptor, SourceId, VideoFrame};
use framelet_core::data_plane::VideoSink;
use framelet_core::ports::{CaptureSessionId, PortError, PreviewViewer, SelectedSource};

use crate::frame::preview_of;

/// Upper bound for reacting to a stop.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What a source did since the last look.
#[derive(Debug)]
pub enum Picture {
    Frame(VideoFrame),
    /// Nothing new in the given time.
    Nothing,
    /// The source is gone or failed; it delivers nothing more.
    Lost(PortError),
}

/// An open source. Dropping it releases the device.
pub trait PictureSource: Send {
    /// Waits up to `timeout` for the next picture.
    fn next(&mut self, timeout: Duration) -> Picture;
}

/// Access to one kind of source. Implemented with GStreamer and by a scripted
/// test double.
pub trait Backend: Send {
    /// Lists the sources without opening one.
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError>;
    /// Lets the system ask the user, where it does.
    fn select(&mut self, source: &SelectedSource) -> Result<SelectedSource, PortError> {
        Ok(source.clone())
    }
    /// Opens a listed source; returns when pictures arrive.
    fn open(&mut self, source: &SourceId) -> Result<Box<dyn PictureSource>, PortError>;
}

/// Who gets the pictures of a source.
pub enum Taker {
    Recording(VideoSink),
    Preview(Arc<dyn PreviewViewer>),
}

impl Taker {
    fn take(&mut self, frame: &VideoFrame) {
        match self {
            // The sink counts what it drops, and nobody reads it any more
            // when it is closed: the session is about to be stopped.
            Self::Recording(sink) => {
                let _ = sink.try_send(frame.clone());
            }
            Self::Preview(viewer) => {
                if let Some(small) = preview_of(frame) {
                    viewer.show(small);
                }
            }
        }
    }

    fn lose(self, reason: &PortError) {
        match self {
            Self::Recording(sink) => sink.report_source_lost(),
            Self::Preview(viewer) => viewer.ended(reason.clone()),
        }
    }
}

#[derive(Default)]
struct Takers {
    entries: Vec<(CaptureSessionId, Taker)>,
    /// The source is lost; its thread takes nobody on any more.
    lost: bool,
}

fn lock(takers: &Mutex<Takers>) -> MutexGuard<'_, Takers> {
    takers.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Feed {
    source: SourceId,
    takers: Arc<Mutex<Takers>>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

fn run(mut source: Box<dyn PictureSource>, takers: &Mutex<Takers>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        match source.next(POLL_INTERVAL) {
            Picture::Frame(frame) => {
                for (_, taker) in &mut lock(takers).entries {
                    taker.take(&frame);
                }
            }
            Picture::Nothing => {}
            Picture::Lost(reason) => {
                let mut takers = lock(takers);
                takers.lost = true;
                for (_, taker) in takers.entries.drain(..) {
                    taker.lose(&reason);
                }
                return;
            }
        }
    }
}

impl Feed {
    fn start(
        source: SourceId,
        pictures: Box<dyn PictureSource>,
        session: CaptureSessionId,
        taker: Taker,
    ) -> Result<Self, PortError> {
        let takers = Arc::new(Mutex::new(Takers {
            entries: vec![(session, taker)],
            lost: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (takers, stop) = (Arc::clone(&takers), Arc::clone(&stop));
            std::thread::Builder::new()
                .name("framelet-pictures".into())
                .spawn(move || run(pictures, &takers, &stop))
                .map_err(|error| {
                    PortError::CaptureFailed(format!("the capture worker did not start: {error}"))
                })?
        };
        Ok(Self {
            source,
            takers,
            stop,
            worker,
        })
    }

    fn end(self) -> Result<(), PortError> {
        self.stop.store(true, Ordering::Release);
        self.worker
            .join()
            .map_err(|_| PortError::Failed("the capture worker panicked".into()))
    }
}

/// All open sources of one kind.
pub struct Feeds {
    backend: Box<dyn Backend>,
    name: &'static str,
    next_session: u64,
    feeds: Vec<Feed>,
}

impl Feeds {
    pub fn new(name: &'static str, backend: Box<dyn Backend>) -> Self {
        Self {
            backend,
            name,
            next_session: 1,
            feeds: Vec::new(),
        }
    }

    pub fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        self.backend.list()
    }

    pub fn select(&mut self, source: &SelectedSource) -> Result<SelectedSource, PortError> {
        self.backend.select(source)
    }

    /// Gives `taker` the pictures of `source` and opens it if necessary.
    /// On an error the taker is dropped and nothing stays open.
    pub fn attach(
        &mut self,
        source: &SourceId,
        taker: Taker,
    ) -> Result<CaptureSessionId, PortError> {
        let session = CaptureSessionId::new(format!("{}-{}", self.name, self.next_session))?;
        self.next_session = self
            .next_session
            .checked_add(1)
            .ok_or_else(|| PortError::Failed("capture session identity exhausted".into()))?;
        if let Some(position) = self.feeds.iter().position(|feed| feed.source == *source) {
            let mut takers = lock(&self.feeds[position].takers);
            if !takers.lost {
                takers.entries.push((session.clone(), taker));
                return Ok(session);
            }
            drop(takers);
            // Its loss was reported; try to open the source again.
            let _ = self.feeds.remove(position).end();
        }
        let pictures = self.backend.open(source)?;
        self.feeds.push(Feed::start(
            source.clone(),
            pictures,
            session.clone(),
            taker,
        )?);
        Ok(session)
    }

    /// Ends one session and closes its source if nobody else uses it. The
    /// taker gets nothing after this returned.
    pub fn detach(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        for position in 0..self.feeds.len() {
            let mut takers = lock(&self.feeds[position].takers);
            let before = takers.entries.len();
            takers.entries.retain(|(id, _)| id != session);
            let unused = takers.entries.is_empty() && (takers.lost || before > 0);
            let found = takers.entries.len() < before;
            drop(takers);
            if unused {
                let ended = self.feeds.remove(position).end();
                if found {
                    return ended;
                }
                // A lost source of an earlier session: only cleaned up.
                return self.detach(session);
            }
            if found {
                return Ok(());
            }
        }
        Ok(())
    }
}

impl Drop for Feeds {
    fn drop(&mut self) {
        for feed in self.feeds.drain(..) {
            // Nobody is left to report a worker panic to.
            let _ = feed.end();
        }
    }
}
