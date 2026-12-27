#![forbid(unsafe_code)]
//! Recovery port: finds, restores, and discards the files interrupted
//! recordings left behind (ADR-0039).

use std::io;
use std::path::{Path, PathBuf};

use framelet_core::RecordingArtifact;
use framelet_core::ports::{PortError, RecordingRecoveryPort};
use framelet_core::recovery::{InterruptedRecording, RecoveryError};
use framelet_core::settings::OutputDirectory;

use crate::fs_ops::{FileOperations, StdFileOperations};
use crate::{FileSystemRecordingStorage, map_io_error};

const PREFIX: &str = ".framelet-pending-";
const SUFFIX: &str = ".part";
/// The kind of a container is known from its first bytes; the track list of
/// an MP4 file follows within this many.
const HEAD_BYTES: u64 = 64 * 1024;

/// Filesystem-backed [`RecordingRecoveryPort`]. Stateless; the files
/// themselves say what is left.
#[derive(Debug, Default)]
pub struct FileSystemRecovery {
    _private: (),
}

impl FileSystemRecovery {
    /// Creates the adapter.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

/// Extension for a recording that starts with `head`, or `None` when it is no
/// recording a player could open.
fn extension_of(head: &[u8]) -> Option<&'static str> {
    let contains = |tag: &[u8]| head.windows(tag.len()).any(|bytes| bytes == tag);
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("webm");
    }
    if head.get(4..8) != Some(b"ftyp") {
        return None;
    }
    // Handler types of the tracks (ISO/IEC 14496-12).
    if contains(b"vide") {
        Some("mp4")
    } else if contains(b"soun") {
        Some("m4a")
    } else {
        // The recording ended before its description was written.
        None
    }
}

/// Path of an interrupted recording and its name without prefix and suffix.
/// Only names Framelet itself creates are accepted, so nothing outside the
/// directory is ever touched (REQ-STOR-10).
fn located<'a>(
    directory: &OutputDirectory,
    recording: &'a InterruptedRecording,
) -> Result<(PathBuf, &'a str), RecoveryError> {
    let stem = recording
        .file_name
        .strip_prefix(PREFIX)
        .and_then(|name| name.strip_suffix(SUFFIX))
        .filter(|stem| {
            !stem.is_empty()
                && stem
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        .ok_or_else(|| PortError::InvalidInput("not an interrupted recording".into()))?;
    Ok((directory.as_path().join(&recording.file_name), stem))
}

fn recovery_error(error: io::Error) -> RecoveryError {
    if error.kind() == io::ErrorKind::ResourceBusy {
        RecoveryError::InUse
    } else {
        RecoveryError::Storage(map_io_error(error))
    }
}

fn restore(
    operations: &dyn FileOperations,
    directory: &OutputDirectory,
    recording: &InterruptedRecording,
) -> Result<RecordingArtifact, RecoveryError> {
    let (path, stem) = located(directory, recording)?;
    let mut claimed = operations.claim(&path).map_err(recovery_error)?;
    let head = operations
        .read_head(&mut claimed, HEAD_BYTES)
        .map_err(recovery_error)?;
    let extension = extension_of(&head).ok_or(RecoveryError::UnknownFormat)?;
    // A claimed file cannot be linked on Windows.
    drop(claimed);
    let target = directory.as_path().join(format!("{stem}.{extension}"));
    let artifact = RecordingArtifact::new(target.to_string_lossy().into_owned())
        .map_err(|error| PortError::Failed(error.to_string()))?;
    operations
        .hard_link_no_replace(&path, &target)
        .map_err(recovery_error)?;
    if let Err(error) = operations.remove_file(&path) {
        // Otherwise the same recording would exist under two names.
        let _ = operations.remove_file(&target);
        return Err(recovery_error(error));
    }
    Ok(artifact)
}

fn discard(
    operations: &dyn FileOperations,
    directory: &OutputDirectory,
    recording: &InterruptedRecording,
) -> Result<(), RecoveryError> {
    let (path, _) = located(directory, recording)?;
    match operations.claim(&path) {
        Ok(claimed) => drop(claimed),
        // Somebody else deleted it: that is what the user wants.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(recovery_error(error)),
    }
    operations.remove_file(&path).map_err(recovery_error)
}

fn describe(path: &Path) -> Option<InterruptedRecording> {
    // A file another Framelet is recording into is not interrupted.
    match StdFileOperations.claim(path) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ResourceBusy | io::ErrorKind::NotFound
            ) =>
        {
            return None;
        }
        Ok(_) | Err(_) => {}
    }
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some(InterruptedRecording {
        file_name: path.file_name()?.to_str()?.to_owned(),
        bytes: metadata.len(),
        age: metadata
            .modified()
            .ok()
            .and_then(|written| written.elapsed().ok()),
    })
}

impl RecordingRecoveryPort for FileSystemRecovery {
    fn interrupted(
        &self,
        directory: &OutputDirectory,
    ) -> Result<Vec<InterruptedRecording>, PortError> {
        let files = FileSystemRecordingStorage::new(directory.as_path())?
            .find_orphaned_temporary_files()?;
        Ok(files.iter().filter_map(|path| describe(path)).collect())
    }

    fn restore(
        &self,
        directory: &OutputDirectory,
        recording: &InterruptedRecording,
    ) -> Result<RecordingArtifact, RecoveryError> {
        restore(&StdFileOperations, directory, recording)
    }

