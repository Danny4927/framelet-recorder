#![forbid(unsafe_code)]
//! Transactional local-file storage adapter for the Recording bounded context.
//!
//! The adapter reserves an exclusive temporary file and hands its location to
//! the application as the reservation's [`OutputTarget`]. The media adapter
//! writes there; publication requires the [`ClosedOutput`] its `close`
//! returns, and only for the target this adapter reserved (ADR-0021).

mod fs_ops;
mod recovery;

#[cfg(test)]
mod fault;

#[cfg(test)]
mod fault_tests;

use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};

use framelet_core::ports::{
    ClosedOutput, OutputTarget, PortError, RecordingStoragePort, StorageReservation,
    StorageSessionId,
};
use framelet_core::{RecordingArtifact, RecordingConfiguration, RecordingId, Recoverability};

pub use recovery::FileSystemRecovery;

use fs_ops::{FileHandle, FileOperations, StdFileOperations};

/// File extension of published recordings, for example `wav`.
///
/// Chosen by the composition root to match the media adapter. Together with
/// the numeric recording identity it is the only part of a file name that
/// varies, so no device name or other metadata can reach a path (REQ-STOR-10).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingFileExtension(String);

impl RecordingFileExtension {
    /// Accepts 1 to 8 lowercase ASCII letters or digits.
    pub fn new(value: &str) -> Result<Self, PortError> {
        let valid = (1..=8).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(PortError::InvalidInput(
                "file extension must be 1 to 8 lowercase letters or digits".into(),
            ))
        }
    }
}

impl Default for RecordingFileExtension {
    fn default() -> Self {
        Self("framelet".into())
    }
}

/// Filesystem-backed implementation of the core-owned storage port.
///
/// Calls belong on an application worker, never on the UI or capture callback.
/// One instance owns its active session map and requires exclusive mutable access.
pub struct FileSystemRecordingStorage {
    output_directory: PathBuf,
    extension: RecordingFileExtension,
    active: HashMap<StorageSessionId, PendingOutput>,
    next_session: u64,
    operations: Box<dyn FileOperations + Send>,
}

struct PendingOutput {
    target: OutputTarget,
    final_path: PathBuf,
    /// Tells a second Framelet that this file is being recorded.
    _hold: Option<FileHandle>,
}

impl PendingOutput {
    fn temporary_path(&self) -> &Path {
        self.target.as_path()
    }
}

impl FileSystemRecordingStorage {
    /// Validates the output directory and creates it if necessary.
    ///
    /// The directory must be absolute and free of `..`. It may itself be (or
    /// lie behind) a symlink: that is the user's own choice of location. The
    /// files inside it must not be symlinks.
    pub fn new(output_directory: impl Into<PathBuf>) -> Result<Self, PortError> {
        Self::with_operations(output_directory, Box::new(StdFileOperations))
    }

    /// Uses `extension` for published recordings.
    #[must_use]
    pub fn with_extension(mut self, extension: RecordingFileExtension) -> Self {
        self.extension = extension;
        self
    }

