#![forbid(unsafe_code)]
//! Recording worker: the inbound adapter that drives the core's recording use
//! cases off the UI thread.
//!
//! The UI sends [`RecorderCommand`]s through a bounded channel and receives
//! complete [`RecorderStatus`] snapshots. One worker owns the application
//! service, so commands never overlap. While a recording is active the worker
//! wakes regularly to advance the countdown, observe source loss, and refresh
//! the elapsed time. Concrete adapters are created by the injected
//! [`RecordingBackend`]; this module names none.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use framelet_capture_api::SourceDescriptor;
use framelet_core::countdown::{Countdown, CountdownTick};
use framelet_core::ports::{
    MonotonicClock, PortError, RecordingEvent, RecordingEventPublisher, SelectedSource,
};
use framelet_core::settings::OutputDirectory;
use framelet_core::{
    ApplicationError, AudioLoss, PrepareRecording, RecordingApplication, RecordingConfiguration,
    RecordingId, RecordingMode, RecordingPorts, RecordingSources, RecordingState,
    RecordingUseCases, Recoverability,
};

/// Commands that may wait for the worker; the UI disables controls while one
/// is being processed, so this is never reached in normal use.
const COMMAND_CAPACITY: usize = 16;
/// Wake-up interval while a countdown or recording is active.
const TICK: Duration = Duration::from_millis(100);

/// File format of the recordings on this computer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingFormat {
    /// Name to show, for example `M4A`.
    pub name: &'static str,
    /// The encoder that normally belongs to this system is missing.
    pub is_fallback: bool,
}

/// Why nothing can be encoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaProblem {
    /// The media components are missing or incomplete.
    NotInstalled,
    /// The media components did not start under the safety rules.
    Refused,
}

/// Creates the adapters of one recording. Implemented by the composition root.
pub trait RecordingBackend: Send {
    /// Starts the encoders, once and before the first recording; may take
    /// seconds.
    fn prepare_media(&mut self) -> Result<RecordingFormat, MediaProblem>;
    /// Lists the microphones of this computer.
    fn microphones(&mut self) -> Result<Vec<SourceDescriptor>, PortError>;
    /// Builds the outbound ports for a recording into `directory`.
    fn ports(
        &mut self,
        directory: &OutputDirectory,
        events: Box<dyn RecordingEventPublisher>,
    ) -> Result<RecordingPorts, PortError>;
    /// Returns an identity for a recording that starts now.
    fn next_id(&mut self) -> RecordingId;
}

/// User intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecorderCommand {
    /// Enumerate microphones again.
    RefreshMicrophones,
    /// Record a microphone into a directory.
    Start {
        source: SelectedSource,
        directory: OutputDirectory,
        countdown: bool,
    },
    Pause,
    Resume,
    /// Finish and keep the recording; during the countdown, start nothing.
    Stop,
    /// Throw the active recording away. The UI has asked for confirmation.
    Discard,
    /// Finish an active recording, then end the worker.
    Shutdown,
}

/// What the recorder is doing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    /// Opening devices and files.
    Preparing,
    Countdown {
        seconds_left: u64,
    },
    Recording,
    Paused,
    /// Draining, finalizing, and publishing.
    Finishing,
}

/// Result of the most recent recording or command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Published at this location; audio may be missing.
    Saved {
        location: String,
        loss: Option<AudioLoss>,
    },
    /// Thrown away on request; the failure lists what could not be removed.
    Discarded(Option<ApplicationError>),
    /// The countdown was stopped; nothing was recorded.
    NotStarted,
    /// Nothing was published. `recoverability` tells what is left in the
    /// output directory; `None` when it failed before anything was recorded.
    Failed {
        error: ApplicationError,
        recoverability: Option<Recoverability>,
    },
    /// A pause or resume failed, but the recording continues.
    CommandFailed(ApplicationError),
}

