#![forbid(unsafe_code)]

//! Outbound ports owned by the Recording application core.
//!
//! Implementations are adapters. All methods are invoked by application workers,
//! never by UI or real-time device callbacks. Implementations must document their
//! concrete thread-safety and cancellation guarantees.

use std::path::{Path, PathBuf};
use std::time::Duration;

use framelet_capture_api::{SourceDescriptor, SourceId, SourceKind, VideoFrame};

use crate::data_plane::{AudioSink, DataPlaneError, MediaSinks, VideoSink};
use crate::recovery::{InterruptedRecording, RecoveryError};
use crate::settings::OutputDirectory;
use crate::{
    AudioLoss, RecordingArtifact, RecordingConfiguration, RecordingId, Recoverability, VideoLoss,
};

pub use crate::settings::{LoadedSettings, RecordingSettings, SettingsError, SettingsOrigin};

/// Opaque identity for one opened capture source.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CaptureSessionId(String);

impl CaptureSessionId {
    /// Creates a non-empty adapter-neutral capture session identity.
    pub fn new(value: impl Into<String>) -> Result<Self, PortError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(PortError::InvalidInput(
                "capture session id must not be empty".into(),
            ));
        }
        Ok(Self(value))
    }

    /// Returns the adapter-neutral identity.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Opaque identity for a prepared media output.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MediaSessionId(String);

impl MediaSessionId {
    /// Creates a non-empty media session identity.
    pub fn new(value: impl Into<String>) -> Result<Self, PortError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(PortError::InvalidInput(
                "media session id must not be empty".into(),
            ));
        }
        Ok(Self(value))
    }

    /// Returns the adapter-neutral identity.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A selected input source, resolved by the corresponding capture adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectedSource {
    /// Adapter-local source identity.
    pub id: SourceId,
    /// Display name captured at selection time.
    pub display_name: String,
}

/// Typed adapter failure. Native error types must be translated at the boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PortError {
    /// The user denied a required permission.
    PermissionDenied,
    /// The user cancelled a source picker.
    SelectionCancelled,
    /// A requested device or source disappeared.
    SourceUnavailable,
    /// The requested format or operation is unsupported.
    Unsupported(String),
    /// Input supplied by the application is invalid.
    InvalidInput(String),
    /// The device was opened but capturing from it failed.
    CaptureFailed(String),
    /// Encoding or writing the media container failed.
    EncoderFailed(String),
    /// A filesystem operation of the recording storage failed.
    StorageFailed(String),
    /// Storage is full or cannot accept more data.
    StorageExhausted,
    /// A bounded pipeline was overrun and media is missing without a marked gap.
    PipelineOverrun {
        /// Missing sample frames, when known (zero otherwise).
        lost_frames: u64,
    },
    /// Adapter-specific operation failed.
    Failed(String),
}

impl std::fmt::Display for PortError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied => write!(formatter, "permission denied"),
            Self::SelectionCancelled => write!(formatter, "source selection cancelled"),
            Self::SourceUnavailable => write!(formatter, "source unavailable"),
            Self::Unsupported(message) => write!(formatter, "unsupported operation: {message}"),
            Self::InvalidInput(message) => write!(formatter, "invalid input: {message}"),
            Self::CaptureFailed(message) => write!(formatter, "capture failed: {message}"),
            Self::EncoderFailed(message) => write!(formatter, "encoder failed: {message}"),
            Self::StorageFailed(message) => write!(formatter, "storage failed: {message}"),
            Self::StorageExhausted => write!(formatter, "storage exhausted"),
            Self::PipelineOverrun { lost_frames: 0 } => {
                write!(formatter, "pipeline overrun: an unknown amount was lost")
            }
            Self::PipelineOverrun { lost_frames } => {
                write!(formatter, "pipeline overrun: {lost_frames} frame(s) lost")
            }
            Self::Failed(message) => write!(formatter, "adapter operation failed: {message}"),
        }
    }
}

impl std::error::Error for PortError {}

