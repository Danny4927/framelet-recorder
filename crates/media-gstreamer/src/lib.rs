#![forbid(unsafe_code)]
//! Media pipeline that encodes recordings with GStreamer (ADR-0031).
//!
//! Implements [`MediaPipelinePort`] for the microphone mode, as AAC in MP4 on
//! Windows and as Opus in WebM elsewhere (ADR-0030), and rejects every other
//! configuration with [`PortError::Unsupported`]. This is the only crate that
//! may name GStreamer; none of its types crosses the port.
//!
//! GStreamer runs only in a process whose environment follows a
//! [`PluginPolicy`]. The application gets there with [`prepare_process`].
//! Initializing checks the environment and returns the [`MediaRuntime`]
//! without which no pipeline can be created.
//!
//! Threading: methods are called by the application worker. `start` spawns one
//! worker thread per recording that owns the stream; GStreamer encodes and
//! writes on a thread of its own. `drain` and `abort` join the worker, and
//! dropping the adapter aborts what is still running. Stopping ends within a
//! fixed time even if the encoder is too slow (ADR-0035): ten seconds for the
//! queued audio and ten for finishing the file.

mod format;
mod pipeline;
mod plugin_policy;
mod process;
mod worker;

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;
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

pub use format::MicrophoneFormat;
pub use plugin_policy::{MediaRuntime, PluginPolicy, PolicyError};
pub use process::{PreparedProcess, ProcessStart, prepare_process};

use pipeline::{AudioPipeline, Interrupt, map_io_error};
use worker::{Command, Worker};

/// Pause/resume commands that may wait for the worker.
const COMMAND_CAPACITY: usize = 16;

enum Stage {
    Prepared(AudioStream),
    Running {
        commands: SyncSender<Command>,
        interrupt: Arc<Interrupt>,
        worker: JoinHandle<Result<AudioPipeline, PortError>>,
        paused: bool,
    },
    Drained(AudioPipeline),
    Failed(PortError),
}

struct Session {
    target: OutputTarget,
    stage: Stage,
}

/// Records one microphone to a compressed file.
pub struct GStreamerMediaPipeline {
    clock: Arc<dyn MonotonicClock>,
    /// GStreamer elements between the raw audio and the file.
    encoding: &'static str,
    next_session: u64,
    sessions: HashMap<MediaSessionId, Session>,
}

impl GStreamerMediaPipeline {
    /// Creates the pipeline. `clock` must be the instance the capture adapter
    /// stamps its blocks with.
    #[must_use]
    pub fn new(clock: Arc<dyn MonotonicClock>, runtime: MediaRuntime) -> Self {
        Self {
            clock,
            encoding: runtime.microphone_format().encoding(),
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

/// Checks and empties the candidate storage reserved. It must already exist
/// as a regular file: this adapter never creates, follows, or replaces
/// anything else.
fn check_candidate(path: &Path) -> Result<(), PortError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| map_io_error(&error))?;
    if !metadata.is_file() {
        return Err(PortError::InvalidInput(
            "output target is not a regular file".into(),
        ));
    }
    OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map(drop)
        .map_err(|error| map_io_error(&error))
}

fn join(worker: JoinHandle<Result<AudioPipeline, PortError>>) -> Result<AudioPipeline, PortError> {
    worker
        .join()
        .unwrap_or_else(|_| Err(PortError::Failed("the recording worker panicked".into())))
}

fn abort_session(session: Session) {
    if let Stage::Running {
        interrupt, worker, ..
    } = session.stage
    {
        interrupt.abort();
        // The recording is being discarded, so its result no longer matters.
        let _ = join(worker);
    }
}

impl MediaPipelinePort for GStreamerMediaPipeline {
    fn prepare(
        &mut self,
        _recording_id: RecordingId,
        configuration: &RecordingConfiguration,
        target: &OutputTarget,
    ) -> Result<PreparedMedia, PortError> {
        if configuration.mode() != RecordingMode::Microphone {
            return Err(PortError::Unsupported(
                "only microphone recordings are encoded so far".into(),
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
        check_candidate(target.as_path())?;
        let session = MediaSessionId::new(format!("gstreamer-{}", self.next_session))?;
        self.next_session = self
            .next_session
            .checked_add(1)
            .ok_or_else(|| PortError::Failed("media session identity exhausted".into()))?;
        self.sessions.insert(
            session.clone(),
            Session {
                target: target.clone(),
                stage: Stage::Prepared(stream),
            },
        );
        Ok(PreparedMedia { session, sinks })
    }

    fn start(&mut self, id: &MediaSessionId) -> Result<(), PortError> {
        let clock = Arc::clone(&self.clock);
        let encoding = self.encoding;
        let session = self.session(id)?;
        let placeholder =
            Stage::Failed(PortError::Failed("the media session did not start".into()));
        let stream = match std::mem::replace(&mut session.stage, placeholder) {
            Stage::Prepared(stream) => stream,
            other => {
                session.stage = other;
                return Err(PortError::InvalidInput(
                    "media session is already started".into(),
                ));
            }
        };
        let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
        let interrupt = Arc::new(Interrupt::default());
        let worker = Worker {
            stream,
            commands: receiver,
            interrupt: Arc::clone(&interrupt),
            origin: clock.now(),
            clock,
            encoding,
            path: session.target.as_path().to_path_buf(),
        };
        let worker = match std::thread::Builder::new()
            .name("framelet-media".into())
            .spawn(move || worker.run())
        {
            Ok(worker) => worker,
            Err(error) => {
                let error = PortError::EncoderFailed(format!(
                    "the recording worker did not start: {error}"
                ));
                // `close` reports the same cause.
                session.stage = Stage::Failed(error.clone());
                return Err(error);
            }
        };
        session.stage = Stage::Running {
            commands,
            interrupt,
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
                worker,
                commands,
                interrupt,
                ..
            } => {
                interrupt.start_drain();
                let result = join(worker);
                drop(commands);
                match result {
                    Ok(pipeline) => {
                        session.stage = Stage::Drained(pipeline);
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
            Stage::Drained(pipeline) => {
                pipeline.finish()?;
                Ok(ClosedOutput::new(session.target))
            }
            Stage::Failed(error) => Err(error),
            stage @ (Stage::Prepared(_) | Stage::Running { .. }) => {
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

impl Drop for GStreamerMediaPipeline {
    fn drop(&mut self) {
        for (_, session) in self.sessions.drain() {
            abort_session(session);
        }
    }
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod failure_tests;

#[cfg(test)]
mod load_tests;