/// Complete state shown by the UI.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RecorderStatus {
    pub phase: Phase,
    /// Recorded time without pauses.
    pub elapsed: Duration,
    /// Outcome of the last recording; cleared when a new one starts.
    pub outcome: Option<Outcome>,
}

/// Message from the worker to the UI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecorderUpdate {
    Microphones(Result<Vec<SourceDescriptor>, PortError>),
    /// Recording is possible in this format, or not at all.
    Media(Result<RecordingFormat, MediaProblem>),
    Status(RecorderStatus),
    /// The worker ended after [`RecorderCommand::Shutdown`]; `clean` is false
    /// when finishing the active recording failed.
    ShutDown {
        clean: bool,
    },
}

/// UI side of the worker.
pub struct Recorder {
    commands: SyncSender<RecorderCommand>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Recorder {
    /// Starts the worker. `publish` is called on it and must not block.
    pub fn spawn(
        backend: Box<dyn RecordingBackend>,
        clock: Arc<dyn MonotonicClock>,
        publish: Box<dyn Fn(RecorderUpdate) + Send>,
    ) -> std::io::Result<Self> {
        let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
        let worker = std::thread::Builder::new()
            .name("framelet-recorder".into())
            .spawn(move || {
                Worker {
                    backend,
                    clock,
                    publish,
                    events: EventLog::default(),
                    active: None,
                    status: RecorderStatus::default(),
                }
                .run(&receiver);
            })?;
        Ok(Self {
            commands,
            worker: Mutex::new(Some(worker)),
        })
    }

    /// Sends a command without blocking. Returns false when the worker is
    /// gone or its queue is full.
    pub fn send(&self, command: RecorderCommand) -> bool {
        match self.commands.try_send(command) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }

    /// Finishes an active recording and waits for the worker. Called after
    /// the event loop ended, so blocking is allowed.
    pub fn finish(&self) {
        // Blocking send: at this point the command must not be lost. An error
        // means the worker already ended.
        let _ = self.commands.send(RecorderCommand::Shutdown);
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            // A panicked worker has already released its adapters.
            let _ = worker.join();
        }
    }
}

/// Collects core events between two commands of the same thread.
#[derive(Clone, Default)]
struct EventLog(Arc<Mutex<Vec<RecordingEvent>>>);