    /// Creates the adapter with an explicit filesystem seam (used by fault-injection tests).
    pub(crate) fn with_operations(
        output_directory: impl Into<PathBuf>,
        operations: Box<dyn FileOperations + Send>,
    ) -> Result<Self, PortError> {
        let output_directory = output_directory.into();
        if !output_directory.is_absolute()
            || output_directory
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(PortError::InvalidInput(
                "recording output directory must be absolute without '..'".into(),
            ));
        }
        operations
            .create_dir_all(&output_directory)
            .map_err(map_io_error)?;
        if !operations
            .metadata_is_dir(&output_directory)
            .map_err(map_io_error)?
        {
            return Err(PortError::InvalidInput(
                "recording output path is not a directory".into(),
            ));
        }
        Ok(Self {
            output_directory,
            extension: RecordingFileExtension::default(),
            active: HashMap::new(),
            next_session: 1,
            operations,
        })
    }

    /// Returns whether `session` is an active (unpublished, unaborted) reservation.
    #[cfg(test)]
    pub(crate) fn is_active(&self, session: &StorageSessionId) -> bool {
        self.active.contains_key(session)
    }

    /// Finds interrupted-session candidates without deleting or modifying them.
    pub fn find_orphaned_temporary_files(&self) -> Result<Vec<PathBuf>, PortError> {
        let mut orphaned: Vec<PathBuf> = self
            .operations
            .read_dir_names(&self.output_directory)
            .map_err(map_io_error)?
            .into_iter()
            .filter(|entry| entry.is_file && entry.name.starts_with(".framelet-pending-"))
            .map(|entry| entry.path)
            .collect();
        orphaned.sort();
        Ok(orphaned)
    }

    fn paths(&self, recording_id: RecordingId, sequence: u64) -> (PathBuf, PathBuf) {
        let stem = format!("recording-{}-{sequence}", recording_id.value());
        (
            self.output_directory
                .join(format!(".framelet-pending-{stem}.part")),
            self.output_directory
                .join(format!("{stem}.{}", self.extension.0)),
        )
    }

    fn reserve_candidate(
        &self,
        recording_id: RecordingId,
        first_sequence: u64,
    ) -> Result<(u64, PathBuf, PathBuf), PortError> {
        let mut sequence = first_sequence;
        loop {
            let (temporary_path, final_path) = self.paths(recording_id, sequence);
            // Skip names that are already published, so a finished recording is
            // not rejected only at publication. The no-replace hard link stays
            // the actual guarantee against overwriting.
            if self
                .operations
                .path_is_occupied(&final_path)
                .map_err(map_io_error)?
            {
                sequence = next_sequence(sequence)?;
                continue;
            }
            match self.operations.create_exclusive(&temporary_path) {
                Ok(reservation) => {
                    if let Err(error) = self.settle_reservation(reservation) {
                        return Err(match self.operations.remove_file(&temporary_path) {
                            Ok(()) => map_io_error(error),
                            Err(_) if error.kind() == io::ErrorKind::StorageFull => {
                                // Disk-full stays typed; the leftover candidate is
                                // reported by the orphan scan.
                                PortError::StorageExhausted
                            }
                            Err(cleanup_error) => PortError::StorageFailed(format!(
                                "could not persist temporary recording ({}); cleanup also failed ({})",
                                describe(&error),
                                describe(&cleanup_error)
                            )),
                        });
                    }
                    return Ok((sequence, temporary_path, final_path));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    sequence = next_sequence(sequence)?;
                }
                Err(error) => return Err(map_io_error(error)),
            }
        }
    }

    /// Flushes and explicitly closes (close syncs) a handle so every error surfaces.
    /// The handle is always released, even when an earlier step fails.
    fn settle_reservation(&self, mut handle: FileHandle) -> io::Result<()> {
        self.operations.flush(&mut handle)?;
        // `close` performs the single sync_all so its error surfaces.
        self.operations.close(handle)
    }

    fn settle_candidate(&self, handle: FileHandle) -> io::Result<()> {
        // `close` performs the single sync_all so its error surfaces.
        self.operations.close(handle)
    }
}

impl RecordingStoragePort for FileSystemRecordingStorage {
    fn begin(
        &mut self,
        recording_id: RecordingId,
        _configuration: &RecordingConfiguration,
    ) -> Result<StorageReservation, PortError> {
        let sequence = self.next_session;
        let session = StorageSessionId::new(format!("filesystem-{sequence}"))?;
        let (reserved_sequence, temporary_path, final_path) =
            self.reserve_candidate(recording_id, sequence)?;
        let target = OutputTarget::new(temporary_path)?;
        self.next_session = next_sequence(reserved_sequence)?;

        let hold = self.operations.hold(target.as_path());
        self.active.insert(
            session.clone(),
            PendingOutput {
                target: target.clone(),
                final_path,
                _hold: hold,
            },
        );
        Ok(StorageReservation { session, target })
    }