/// The typed error categories SPECIFICATION.md §5.3 requires, plus
/// [`ErrorCategory::Internal`] for contract violations that no user action
/// can cause. Inbound adapters use it to choose an actionable message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCategory {
    /// `PermissionDenied`: an OS permission is missing.
    PermissionDenied,
    /// `SourceSelectionCancelled`: the user dismissed a picker.
    SourceSelectionCancelled,
    /// `DeviceUnavailable`: a device or source is missing or disappeared.
    DeviceUnavailable,
    /// `CaptureFailed`: capturing from an available device failed.
    CaptureFailed,
    /// `EncoderFailed`: encoding or container writing failed.
    EncoderFailed,
    /// `StorageFailed`: a storage operation failed.
    StorageFailed,
    /// `InsufficientDiskSpace`: the disk or quota is full.
    InsufficientDiskSpace,
    /// `UnsupportedFormat`: no supported format or operation.
    UnsupportedFormat,
    /// `PipelineOverrun`: media was lost to overload.
    PipelineOverrun,
    /// Contract violation or unclassified adapter failure.
    Internal,
}

impl PortError {
    /// Returns the specification category of this error.
    #[must_use]
    pub const fn category(&self) -> ErrorCategory {
        match self {
            Self::PermissionDenied => ErrorCategory::PermissionDenied,
            Self::SelectionCancelled => ErrorCategory::SourceSelectionCancelled,
            Self::SourceUnavailable => ErrorCategory::DeviceUnavailable,
            Self::CaptureFailed(_) => ErrorCategory::CaptureFailed,
            Self::EncoderFailed(_) => ErrorCategory::EncoderFailed,
            Self::StorageFailed(_) => ErrorCategory::StorageFailed,
            Self::StorageExhausted => ErrorCategory::InsufficientDiskSpace,
            Self::Unsupported(_) => ErrorCategory::UnsupportedFormat,
            Self::PipelineOverrun { .. } => ErrorCategory::PipelineOverrun,
            Self::InvalidInput(_) | Self::Failed(_) => ErrorCategory::Internal,
        }
    }
}

impl From<DataPlaneError> for PortError {
    fn from(error: DataPlaneError) -> Self {
        Self::InvalidInput(error.to_string())
    }
}

/// Screen/window capture port. Methods run on a worker and must be cancellable.
///
/// Capture contract shared by all three capture ports (ADR-0020):
/// - `start` takes ownership of the core-owned sink for this source and
///   delivers owned payloads to it from the adapter's worker. If `start`
///   fails, the adapter must have released the sink before returning.
/// - When the device disappears, the adapter calls `report_source_lost` on
///   the sink; it never substitutes another source.
/// - `stop` stops the producer, joins its worker, and releases the sink
///   before returning. `stop` is idempotent: stopping a session that is not
///   active (already stopped, lost, or never started) succeeds without effect.
pub trait ScreenCapturePort: Send {
    /// Enumerates sources without starting capture.
    fn list_sources(&mut self) -> Result<Vec<SourceDescriptor>, PortError>;
    /// Lets the operating system ask the user what to record, where it does so
    /// itself (XDG desktop portal). Called once before anything is created or
    /// counted down; blocks until the user answered.
    ///
    /// Returns [`PortError::SelectionCancelled`] when the user dismissed the
    /// question and [`PortError::PermissionDenied`] when the system refused.
    /// The answer is kept by the adapter until `start` or until it is dropped.
    fn select(&mut self, source: &SelectedSource) -> Result<SelectedSource, PortError> {
        Ok(source.clone())
    }
    /// Starts the selected source.
    fn start(
        &mut self,
        source: &SelectedSource,
        sink: VideoSink,
    ) -> Result<CaptureSessionId, PortError>;
    /// Stops the source and releases OS resources and the sink. Idempotent.
    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError>;
}