impl EventLog {
    fn take(&self) -> Vec<RecordingEvent> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl RecordingEventPublisher for EventLog {
    fn publish(&self, event: RecordingEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

/// Active (non-paused) time on the monotonic clock.
#[derive(Clone, Copy)]
struct Stopwatch {
    accumulated: Duration,
    running_since: Option<Duration>,
}

impl Stopwatch {
    fn elapsed(self, now: Duration) -> Duration {
        self.running_since.map_or(self.accumulated, |since| {
            self.accumulated.saturating_add(now.saturating_sub(since))
        })
    }
}

enum Stage {
    Countdown(Countdown),
    Capturing(Stopwatch),
}

struct Active {
    application: RecordingApplication,
    id: RecordingId,
    stage: Stage,
}

struct Worker {
    backend: Box<dyn RecordingBackend>,
    clock: Arc<dyn MonotonicClock>,
    publish: Box<dyn Fn(RecorderUpdate) + Send>,
    events: EventLog,
    active: Option<Active>,
    status: RecorderStatus,
}

impl Worker {
    fn run(mut self, commands: &Receiver<RecorderCommand>) {
        self.refresh_microphones();
        let media = self.backend.prepare_media();
        (self.publish)(RecorderUpdate::Media(media));
        loop {
            let command = if self.active.is_some() {
                match commands.recv_timeout(TICK) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => Some(RecorderCommand::Shutdown),
                }
            } else {
                Some(commands.recv().unwrap_or(RecorderCommand::Shutdown))
            };
            match command {
                Some(RecorderCommand::Shutdown) => {
                    let was_active = self.active.is_some();
                    self.stop();
                    let failed =
                        was_active && matches!(self.status.outcome, Some(Outcome::Failed { .. }));
                    (self.publish)(RecorderUpdate::ShutDown { clean: !failed });
                    return;
                }
                Some(command) => self.execute(command),
                None => {}
            }
            self.tick();
        }
    }

    fn execute(&mut self, command: RecorderCommand) {
        match command {
            RecorderCommand::RefreshMicrophones if self.active.is_none() => {
                self.refresh_microphones();
            }
            RecorderCommand::Start {
                source,
                directory,
                countdown,
            } if self.active.is_none() => self.start(source, &directory, countdown),
            RecorderCommand::Pause => self.set_paused(true),
            RecorderCommand::Resume => self.set_paused(false),
            RecorderCommand::Stop => self.stop(),
            RecorderCommand::Discard => self.discard(),
            // A command that no longer fits the state (for example a second
            // click that was already queued) has nothing left to do.
            RecorderCommand::RefreshMicrophones
            | RecorderCommand::Start { .. }
            | RecorderCommand::Shutdown => {}
        }
    }

    fn refresh_microphones(&mut self) {
        let microphones = self.backend.microphones();
        (self.publish)(RecorderUpdate::Microphones(microphones));
    }

    /// Publishes the status if it changed.
    fn show(&mut self, phase: Phase, elapsed: Duration, outcome: Option<Outcome>) {
        let status = RecorderStatus {
            phase,
            elapsed,
            outcome,
        };
        if status != self.status {
            self.status = status.clone();
            (self.publish)(RecorderUpdate::Status(status));
        }
    }

    fn finish(&mut self, outcome: Outcome) {
        self.active = None;
        self.show(Phase::Idle, self.status.elapsed, Some(outcome));
    }

    fn start(&mut self, source: SelectedSource, directory: &OutputDirectory, countdown: bool) {
        self.show(Phase::Preparing, Duration::ZERO, None);
        match self.prepare(source, directory) {
            Ok((application, id)) => {
                self.active = Some(Active {
                    application,
                    id,
                    stage: Stage::Countdown(Countdown::starting_at(self.clock.now())),
                });
                if !countdown {
                    self.begin_capture();
                }
            }
            Err(error) => self.finish(Outcome::Failed {
                error,
                recoverability: None,
            }),
        }
    }

    fn prepare(
        &mut self,
        source: SelectedSource,
        directory: &OutputDirectory,
    ) -> Result<(RecordingApplication, RecordingId), ApplicationError> {
        let _stale = self.events.take();
        let configuration = RecordingConfiguration::new(RecordingMode::Microphone, false)?;
        let ports = self
            .backend
            .ports(directory, Box::new(self.events.clone()))
            .map_err(storage_failed)?;
        let mut application = RecordingApplication::new(ports);
        let id = self.backend.next_id();
        application.prepare(PrepareRecording {
            recording_id: id,
            configuration,
            sources: RecordingSources {
                microphone: Some(source),
                ..RecordingSources::default()
            },
        })?;
        Ok((application, id))
    }

    fn begin_capture(&mut self) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match active.application.start(active.id) {
            Ok(_) => {
                active.stage = Stage::Capturing(Stopwatch {
                    accumulated: Duration::ZERO,
                    running_since: Some(self.clock.now()),
                });
                self.show(Phase::Recording, Duration::ZERO, None);
            }
            // The core rolled everything back, including the temporary file.
            Err(error) => self.finish(Outcome::Failed {
                error,
                recoverability: None,
            }),
        }
    }

    /// Advances the countdown, detects lost sources and failed pipelines, and
    /// refreshes the elapsed time.
    fn tick(&mut self) {
        let now = self.clock.now();
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match active.stage {
            Stage::Countdown(countdown) => match countdown.tick(now) {
                CountdownTick::Waiting { seconds_left } => {
                    self.show(Phase::Countdown { seconds_left }, Duration::ZERO, None);
                }
                CountdownTick::Due => {
                    self.show(Phase::Preparing, Duration::ZERO, None);
                    self.begin_capture();
                }
            },
            Stage::Capturing(stopwatch) => {
                match active.application.process_source_losses(active.id) {
                    Ok(state @ (RecordingState::Recording | RecordingState::Paused)) => {
                        let phase = if state == RecordingState::Paused {
                            Phase::Paused
                        } else {
                            Phase::Recording
                        };
                        // Whole seconds: the UI shows no more, and equal
                        // statuses are not published again.
                        let elapsed = Duration::from_secs(stopwatch.elapsed(now).as_secs());
                        self.show(phase, elapsed, self.status.outcome.clone());
                    }
                    ended => self.conclude(ended),
                }
            }
        }
    }

    fn set_paused(&mut self, pause: bool) {
        let now = self.clock.now();
        let Some(Active {
            application,
            id,
            stage: Stage::Capturing(stopwatch),
        }) = self.active.as_mut()
        else {
            return;
        };
        let expected = if pause {
            RecordingState::Recording
        } else {
            RecordingState::Paused
        };
        if application.state(*id) != Ok(expected) {
            return;
        }
        let result = if pause {
            application.pause(*id)
        } else {
            application.resume(*id)
        };
        let outcome = match result {
            Ok(_) => {
                *stopwatch = Stopwatch {
                    accumulated: stopwatch.elapsed(now),
                    running_since: (!pause).then_some(now),
                };
                None
            }
            Err(error) => Some(Outcome::CommandFailed(error)),
        };
        // The next tick publishes the phase the core is really in.
        self.status.outcome.clone_from(&outcome);
        if outcome.is_some() {
            (self.publish)(RecorderUpdate::Status(self.status.clone()));
        }
    }

    fn stop(&mut self) {
        let now = self.clock.now();
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match active.stage {
            Stage::Countdown(_) => {
                let outcome = match active.application.cancel(active.id) {
                    Ok(_) => Outcome::NotStarted,
                    Err(error) => Outcome::Discarded(Some(error)),
                };
                self.finish(outcome);
            }
            Stage::Capturing(stopwatch) => {
                let elapsed = Duration::from_secs(stopwatch.elapsed(now).as_secs());
                self.show(Phase::Finishing, elapsed, None);
                if let Some(active) = self.active.as_mut() {
                    let result = active.application.stop(active.id);
                    self.conclude(result);
                }
            }
        }
    }

    fn discard(&mut self) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let result = active.application.cancel(active.id);
        self.finish(Outcome::Discarded(result.err()));
    }

