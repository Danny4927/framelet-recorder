#![forbid(unsafe_code)]
//! Interim WAV media pipeline for microphone recordings (ADR-0027).
//!
//! Implements [`MediaPipelinePort`] for the microphone mode only and rejects
//! every other configuration with [`PortError::Unsupported`]. It exists so the
//! recording flow can be used and verified end to end before the compressed
//! media backend (roadmap Phase D) is decided; it needs no codec, no native
//! library, and no third-party crate.
//!
//! Threading: methods are called by the application worker. `start` spawns one
//! worker thread per recording that owns the stream and the file. `drain` and
//! `abort` join it; dropping the adapter aborts what is still running.

mod wav;
mod worker;

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;

use framelet_core::data_plane::{
    AudioStream, MAX_AUDIO_QUEUE_CAPACITY, StreamCapacities, media_inputs,
};
use framelet_core::ports::{
    ClosedOutput, MediaPipelinePort, MediaSessionId, MonotonicClock, OutputTarget, PortError,
    PreparedMedia,
};
use framelet_core::{RecordingConfiguration, RecordingId, RecordingMode};

use wav::MediaOutput;
use worker::{Command, Drained, Worker, map_io_error};

/// File extension of the recordings this pipeline writes.
pub const FILE_EXTENSION: &str = "wav";

/// Pause/resume commands that may wait for the worker.
const COMMAND_CAPACITY: usize = 16;

/// Opens the reserved candidate for writing; replaced by failure tests.
type OpenOutput = Box<dyn Fn(&Path) -> io::Result<Box<dyn MediaOutput>> + Send>;

enum Stage {
    Prepared {
        stream: AudioStream,
        output: Box<dyn MediaOutput>,
    },
    Running {
        commands: SyncSender<Command>,
        abort: Arc<AtomicBool>,
        worker: JoinHandle<Result<Drained, PortError>>,
        paused: bool,
    },
    Drained(Drained),
    Failed(PortError),
}

struct Session {
    target: OutputTarget,
    stage: Stage,
}

/// Records one microphone to a WAV file.
pub struct WavMediaPipeline {
    clock: Arc<dyn MonotonicClock>,
    open: OpenOutput,
    next_session: u64,
    sessions: HashMap<MediaSessionId, Session>,
}

impl WavMediaPipeline {
    /// Creates the pipeline. `clock` must be the instance the capture adapter
    /// stamps its blocks with.
    #[must_use]
    pub fn new(clock: Arc<dyn MonotonicClock>) -> Self {
        Self::with_output(clock, Box::new(open_candidate))
    }

    fn with_output(clock: Arc<dyn MonotonicClock>, open: OpenOutput) -> Self {
        Self {
            clock,
            open,
            next_session: 1,
            sessions: HashMap::new(),
        }
    }

    fn session(&mut self, id: &MediaSessionId) -> Result<&mut Session, PortError> {
        self.sessions
            .get_mut(id)
            .ok_or_else(|| PortError::InvalidInput("unknown media session".into()))
    }

    fn set_paused(&mut self, id: &MediaSessionId, pause: bool) -> Result<(), PortError> {
        let now = self.clock.now();
        let Stage::Running {
            commands, paused, ..
        } = &mut self.session(id)?.stage
        else {
            return Err(PortError::InvalidInput(
                "media session is not running".into(),
            ));
        };
        if *paused == pause {
            return Err(PortError::InvalidInput(
                "media session is already in the requested pause state".into(),
            ));
        }
        let command = if pause {
            Command::Pause(now)
        } else {
            Command::Resume(now)
        };
        // A disconnected worker failed; `drain` reports why.
        commands.send(command).map_err(|_| {
            PortError::EncoderFailed("the recording worker is no longer running".into())
        })?;
        *paused = pause;
        Ok(())
    }
}

/// Opens the candidate storage reserved. It must already exist as a regular
/// file: this adapter never creates, follows, or replaces anything else.
fn open_candidate(path: &Path) -> io::Result<Box<dyn MediaOutput>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "output target is not a regular file",
        ));
    }
    let file = OpenOptions::new().write(true).truncate(true).open(path)?;
    Ok(Box::new(file))
}

fn join(worker: JoinHandle<Result<Drained, PortError>>) -> Result<Drained, PortError> {
    worker
        .join()
        .unwrap_or_else(|_| Err(PortError::Failed("the recording worker panicked".into())))
}

fn abort_session(session: Session) {
    if let Stage::Running { abort, worker, .. } = session.stage {
        abort.store(true, Ordering::Release);
        // The recording is being discarded, so its result no longer matters.
        let _ = join(worker);
    }
}