    fn discard(
        &self,
        directory: &OutputDirectory,
        recording: &InterruptedRecording,
    ) -> Result<(), RecoveryError> {
        discard(&StdFileOperations, directory, recording)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::fault::{Fault, FaultControl, FaultyFileOperations, Operation};

    const NAME: &str = ".framelet-pending-recording-7-1.part";

    struct Folder(OutputDirectory);

    impl Folder {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("framelet-recovery-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(OutputDirectory::new(path.to_str().unwrap()).unwrap())
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.as_path().join(name)
        }

        fn found(&self) -> Vec<InterruptedRecording> {
            FileSystemRecovery::new().interrupted(&self.0).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.as_path());
        }
    }

    fn mp4(handler: &[u8]) -> Vec<u8> {
        [b"\0\0\0\x18ftypisom........moov....hdlr....", handler].concat()
    }

    #[test]
    fn the_format_is_read_from_the_file() {
        assert_eq!(extension_of(b"\x1A\x45\xDF\xA3rest"), Some("webm"));
        assert_eq!(extension_of(&mp4(b"soun")), Some("m4a"));
        assert_eq!(extension_of(&mp4(b"soun....vide")), Some("mp4"));
        for damaged in [&b""[..], b"\0\0\0\x18ftypisom", b"RIFFxxxxWAVE", &[0; 64]] {
            assert_eq!(extension_of(damaged), None);
        }
    }

    #[test]
    fn a_restored_recording_keeps_its_content_under_a_visible_name() {
        let folder = Folder::new("restore");
        let content = mp4(b"vide");
        fs::write(folder.path(NAME), &content).unwrap();
        let found = folder.found();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].bytes, content.len() as u64);
        assert!(found[0].age.is_some());
        let artifact = FileSystemRecovery::new()
            .restore(&folder.0, &found[0])
            .unwrap();
        let target = folder.path("recording-7-1.mp4");
        assert_eq!(artifact.location(), target.to_str().unwrap());
        assert_eq!(fs::read(target).unwrap(), content);
        assert!(folder.found().is_empty());
        assert!(!folder.path(NAME).exists());
    }

    #[test]
    fn restoring_never_replaces_a_recording() {
        let folder = Folder::new("occupied");
        fs::write(folder.path(NAME), mp4(b"soun")).unwrap();
        fs::write(folder.path("recording-7-1.m4a"), b"finished").unwrap();
        let found = folder.found();
        assert!(
            FileSystemRecovery::new()
                .restore(&folder.0, &found[0])
                .is_err()
        );
        assert_eq!(
            fs::read(folder.path("recording-7-1.m4a")).unwrap(),
            b"finished"
        );
        assert!(folder.path(NAME).exists());
    }

    #[test]
    fn a_damaged_file_stays_and_can_be_discarded() {
        let folder = Folder::new("damaged");
        fs::write(folder.path(NAME), b"nothing a player knows").unwrap();
        let found = folder.found();
        let recovery = FileSystemRecovery::new();
        assert_eq!(
            recovery.restore(&folder.0, &found[0]),
            Err(RecoveryError::UnknownFormat)
        );
        assert!(folder.path(NAME).exists());
        assert_eq!(recovery.discard(&folder.0, &found[0]), Ok(()));
        assert!(!folder.path(NAME).exists());
        assert_eq!(recovery.discard(&folder.0, &found[0]), Ok(()));
    }

    #[test]
    fn a_file_in_use_is_neither_listed_nor_touched() {
        let folder = Folder::new("busy");
        fs::write(folder.path(NAME), mp4(b"vide")).unwrap();
        let recording = folder.found().remove(0);
        // What a second Framelet does while it records.
        let writer = StdFileOperations.create_or_hold(&folder.path(NAME));
        assert!(folder.found().is_empty());
        let recovery = FileSystemRecovery::new();
        assert_eq!(
            recovery.restore(&folder.0, &recording),
            Err(RecoveryError::InUse)
        );
        assert_eq!(
            recovery.discard(&folder.0, &recording),
            Err(RecoveryError::InUse)
        );
        drop(writer);
        assert_eq!(folder.found().len(), 1);
    }

    #[test]
    fn a_failed_removal_leaves_only_the_interrupted_file() {
        let folder = Folder::new("rollback");
        fs::write(folder.path(NAME), mp4(b"vide")).unwrap();
        let recording = folder.found().remove(0);
        let control = FaultControl::default();
        control.fail_next(Operation::RemoveFile, Fault::PermissionDenied);
        let operations = FaultyFileOperations::new(control);
        assert_eq!(
            restore(&operations, &folder.0, &recording),
            Err(RecoveryError::Storage(PortError::PermissionDenied))
        );
        assert!(folder.path(NAME).exists());
        assert!(!folder.path("recording-7-1.mp4").exists());
    }

    #[test]
    fn foreign_names_are_rejected() {
        let folder = Folder::new("names");
        for name in [
            "holiday.mp4",
            ".framelet-pending-.part",
            ".framelet-pending-../x.part",
            r".framelet-pending-..\x.part",
            "../.framelet-pending-recording-7-1.part",
        ] {
            let recording = InterruptedRecording {
                file_name: name.into(),
                bytes: 1,
                age: None,
            };
            let recovery = FileSystemRecovery::new();
            assert!(matches!(
                recovery.discard(&folder.0, &recording),
                Err(RecoveryError::Storage(PortError::InvalidInput(_)))
            ));
        }
    }
}
