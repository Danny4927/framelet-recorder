#![forbid(unsafe_code)]
//! Microphone capture adapter (ADR-0028).
//!
//! Data path: device callback → preallocated ring → capture worker →
//! core-owned [`AudioSink`]. The callback only copies samples and sets flags
//! ([`tap`]); allocation, validation, and the sink's lock happen on the
//! worker. Nothing is lost silently: ring overflow, device overruns, stalls,
//! and unusable samples are all reported to the sink as lost frames.
//!
//! The device library is hidden behind a private seam ([`InputBackend`]), so
//! the port contract is tested without hardware.

mod cpal_backend;
mod ring;
mod tap;
mod worker;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use framelet_capture_api::{SourceDescriptor, SourceId};
use framelet_core::data_plane::AudioSink;
use framelet_core::ports::{
    CaptureSessionId, MicrophoneCapturePort, MonotonicClock, PortError, SelectedSource,
};

use crate::cpal_backend::CpalBackend;
use crate::tap::{AudioTap, StreamStatus};
use crate::worker::Worker;

/// Audio the ring can hold while the worker is not scheduled.
const RING_SECONDS: u32 = 2;

/// Layout negotiated with a device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct InputFormat {
    sample_rate: u32,
    channels: u16,
}

/// Access to input devices. Implemented by CPAL and by a scripted test double.
trait InputBackend: Send {
    /// Lists microphones, never outputs or loopbacks.
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError>;
    /// Opens and starts `source`. Calls `connect` once with the negotiated
    /// format to obtain what the callbacks need. Dropping the returned value
    /// stops the device and guarantees that no callback runs afterwards.
    fn open(
        &mut self,
        source: &SourceId,
        connect: &mut dyn FnMut(InputFormat) -> Result<(AudioTap, Arc<StreamStatus>), PortError>,
    ) -> Result<Box<dyn Send>, PortError>;
}

struct Session {
    stream: Box<dyn Send>,
    status: Arc<StreamStatus>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

/// Captures one microphone per session.
pub struct MicrophoneCapture {
    backend: Box<dyn InputBackend>,
    clock: Arc<dyn MonotonicClock>,
    next_session: u64,
    sessions: HashMap<CaptureSessionId, Session>,
}

impl MicrophoneCapture {
    /// Creates the adapter. `clock` must be the instance the media pipeline
    /// uses. No device is touched before a port method is called.
    #[must_use]
    pub fn new(clock: Arc<dyn MonotonicClock>) -> Self {
        Self::with_backend(clock, Box::new(CpalBackend))
    }

    fn with_backend(clock: Arc<dyn MonotonicClock>, backend: Box<dyn InputBackend>) -> Self {
        Self {
            backend,
            clock,
            next_session: 1,
            sessions: HashMap::new(),
        }
    }
}

/// Stops the device first, so the worker's final drain sees everything.
fn stop_session(session: Session) -> Result<(), PortError> {
    let Session {
        stream,
        status,
        stop,
        worker,
    } = session;
    status.begin_closing();
    drop(stream);
    stop.store(true, Ordering::Release);
    worker.thread().unpark();
    worker
        .join()
        .map_err(|_| PortError::Failed("the capture worker panicked".into()))
}

impl MicrophoneCapturePort for MicrophoneCapture {
    fn list_sources(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        self.backend.list()
    }

    fn start(
        &mut self,
        source: &SelectedSource,
        sink: AudioSink,
    ) -> Result<CaptureSessionId, PortError> {
        let id = CaptureSessionId::new(format!("microphone-{}", self.next_session))?;
        let next_session = self
            .next_session
            .checked_add(1)
            .ok_or_else(|| PortError::Failed("capture session identity exhausted".into()))?;

        let mut connected = None;
        let clock = &self.clock;
        let stream = self.backend.open(&source.id, &mut |format| {
            let words = format
                .sample_rate
                .checked_mul(u32::from(format.channels))
                .and_then(|samples| samples.checked_mul(RING_SECONDS));
            let (producer, consumer) = words
                .and_then(ring::ring)
                .ok_or_else(|| PortError::Unsupported("microphone layout".into()))?;
            let status = Arc::new(StreamStatus::default());
            connected = Some((consumer, Arc::clone(&status), format));
            Ok((
                AudioTap::new(producer, Arc::clone(clock), format.channels),
                status,
            ))
        })?;
        let (consumer, status, format) = connected
            .ok_or_else(|| PortError::Failed("the device was opened without a format".into()))?;

        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            consumer,
            sink,
            status: Arc::clone(&status),
            stop: Arc::clone(&stop),
            clock: Arc::clone(&self.clock),
            format,
        };
        let worker = std::thread::Builder::new()
            .name("framelet-microphone".into())
            .spawn(move || worker.run())
            .map_err(|error| {
                PortError::CaptureFailed(format!("the capture worker did not start: {error}"))
            })?;
        self.next_session = next_session;
        self.sessions.insert(
            id.clone(),
            Session {
                stream,
                status,
                stop,
                worker,
            },
        );
        Ok(id)
    }

    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        self.sessions.remove(session).map_or(Ok(()), stop_session)
    }
}

impl Drop for MicrophoneCapture {
    fn drop(&mut self) {
        for (_, session) in self.sessions.drain() {
            // Nobody is left to report a worker panic to.
            let _ = stop_session(session);
        }
    }
}

#[cfg(test)]
mod tests;