/// Camera capture port. Device selection and native format negotiation stay in the adapter.
/// Follows the capture contract documented on [`ScreenCapturePort`].
pub trait CameraCapturePort: Send {
    /// Enumerates available cameras.
    fn list_sources(&mut self) -> Result<Vec<SourceDescriptor>, PortError>;
    /// Opens the selected camera and delivers its frames to `sink`.
    fn start(
        &mut self,
        source: &SelectedSource,
        sink: VideoSink,
    ) -> Result<CaptureSessionId, PortError>;
    /// Stops the camera and releases device resources and the sink. Idempotent.
    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError>;
}

/// Receives the pictures of a camera preview. Called on an adapter's worker;
/// implementations return at once and drop pictures they cannot show in time.
pub trait PreviewViewer: Send + Sync {
    /// Shows a picture. It belongs to the viewer.
    fn show(&self, frame: VideoFrame);
    /// The preview ended by itself: the camera is gone or failed.
    fn ended(&self, reason: PortError);
}

/// Live picture of a camera without a recording (Spec §4.2 step 5).
///
/// The camera of a running preview may be recorded through
/// [`CameraCapturePort`] at the same time; both then share one device.
pub trait CameraPreviewPort: Send {
    /// Opens the camera and sends its pictures to `viewer`. Replaces a
    /// running preview. On an error no preview runs.
    fn start_preview(
        &mut self,
        source: &SelectedSource,
        viewer: std::sync::Arc<dyn PreviewViewer>,
    ) -> Result<(), PortError>;
    /// Ends the preview and releases the camera unless it is being recorded.
    /// After it returned, the viewer gets nothing more. Idempotent.
    fn stop_preview(&mut self);
}

/// Microphone capture port. Device callbacks must remain bounded and non-blocking;
/// a consumer worker, not the callback, offers blocks to the sink.
/// Follows the capture contract documented on [`ScreenCapturePort`].
pub trait MicrophoneCapturePort: Send {
    /// Enumerates available microphones.
    fn list_sources(&mut self) -> Result<Vec<SourceDescriptor>, PortError>;
    /// Opens the selected microphone with an explicitly negotiated format.
    fn start(
        &mut self,
        source: &SelectedSource,
        sink: AudioSink,
    ) -> Result<CaptureSessionId, PortError>;
    /// Stops the microphone, joins/drains its worker, and releases the sink. Idempotent.
    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError>;
}

/// Opaque identity for a storage reservation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct StorageSessionId(String);

impl StorageSessionId {
    /// Creates a non-empty storage session identity.
    pub fn new(value: impl Into<String>) -> Result<Self, PortError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(PortError::InvalidInput(
                "storage session id must not be empty".into(),
            ));
        }
        Ok(Self(value))
    }

    /// Returns the adapter-neutral identity.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where the media pipeline writes the output of one recording (ADR-0021).
///
/// Issued by the storage adapter inside a [`StorageReservation`] and forwarded
/// unchanged by the application to [`MediaPipelinePort::prepare`]. Core never
/// opens, inspects, or derives paths from it; it only compares targets.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OutputTarget(PathBuf);

impl OutputTarget {
    /// Creates a target from a non-empty location chosen by the storage adapter.
    pub fn new(location: impl Into<PathBuf>) -> Result<Self, PortError> {
        let location = location.into();
        if location.as_os_str().is_empty() {
            return Err(PortError::InvalidInput(
                "output target must not be empty".into(),
            ));
        }
        Ok(Self(location))
    }

    /// Returns the location the media writer must write to.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// An exclusive temporary output reserved by storage for one recording.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StorageReservation {
    /// Storage-side identity used for `publish` and `abort`.
    pub session: StorageSessionId,
    /// Where the media pipeline writes; handed to [`MediaPipelinePort::prepare`].
    pub target: OutputTarget,
}

