#![forbid(unsafe_code)]
//! Native folder selection (REQ-STOR-04, ADR-0029).
//!
//! Implements the core's [`OutputDirectoryPicker`] with the platform dialog:
//! the common item dialog on Windows and the XDG desktop portal on Linux
//! (falling back to `zenity`). The call blocks until the user answered, so
//! callers use a worker thread.
//!
//! The dialog library does not distinguish "cancelled" from "no dialog could
//! be shown"; both are reported as [`PortError::SelectionCancelled`].

use std::path::{Path, PathBuf};

use framelet_core::ports::{OutputDirectoryPicker, PortError};
use framelet_core::settings::OutputDirectory;

/// Shows the dialog and returns the chosen folder.
type ShowDialog = fn(Option<&Path>) -> Option<PathBuf>;

/// Folder dialog of the operating system or desktop environment.
#[derive(Clone, Copy, Debug)]
pub struct NativeFolderDialog {
    show: ShowDialog,
}

impl NativeFolderDialog {
    /// Creates the picker. Nothing is shown before `pick`.
    #[must_use]
    pub fn new() -> Self {
        Self { show: show_native }
    }
}

impl Default for NativeFolderDialog {
    fn default() -> Self {
        Self::new()
    }
}

fn show_native(start: Option<&Path>) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new().set_title("Speicherort für Aufnahmen wählen");
    match start {
        Some(start) => dialog.set_directory(start),
        None => dialog,
    }
    .pick_folder()
}

/// The deepest part of `directory` that exists: the output folder itself is
/// created only with the first recording, and dialogs ignore missing folders.
fn existing_start(directory: &Path) -> Option<&Path> {
    directory.ancestors().find(|path| path.is_dir())
}

impl OutputDirectoryPicker for NativeFolderDialog {
    fn pick(&self, current: Option<&OutputDirectory>) -> Result<OutputDirectory, PortError> {
        let start = current.and_then(|directory| existing_start(directory.as_path()));
        let chosen = (self.show)(start).ok_or(PortError::SelectionCancelled)?;
        let text = chosen.to_str().ok_or_else(|| {
            PortError::InvalidInput("the chosen folder name is not valid Unicode".into())
        })?;
        OutputDirectory::new(text)
            .map_err(|error| PortError::InvalidInput(format!("unusable folder: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(path: &Path) -> OutputDirectory {
        OutputDirectory::new(path.to_str().unwrap()).unwrap()
    }

    #[test]
    fn chosen_folder_becomes_an_output_directory() {
        let picker = NativeFolderDialog {
            show: |_| Some(std::env::temp_dir()),
        };
        assert_eq!(picker.pick(None), Ok(directory(&std::env::temp_dir())));
    }

    #[test]
    fn cancelling_is_typed() {
        let picker = NativeFolderDialog { show: |_| None };
        assert_eq!(picker.pick(None), Err(PortError::SelectionCancelled));
    }

    #[test]
    fn unusable_answers_are_rejected() {
        let picker = NativeFolderDialog {
            show: |_| Some(PathBuf::from("relative")),
        };
        assert!(matches!(picker.pick(None), Err(PortError::InvalidInput(_))));
    }

    #[test]
    fn dialog_starts_at_the_nearest_existing_folder() {
        let missing = std::env::temp_dir().join("framelet-missing").join("deeper");
        let picker = NativeFolderDialog {
            show: |start| start.map(Path::to_path_buf),
        };
        let picked = picker.pick(Some(&directory(&missing))).unwrap();
        // Compared as paths: Windows reports its temporary folder with a
        // trailing separator, `ancestors` returns it without one.
        assert_eq!(picked.as_path(), std::env::temp_dir());
    }
}