    fn publish(
        &mut self,
        session: &StorageSessionId,
        output: ClosedOutput,
    ) -> Result<RecordingArtifact, PortError> {
        let pending = self
            .active
            .get(session)
            .ok_or_else(|| PortError::InvalidInput("unknown storage session".into()))?;
        // The closed output must be the writer of *this* reservation. A
        // foreign one could publish another session's (possibly still open)
        // candidate, so it is rejected before any filesystem call.
        if output.target() != &pending.target {
            return Err(PortError::InvalidInput(
                "closed output does not belong to this storage session".into(),
            ));
        }

        let candidate = self
            .operations
            .open_existing(pending.temporary_path())
            .map_err(map_io_error)?;
        self.settle_candidate(candidate).map_err(map_io_error)?;

        // Same-filesystem hard-link creation gives atomic visibility and no-replace.
        // It fails closed on filesystems without hard-link support.
        self.operations
            .hard_link_no_replace(pending.temporary_path(), &pending.final_path)
            .map_err(map_io_error)?;

        // Construct the application-owned descriptor before committing the
        // publication. This keeps all fallible validation ahead of temp cleanup.
        let final_path = pending.final_path.clone();
        let artifact = RecordingArtifact::new(final_path.to_string_lossy().into_owned())
            .map_err(|error| PortError::Failed(error.to_string()))?;

        // The destination is now published. A cleanup failure must not turn a
        // successful publication into an ambiguous retry that could report failure
        // while leaving a complete recording visible. Retain the active entry so
        // the caller can retry cleanup; subsequent publish detects the existing
        // destination and refuses to overwrite it.
        self.operations
            .remove_file(pending.temporary_path())
            .map_err(map_io_error)?;
        self.active.remove(session);
        Ok(artifact)
    }

    /// Ends the reservation without touching the candidate, whose size tells
    /// whether anything was written.
    fn keep(&mut self, session: &StorageSessionId) -> Result<Recoverability, PortError> {
        let pending = self
            .active
            .remove(session)
            .ok_or_else(|| PortError::InvalidInput("unknown storage session".into()))?;
        match self.operations.file_size(pending.temporary_path()) {
            Ok(0) => Ok(Recoverability::Nothing),
            Ok(_) => Ok(Recoverability::Possible),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Recoverability::Nothing),
            Err(error) => Err(map_io_error(error)),
        }
    }

    /// Removes the candidate of an active reservation. A session that is not
    /// active (already aborted, published, or never issued) owns no candidate
    /// here, so aborting it succeeds without touching the filesystem; in
    /// particular a published recording is never removed.
    fn abort(&mut self, session: &StorageSessionId) -> Result<(), PortError> {
        let Some(pending) = self.active.get(session) else {
            return Ok(());
        };
        match self.operations.remove_file(pending.temporary_path()) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(map_io_error(error)),
        }
        self.active.remove(session);
        Ok(())
    }
}

fn next_sequence(sequence: u64) -> Result<u64, PortError> {
    sequence
        .checked_add(1)
        .ok_or_else(|| PortError::StorageFailed("storage session identity exhausted".into()))
}

fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => "storage full".into(),
        io::ErrorKind::PermissionDenied => "permission denied".into(),
        io::ErrorKind::NotFound => "path not found".into(),
        _ => error.to_string(),
    }
}