/// Proof that the media writer for an [`OutputTarget`] has drained and closed.
///
/// [`RecordingStoragePort::publish`] requires it by value, and in the
/// application flow only [`MediaPipelinePort::close`] produces it. Because
/// [`ClosedOutput::new`] is public (media adapters live in other crates),
/// publish-after-close is enforced *by contract plus target check*, not by the
/// type alone: storage must reject a `ClosedOutput` whose target is not the one
/// it reserved for the session, and the application checks the target before
/// publishing. It is not `Clone`: one close permits one publication attempt.
#[derive(Debug, Eq, PartialEq)]
pub struct ClosedOutput {
    target: OutputTarget,
}

impl ClosedOutput {
    /// Declares that the writer for `target` has flushed and closed it.
    ///
    /// Constructed by media pipeline adapters at the end of a successful
    /// `close`, and by contract-test harnesses that stand in for a writer.
    #[must_use]
    pub const fn new(target: OutputTarget) -> Self {
        Self { target }
    }

    /// Returns the target whose writer has closed.
    #[must_use]
    pub const fn target(&self) -> &OutputTarget {
        &self.target
    }
}

/// A prepared media pipeline and the sinks its capture sources feed.
#[derive(Debug)]
pub struct PreparedMedia {
    /// Media-side identity used for all further pipeline calls.
    pub session: MediaSessionId,
    /// One bounded sink per source the configuration requires (ADR-0020).
    pub sinks: MediaSinks,
}

/// Media pipeline port: clock mapping, encoding, muxing, and finalization.
///
/// Payloads do not pass through this port; they arrive on the streams the
/// pipeline created with [`crate::data_plane::media_inputs`]. Before `start`,
/// the pipeline does not consume from its streams, so sinks fill up to their
/// capacity and then apply the overload policy.
///
/// A pipeline that fails while recording (for example because the disk is
/// full) stops consuming and releases its streams. The application observes
/// the closed consumer and stops the recording; `drain` must then return the
/// typed error, so the recording is never published.
pub trait MediaPipelinePort: Send {
    /// Creates an output pipeline writing to `target` and returns the sinks
    /// for exactly the sources `configuration` requires.
    fn prepare(
        &mut self,
        recording_id: RecordingId,
        configuration: &RecordingConfiguration,
        target: &OutputTarget,
    ) -> Result<PreparedMedia, PortError>;
    /// Starts consuming the input streams.
    fn start(&mut self, session: &MediaSessionId) -> Result<(), PortError>;
    /// Pauses media ingestion without discarding already accepted blocks.
    fn pause(&mut self, session: &MediaSessionId) -> Result<(), PortError>;
    /// Resumes media ingestion.
    fn resume(&mut self, session: &MediaSessionId) -> Result<(), PortError>;
    /// Consumes every stream until it ended and encodes all accepted media.
    ///
    /// After an audio stream ended, the pipeline must read its final
    /// `stats().pending_gap` and account for that trailing loss like a marked
    /// [`crate::data_plane::AudioGap`]; it is never silently ignored.
    fn drain(&mut self, session: &MediaSessionId) -> Result<(), PortError>;
    /// Finalizes the container, closes the writer, and releases the session.
    ///
    /// The session is released whether or not finalization succeeds. Only a
    /// successful close returns the [`ClosedOutput`] that permits publication.
    fn close(&mut self, session: &MediaSessionId) -> Result<ClosedOutput, PortError>;
    /// Releases the pipeline without producing a closed output (cancel and
    /// rollback). Partial output is left to storage. Idempotent: aborting a
    /// session that is not active succeeds without effect.
    fn abort(&mut self, session: &MediaSessionId) -> Result<(), PortError>;
}

/// Files of recordings that did not end properly (REQ-STOR-03).
///
/// Only files this application created are ever listed or changed, and never
/// one that a running recording still writes to. Calls block and belong on a
/// worker.
pub trait RecordingRecoveryPort: Send + Sync {
    /// Lists the interrupted recordings in `directory` without changing them.
    fn interrupted(
        &self,
        directory: &OutputDirectory,
    ) -> Result<Vec<InterruptedRecording>, PortError>;
    /// Makes the interrupted recording a visible one, with the extension of
    /// its format. Never replaces a file; after an error nothing has changed.
    fn restore(
        &self,
        directory: &OutputDirectory,
        recording: &InterruptedRecording,
    ) -> Result<RecordingArtifact, RecoveryError>;
    /// Deletes the interrupted recording. Succeeds when it is already gone.
    fn discard(
        &self,
        directory: &OutputDirectory,
        recording: &InterruptedRecording,
    ) -> Result<(), RecoveryError>;
}