impl MediaPipelinePort for WavMediaPipeline {
    fn prepare(
        &mut self,
        _recording_id: RecordingId,
        configuration: &RecordingConfiguration,
        target: &OutputTarget,
    ) -> Result<PreparedMedia, PortError> {
        if configuration.mode() != RecordingMode::Microphone {
            return Err(PortError::Unsupported(
                "the WAV pipeline records only a microphone".into(),
            ));
        }
        let (sinks, streams) = media_inputs(
            configuration,
            StreamCapacities {
                video: 1,
                audio: MAX_AUDIO_QUEUE_CAPACITY,
            },
        )?;
        let stream = streams
            .microphone
            .ok_or_else(|| PortError::InvalidInput("microphone stream is missing".into()))?;
        let output = (self.open)(target.as_path()).map_err(|error| map_io_error(&error))?;
        let session = MediaSessionId::new(format!("wav-{}", self.next_session))?;
        self.next_session = self
            .next_session
            .checked_add(1)
            .ok_or_else(|| PortError::Failed("media session identity exhausted".into()))?;
        self.sessions.insert(
            session.clone(),
            Session {
                target: target.clone(),
                stage: Stage::Prepared { stream, output },
            },
        );
        Ok(PreparedMedia { session, sinks })
    }

    fn start(&mut self, id: &MediaSessionId) -> Result<(), PortError> {
        let clock = Arc::clone(&self.clock);
        let session = self.session(id)?;
        let placeholder =
            Stage::Failed(PortError::Failed("the media session did not start".into()));
        let (stream, output) = match std::mem::replace(&mut session.stage, placeholder) {
            Stage::Prepared { stream, output } => (stream, output),
            other => {
                session.stage = other;
                return Err(PortError::InvalidInput(
                    "media session is already started".into(),
                ));
            }
        };
        let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
        let abort = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            stream,
            commands: receiver,
            abort: Arc::clone(&abort),
            origin: clock.now(),
            clock,
            output,
        };
        let worker = std::thread::Builder::new()
            .name("framelet-wav".into())
            .spawn(move || worker.run())
            .map_err(|error| {
                PortError::EncoderFailed(format!("the recording worker did not start: {error}"))
            })?;
        session.stage = Stage::Running {
            commands,
            abort,
            worker,
            paused: false,
        };
        Ok(())
    }

    fn pause(&mut self, session: &MediaSessionId) -> Result<(), PortError> {
        self.set_paused(session, true)
    }

    fn resume(&mut self, session: &MediaSessionId) -> Result<(), PortError> {
        self.set_paused(session, false)
    }

    fn drain(&mut self, id: &MediaSessionId) -> Result<(), PortError> {
        let session = self.session(id)?;
        let placeholder = Stage::Failed(PortError::Failed("the media session is draining".into()));
        match std::mem::replace(&mut session.stage, placeholder) {
            // `commands` stays alive until the worker has applied them all.
            Stage::Running {
                worker, commands, ..
            } => {
                let result = join(worker);
                drop(commands);
                match result {
                    Ok(writer) => {
                        session.stage = Stage::Drained(writer);
                        Ok(())
                    }
                    Err(error) => {
                        session.stage = Stage::Failed(error.clone());
                        Err(error)
                    }
                }
            }
            other => {
                session.stage = other;
                Err(PortError::InvalidInput(
                    "media session is not running".into(),
                ))
            }
        }
    }

    fn close(&mut self, id: &MediaSessionId) -> Result<ClosedOutput, PortError> {
        let Some(session) = self.sessions.remove(id) else {
            return Err(PortError::InvalidInput("unknown media session".into()));
        };
        match session.stage {
            Stage::Drained(writer) => {
                writer.finalize().map_err(|error| map_io_error(&error))?;
                Ok(ClosedOutput::new(session.target))
            }
            Stage::Failed(error) => Err(error),
            stage @ (Stage::Prepared { .. } | Stage::Running { .. }) => {
                abort_session(Session { stage, ..session });
                Err(PortError::InvalidInput(
                    "media session was not drained".into(),
                ))
            }
        }
    }

    fn abort(&mut self, id: &MediaSessionId) -> Result<(), PortError> {
        if let Some(session) = self.sessions.remove(id) {
            abort_session(session);
        }
        Ok(())
    }
}

impl Drop for WavMediaPipeline {
    fn drop(&mut self) {
        for (_, session) in self.sessions.drain() {
            abort_session(session);
        }
    }
}