fn map_io_error(error: io::Error) -> PortError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => PortError::PermissionDenied,
        io::ErrorKind::StorageFull => PortError::StorageExhausted,
        io::ErrorKind::AlreadyExists => {
            PortError::StorageFailed("recording destination already exists".into())
        }
        io::ErrorKind::NotFound => {
            PortError::StorageFailed("recording path no longer exists".into())
        }
        _ => PortError::StorageFailed(format!("filesystem operation failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "framelet-storage-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create test directory");
        path
    }

    fn closed(reservation: &StorageReservation) -> ClosedOutput {
        ClosedOutput::new(reservation.target.clone())
    }

    fn candidate(reservation: &StorageReservation) -> PathBuf {
        reservation.target.as_path().to_path_buf()
    }

    fn configuration() -> RecordingConfiguration {
        RecordingConfiguration::new(framelet_core::RecordingMode::Screen, false)
            .expect("valid configuration")
    }

    #[test]
    fn exclusive_candidate_is_published_without_overwrite() {
        let directory = temp_dir("publish");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(7), &configuration())
            .expect("begin");
        let candidate = candidate(&reservation);
        fs::write(&candidate, b"complete media").expect("write candidate");
        let artifact = storage
            .publish(&reservation.session, closed(&reservation))
            .expect("publish");
        let final_path = PathBuf::from(artifact.location());
        assert_eq!(
            fs::read(final_path).expect("read published"),
            b"complete media"
        );
        assert!(!candidate.exists());
        assert!(
            storage
                .publish(&reservation.session, closed(&reservation))
                .is_err()
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn begin_retries_colliding_temporary_names_without_overwriting() {
        let directory = temp_dir("begin-collision");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let first = storage
            .begin(RecordingId::new(12), &configuration())
            .expect("first begin");
        let first_candidate = candidate(&first);

        // A stale candidate from a prior process may occupy the next deterministic
        // name. The adapter must reserve a fresh name rather than truncate it.
        let second_collision = directory.join(".framelet-pending-recording-12-2.part");
        fs::write(&second_collision, b"orphan").expect("seed collision");
        let second = storage
            .begin(RecordingId::new(12), &configuration())
            .expect("retry begin");
        let second_candidate = candidate(&second);

        assert_ne!(first_candidate, second_candidate);
        assert_ne!(second_candidate, second_collision);
        assert_eq!(fs::read(&second_collision).expect("read orphan"), b"orphan");
        storage.abort(&first.session).expect("abort first");
        storage.abort(&second.session).expect("abort second");
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn publication_collision_never_replaces_existing_recording() {
        let directory = temp_dir("publish-collision");
        let existing = directory.join("recording-13-1.framelet");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(13), &configuration())
            .expect("begin");
        // Another process takes the name after the reservation checked it.
        fs::write(&existing, b"keep me").expect("seed existing file");
        let candidate = candidate(&reservation);
        fs::write(&candidate, b"new media").expect("write candidate");

        assert!(
            storage
                .publish(&reservation.session, closed(&reservation))
                .is_err()
        );
        assert_eq!(fs::read(&existing).expect("read existing"), b"keep me");
        assert_eq!(
            fs::read(&candidate).expect("candidate retained"),
            b"new media"
        );
        storage.abort(&reservation.session).expect("abort");
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn abort_is_idempotent_when_candidate_was_already_removed() {
        let directory = temp_dir("abort-missing");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(14), &configuration())
            .expect("begin");
        let candidate = candidate(&reservation);
        fs::remove_file(candidate).expect("remove candidate");

        storage
            .abort(&reservation.session)
            .expect("abort missing candidate");
        storage
            .abort(&reservation.session)
            .expect("abort is idempotent");
        assert!(!storage.is_active(&reservation.session));
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn abort_removes_only_candidate_and_preserves_existing_recording() {
        let directory = temp_dir("abort");
        let existing = directory.join("recording-9-1.framelet");
        fs::write(&existing, b"existing").expect("seed existing file");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(9), &configuration())
            .expect("begin");
        let candidate = candidate(&reservation);
        fs::write(&candidate, b"incomplete").expect("write partial");
        storage.abort(&reservation.session).expect("abort");
        assert!(!candidate.exists());
        assert_eq!(fs::read(existing).expect("read existing"), b"existing");
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn orphan_scan_reports_but_does_not_delete_interrupted_output() {
        let directory = temp_dir("recovery");
        let orphan = directory.join(".framelet-pending-recording-10-1.part");
        fs::write(&orphan, b"recoverable").expect("seed orphan");
        let storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        assert_eq!(
            storage.find_orphaned_temporary_files().expect("scan"),
            vec![orphan.clone()]
        );
        assert_eq!(fs::read(&orphan).expect("orphan retained"), b"recoverable");
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn missing_candidate_cannot_be_published() {
        let directory = temp_dir("missing");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(11), &configuration())
            .expect("begin");
        let candidate = candidate(&reservation);
        fs::remove_file(candidate).expect("remove candidate");
        assert!(
            storage
                .publish(&reservation.session, closed(&reservation))
                .is_err()
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn output_path_must_be_a_directory() {
        let directory = temp_dir("not-directory");
        let file = directory.join("file");
        fs::write(&file, b"x").expect("create file");
        assert!(FileSystemRecordingStorage::new(file).is_err());
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn publication_uses_the_configured_extension_and_skips_published_names() {
        let directory = temp_dir("extension");
        let extension = || RecordingFileExtension::new("wav").expect("valid extension");
        fs::write(directory.join("recording-20-1.wav"), b"earlier").expect("seed");
        // A new adapter instance starts counting at 1 again.
        let mut storage = FileSystemRecordingStorage::new(&directory)
            .expect("storage")
            .with_extension(extension());
        let reservation = storage
            .begin(RecordingId::new(20), &configuration())
            .expect("begin");
        fs::write(candidate(&reservation), b"new").expect("write");
        let artifact = storage
            .publish(&reservation.session, closed(&reservation))
            .expect("publish");
        assert_eq!(
            Path::new(artifact.location()),
            directory.join("recording-20-2.wav")
        );
        assert_eq!(
            fs::read(directory.join("recording-20-1.wav")).expect("read"),
            b"earlier"
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn file_extension_rejects_path_fragments_and_unusual_values() {
        for value in [
            "",
            "WAV",
            "../x",
            "a/b",
            "a\\b",
            "wav.",
            "wav ",
            "ninechars",
            "ä",
            "a\0",
        ] {
            assert!(RecordingFileExtension::new(value).is_err(), "{value:?}");
        }
        for value in ["wav", "m4a", "mp4", "framelet"] {
            assert!(RecordingFileExtension::new(value).is_ok(), "{value:?}");
        }
    }

    #[test]
    fn generated_names_never_leave_the_output_directory() {
        let directory = temp_dir("names");
        let storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        for id in [0, 1, 20_261_223_140_509, u64::MAX] {
            for sequence in [0, 1, u64::MAX] {
                let (temporary, published) = storage.paths(RecordingId::new(id), sequence);
                for path in [temporary, published] {
                    assert_eq!(path.parent(), Some(directory.as_path()));
                    let name = path.file_name().expect("name").to_string_lossy();
                    assert!(
                        name.bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte)),
                        "{name}"
                    );
                }
            }
        }
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn relative_or_traversing_output_directories_are_rejected() {
        for path in [
            PathBuf::from("relative/dir"),
            PathBuf::new(),
            std::env::temp_dir().join("a").join("..").join("b"),
        ] {
            assert!(matches!(
                FileSystemRecordingStorage::new(&path),
                Err(PortError::InvalidInput(_))
            ));
            assert!(!path.exists() || path.as_os_str().is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_candidate_is_never_published_or_followed() {
        let directory = temp_dir("symlink");
        let secret = directory.join("secret");
        fs::write(&secret, b"secret").expect("seed");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(21), &configuration())
            .expect("begin");
        let path = candidate(&reservation);
        fs::remove_file(&path).expect("remove candidate");
        std::os::unix::fs::symlink(&secret, &path).expect("symlink");
        assert!(
            storage
                .publish(&reservation.session, closed(&reservation))
                .is_err()
        );
        assert!(!directory.join("recording-21-1.framelet").exists());
        storage.abort(&reservation.session).expect("abort");
        assert_eq!(fs::read(&secret).expect("target kept"), b"secret");
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_at_the_final_name_is_not_replaced() {
        let directory = temp_dir("dangling");
        let occupied = directory.join("recording-22-1.framelet");
        std::os::unix::fs::symlink(directory.join("nowhere"), &occupied).expect("symlink");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(22), &configuration())
            .expect("begin");
        let artifact = storage
            .publish(&reservation.session, closed(&reservation))
            .expect("publish");
        assert!(artifact.location().ends_with("recording-22-2.framelet"));
        assert!(fs::symlink_metadata(&occupied).expect("kept").is_symlink());
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn candidate_and_published_recording_are_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
        let directory = temp_dir("mode");
        let mut storage = FileSystemRecordingStorage::new(&directory).expect("storage");
        let reservation = storage
            .begin(RecordingId::new(23), &configuration())
            .expect("begin");
        // The umask can only remove bits, never add group or other access.
        assert_eq!(mode(&candidate(&reservation)) & 0o177, 0);
        let artifact = storage
            .publish(&reservation.session, closed(&reservation))
            .expect("publish");
        assert_eq!(mode(Path::new(artifact.location())) & 0o177, 0);
        fs::remove_dir_all(directory).expect("cleanup");
    }
}