/// Storage port. Implementations must use temporary output and publish atomically where supported.
pub trait RecordingStoragePort: Send {
    /// Reserves an exclusive temporary output for a recording.
    fn begin(
        &mut self,
        recording_id: RecordingId,
        configuration: &RecordingConfiguration,
    ) -> Result<StorageReservation, PortError>;
    /// Publishes the closed output of a reservation under its final name.
    ///
    /// Must fail with [`PortError::InvalidInput`], publishing nothing, when
    /// `output` names another target than the one reserved for `session` or
    /// when `session` is not an active reservation.
    fn publish(
        &mut self,
        session: &StorageSessionId,
        output: ClosedOutput,
    ) -> Result<RecordingArtifact, PortError>;
    /// Ends the reservation of a failed recording and leaves its temporary
    /// output untouched, so it can be recovered. Returns
    /// [`Recoverability::Possible`] when it holds data and
    /// [`Recoverability::Nothing`] when it is empty or gone.
    ///
    /// The reservation ends even when the output cannot be examined; a later
    /// `abort` therefore never removes kept output. Fails with
    /// [`PortError::InvalidInput`] when `session` is not an active reservation.
    fn keep(&mut self, session: &StorageSessionId) -> Result<Recoverability, PortError>;
    /// Removes incomplete temporary output; must not delete an existing or
    /// published recording. Idempotent: aborting a session that is not active
    /// (already aborted, already published, or unknown) succeeds without effect.
    fn abort(&mut self, session: &StorageSessionId) -> Result<(), PortError>;
}

/// Monotonic time source used for ordering and elapsed-time measurement.
///
/// The composition root injects *one* instance into every capture and media
/// adapter of a recording: capture adapters translate device time into it,
/// and the media pipeline takes T0 and the pause instants from it, so payload
/// timestamps and timeline instants are comparable (ADR-0026).
/// `now` must not block or allocate; it may be read in a device callback.
pub trait MonotonicClock: Send + Sync {
    /// Returns time relative to an arbitrary monotonic origin.
    fn now(&self) -> Duration;
}

/// Settings port. Implementations own serialization and platform-specific
/// locations and map their format onto the core settings types (ADR-0023).
///
/// Contract (`contract::settings`):
/// - `load` never fails and never modifies or deletes stored settings. With
///   nothing stored it returns defaults with [`SettingsOrigin::DefaultsNotStored`];
///   with unusable stored settings (malformed, unknown schema version, invalid
///   value, unreadable) it returns defaults with
///   [`SettingsOrigin::DefaultsAfterError`] carrying the typed reason.
/// - `save` replaces the stored settings atomically: on success a later `load`
///   returns exactly `settings`; on failure it returns
///   [`SettingsError::WriteFailed`] and the previously stored settings are
///   unchanged and still loadable. It never leaves a partially written file
///   in place of the settings.
/// - Methods run on a worker, never on the UI thread or a device callback.
pub trait RecordingSettingsPort: Send + Sync {
    /// Loads settings, falling back to safe defaults with a typed origin.
    fn load(&self) -> LoadedSettings;
    /// Stores already validated settings atomically.
    fn save(&self, settings: &RecordingSettings) -> Result<(), SettingsError>;
}

/// Lets the user choose the recording output directory with an OS dialog
/// (REQ-STOR-04). Blocks until the user answers, so it runs on a worker.
pub trait OutputDirectoryPicker: Send + Sync {
    /// Opens the dialog, starting at `current` if given.
    ///
    /// Returns [`PortError::SelectionCancelled`] when the user dismisses it and
    /// [`PortError::InvalidInput`] when the chosen directory violates the
    /// [`OutputDirectory`](crate::settings::OutputDirectory) invariant.
    fn pick(
        &self,
        current: Option<&crate::settings::OutputDirectory>,
    ) -> Result<crate::settings::OutputDirectory, PortError>;
}

