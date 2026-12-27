#![forbid(unsafe_code)]
//! Recovery of interrupted recordings (REQ-STOR-03).
//!
//! A recording that did not end properly leaves its unfinished file in the
//! output directory. The user decides what happens to it: restore it as a
//! recording, or discard it. Nothing is ever changed without that decision.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::domain::RecordingArtifact;
use crate::ports::{PortError, RecordingRecoveryPort};
use crate::settings::OutputDirectory;

/// The unfinished file of a recording that did not end properly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InterruptedRecording {
    /// Name of the file in the output directory; identifies the recording.
    pub file_name: String,
    /// Size of the file.
    pub bytes: u64,
    /// How long ago the file was written last, if known.
    pub age: Option<Duration>,
}

impl InterruptedRecording {
    /// Whether the file holds anything. An empty one can only be discarded.
    #[must_use]
    pub const fn holds_media(&self) -> bool {
        self.bytes > 0
    }
}

/// Why an interrupted recording was neither restored nor discarded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecoveryError {
    /// The file is empty.
    NothingRecorded,
    /// The file starts like none of the formats Framelet records.
    UnknownFormat,
    /// Another program, for example a second Framelet, still uses the file.
    InUse,
    /// The storage failed.
    Storage(PortError),
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NothingRecorded => write!(formatter, "the interrupted recording is empty"),
            Self::UnknownFormat => write!(formatter, "the interrupted recording is damaged"),
            Self::InUse => write!(formatter, "the interrupted recording is in use"),
            Self::Storage(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RecoveryError {}

impl From<PortError> for RecoveryError {
    fn from(error: PortError) -> Self {
        Self::Storage(error)
    }
}

/// Use case: find, restore, and discard interrupted recordings. Every call
/// blocks on the storage, so inbound adapters call it from a worker thread.
#[derive(Clone)]
pub struct RecoveryApplication {
    storage: Arc<dyn RecordingRecoveryPort>,
}

impl RecoveryApplication {
    /// Creates the use case over the storage.
    #[must_use]
    pub fn new(storage: Arc<dyn RecordingRecoveryPort>) -> Self {
        Self { storage }
    }

    /// Lists the interrupted recordings in `directory`. Changes nothing.
    pub fn find(
        &self,
        directory: &OutputDirectory,
    ) -> Result<Vec<InterruptedRecording>, PortError> {
        self.storage.interrupted(directory)
    }

    /// Publishes what was recorded until the interruption. An existing
    /// recording is never replaced, and on an error the file stays as it is.
    ///
    /// Success means that the file is a visible recording, not that a player
    /// opens it: its end is missing.
    pub fn restore(
        &self,
        directory: &OutputDirectory,
        recording: &InterruptedRecording,
    ) -> Result<RecordingArtifact, RecoveryError> {
        if !recording.holds_media() {
            return Err(RecoveryError::NothingRecorded);
        }
        self.storage.restore(directory, recording)
    }

    /// Deletes the interrupted recording for good. The inbound adapter has
    /// asked for confirmation.
    pub fn discard(
        &self,
        directory: &OutputDirectory,
        recording: &InterruptedRecording,
    ) -> Result<(), RecoveryError> {
        self.storage.discard(directory, recording)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::fakes::{FakeRecovery, Faults, Log};

    fn directory() -> OutputDirectory {
        OutputDirectory::new(if cfg!(windows) { r"C:\v" } else { "/v" }).unwrap()
    }

    fn recording(bytes: u64) -> InterruptedRecording {
        InterruptedRecording {
            file_name: "left.part".into(),
            bytes,
            age: None,
        }
    }

    #[test]
    fn an_empty_file_is_never_presented_as_a_recording() {
        let log = Log::default();
        let recovery =
            RecoveryApplication::new(Arc::new(FakeRecovery::new(log.clone(), Faults::default())));
        assert_eq!(
            recovery.restore(&directory(), &recording(0)),
            Err(RecoveryError::NothingRecorded)
        );
        assert!(log.calls().is_empty());
        assert_eq!(recovery.discard(&directory(), &recording(0)), Ok(()));
    }

    #[test]
    fn storage_answers_reach_the_caller_unchanged() {
        let faults = Faults::default();
        let recovery =
            RecoveryApplication::new(Arc::new(FakeRecovery::new(Log::default(), faults.clone())));
        assert_eq!(recovery.find(&directory()).unwrap().len(), 1);
        assert!(recovery.restore(&directory(), &recording(9)).is_ok());
        faults.add("recovery.restore");
        faults.add("recovery.discard");
        assert_eq!(
            recovery.restore(&directory(), &recording(9)),
            Err(RecoveryError::InUse)
        );
        assert_eq!(
            recovery.discard(&directory(), &recording(9)),
            Err(RecoveryError::InUse)
        );
    }
}