    /// Turns the end of a recording into its outcome. Success is claimed only
    /// from the core's `Completed` event, which carries the published file.
    fn conclude(&mut self, result: Result<RecordingState, ApplicationError>) {
        let mut location = None;
        let mut loss = None;
        let mut recoverability = Recoverability::Unknown;
        for event in self.events.take() {
            match event {
                RecordingEvent::Completed { artifact, .. } => {
                    location = Some(artifact.location().to_owned());
                }
                RecordingEvent::AudioLost { loss: lost, .. } => loss = Some(lost),
                RecordingEvent::Failed {
                    recoverability: left,
                    ..
                } => recoverability = left,
                _ => {}
            }
        }
        let outcome = match (result, location) {
            (Ok(_), Some(location)) => Outcome::Saved { location, loss },
            (Ok(_), None) => Outcome::Failed {
                error: storage_failed(PortError::Failed(
                    "the recording ended without a published file".into(),
                )),
                recoverability: Some(recoverability),
            },
            (Err(error), _) => Outcome::Failed {
                error,
                recoverability: Some(recoverability),
            },
        };
        self.finish(outcome);
    }
}

fn storage_failed(error: PortError) -> ApplicationError {
    ApplicationError::CapabilityFailed {
        failure: framelet_core::CapabilityFailure {
            capability: framelet_core::RecordingCapability::Storage,
            error,
        },
        additional_failures: Vec::new(),
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