/// Repository port for durable session metadata, not media payloads.
/// Media files are owned by RecordingStoragePort.
pub trait RecordingSessionRepository: Send + Sync {
    /// Inserts a new session snapshot; duplicate identifiers must be rejected.
    fn insert(&self, session: &crate::RecordingSession) -> Result<(), PortError>;
    /// Updates an existing session snapshot.
    fn update(&self, session: &crate::RecordingSession) -> Result<(), PortError>;
    /// Loads a session snapshot by identity.
    fn get(&self, id: RecordingId) -> Result<Option<crate::RecordingSession>, PortError>;
}

/// Domain facts emitted by the application after a state transition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordingEvent {
    /// Preparation completed and the session can start.
    Ready {
        /// Identity of the session that finished preparation.
        recording_id: RecordingId,
    },
    /// Capture started.
    Started {
        /// Identity of the session that started capture.
        recording_id: RecordingId,
    },
    /// Capture paused.
    Paused {
        /// Identity of the session that was paused.
        recording_id: RecordingId,
    },
    /// Capture resumed.
    Resumed {
        /// Identity of the session that resumed capture.
        recording_id: RecordingId,
    },
    /// Finalization completed and the artifact is available.
    Completed {
        /// Identity of the completed session.
        recording_id: RecordingId,
        /// Published output descriptor.
        artifact: RecordingArtifact,
    },
    /// Session failed.
    Failed {
        /// Identity of the failed session.
        recording_id: RecordingId,
        /// Human-readable, adapter-neutral failure summary.
        reason: String,
        /// What is left of the recording.
        recoverability: Recoverability,
    },
    /// Audio was lost during capture. Published once producers have stopped,
    /// before the outcome; a completed recording is then degraded.
    AudioLost {
        /// Identity of the affected session.
        recording_id: RecordingId,
        /// Total loss of the session.
        loss: AudioLoss,
    },
    /// Video frames were discarded during capture. Published like
    /// [`Self::AudioLost`]; a completed recording is then degraded.
    VideoLost {
        /// Identity of the affected session.
        recording_id: RecordingId,
        /// Total loss of the session.
        loss: VideoLoss,
    },
    /// The recording was cancelled or discarded.
    Cancelled {
        /// Identity of the session that was cancelled.
        recording_id: RecordingId,
    },
    /// A source was lost during capture. Published before the outcome
    /// (continued degraded, or `Failed`) takes effect.
    SourceLost {
        /// Identity of the session affected by source loss.
        recording_id: RecordingId,
        /// Kind of the lost source.
        kind: SourceKind,
        /// Source identity that became unavailable.
        source: SourceId,
    },
}

/// Outbound event publisher. Publishing must not block capture callbacks.
pub trait RecordingEventPublisher: Send + Sync {
    /// Publishes a domain fact to application observers.
    fn publish(&self, event: RecordingEvent);
}

/// Snapshot of application-level metrics, not a high-frequency media callback payload.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecordingMetrics {
    /// Elapsed monotonic recording duration in milliseconds.
    pub elapsed_millis: u64,
    /// Number of audio blocks rejected due to backpressure.
    pub rejected_audio_blocks: u64,
    /// Number of video frames dropped by a bounded transport.
    pub dropped_video_frames: u64,
    /// Number of source disconnects observed.
    pub source_disconnects: u64,
}

/// Metrics query port. Implementations should coalesce high-rate updates.
pub trait RecordingMetricsPort: Send + Sync {
    /// Returns the latest metrics snapshot for a session.
    fn snapshot(&self, recording_id: RecordingId) -> Result<RecordingMetrics, PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_session_ids_reject_empty_values() {
        assert!(CaptureSessionId::new(" ").is_err());
        assert!(MediaSessionId::new("").is_err());
        assert!(StorageSessionId::new("\t").is_err());
        assert!(OutputTarget::new("").is_err());
    }

    #[test]
    fn closed_output_names_its_target() {
        let target = OutputTarget::new("out/candidate.part").unwrap();
        let closed = ClosedOutput::new(target.clone());
        assert_eq!(closed.target(), &target);
        assert_eq!(target.as_path(), Path::new("out/candidate.part"));
    }

    #[test]
    fn opaque_session_ids_preserve_values() {
        assert_eq!(
            CaptureSessionId::new("screen-1").unwrap().as_str(),
            "screen-1"
        );
        assert_eq!(MediaSessionId::new("media-1").unwrap().as_str(), "media-1");
    }

    #[test]
    fn metrics_snapshot_defaults_to_zero() {
        assert_eq!(RecordingMetrics::default().rejected_audio_blocks, 0);
        assert_eq!(RecordingMetrics::default().dropped_video_frames, 0);
    }

    #[test]
    fn storage_session_id_preserves_value() {
        assert_eq!(
            StorageSessionId::new("storage-1").unwrap().as_str(),
            "storage-1"
        );
    }

    #[test]
    fn an_unknown_loss_is_not_described_as_no_loss() {
        let text = |lost_frames| PortError::PipelineOverrun { lost_frames }.to_string();
        assert_eq!(text(0), "pipeline overrun: an unknown amount was lost");
        assert_eq!(text(480), "pipeline overrun: 480 frame(s) lost");
    }

    /// One representative per variant. The match in `next` is exhaustive, so
    /// a new variant does not compile until it is added to this chain.
    fn every_port_error() -> Vec<PortError> {
        fn next(error: &PortError) -> Option<PortError> {
            Some(match error {
                PortError::PermissionDenied => PortError::SelectionCancelled,
                PortError::SelectionCancelled => PortError::SourceUnavailable,
                PortError::SourceUnavailable => PortError::CaptureFailed("x".into()),
                PortError::CaptureFailed(_) => PortError::EncoderFailed("x".into()),
                PortError::EncoderFailed(_) => PortError::StorageFailed("x".into()),
                PortError::StorageFailed(_) => PortError::StorageExhausted,
                PortError::StorageExhausted => PortError::Unsupported("x".into()),
                PortError::Unsupported(_) => PortError::PipelineOverrun { lost_frames: 1 },
                PortError::PipelineOverrun { .. } => PortError::InvalidInput("x".into()),
                PortError::InvalidInput(_) => PortError::Failed("x".into()),
                PortError::Failed(_) => return None,
            })
        }
        std::iter::successors(Some(PortError::PermissionDenied), next).collect()
    }

    #[test]
    fn every_specified_error_category_has_a_port_error() {
        use ErrorCategory as C;
        let categories: Vec<ErrorCategory> =
            every_port_error().iter().map(PortError::category).collect();
        assert_eq!(
            categories,
            [
                C::PermissionDenied,
                C::SourceSelectionCancelled,
                C::DeviceUnavailable,
                C::CaptureFailed,
                C::EncoderFailed,
                C::StorageFailed,
                C::InsufficientDiskSpace,
                C::UnsupportedFormat,
                C::PipelineOverrun,
                C::Internal,
                C::Internal,
            ]
        );
    }

    #[test]
    fn port_errors_have_distinct_messages() {
        let messages: std::collections::HashSet<String> =
            every_port_error().iter().map(ToString::to_string).collect();
        assert_eq!(messages.len(), every_port_error().len());
        assert!(messages.iter().all(|message| !message.is_empty()));
    }

    #[test]
    fn port_errors_have_descriptive_messages() {
        assert_eq!(PortError::StorageExhausted.to_string(), "storage exhausted");
        assert_eq!(
            PortError::Failed("disk".into()).to_string(),
            "adapter operation failed: disk"
        );
    }
}
