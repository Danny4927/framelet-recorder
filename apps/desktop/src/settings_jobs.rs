#![forbid(unsafe_code)]
//! Blocking settings jobs behind the window's controls. They run on worker
//! threads and return finished texts, so they are testable with fake ports
//! and without a window.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use framelet_core::ports::{OutputDirectoryPicker, PortError};
use framelet_core::settings::{OutputDirectory, OutputLocation};
use framelet_core::{ChooseDirectoryError, RecordingSettingsApplication};

use crate::settings_view::{choose_directory_message, settings_error_message};
use crate::startup::{RecoveryScan, scan_location};

/// Everything the settings workers need; injected by the composition root.
#[derive(Clone)]
pub struct SettingsServices {
    pub application: RecordingSettingsApplication,
    pub settings_file: Option<PathBuf>,
    pub picker: Arc<dyn OutputDirectoryPicker>,
    /// Platform default output directory; reads the environment and disk.
    pub platform_default: fn() -> Option<OutputDirectory>,
    /// Orphan scan of a directory.
    pub scan: fn(&Path) -> RecoveryScan,
}

/// Result of a folder choice.
#[derive(Debug, Eq, PartialEq)]
pub enum FolderChoice {
    /// Saved; the new folder was scanned for orphaned files.
    Changed {
        location: OutputLocation,
        recovery: Option<RecoveryScan>,
    },
    /// Dismissed; the text is information, not an error.
    Unchanged(String),
    /// Not usable or not saved; the previous folder stays in effect.
    Failed(String),
}

/// Asks for a folder and saves it. Blocks until the user answered.
pub fn choose_folder(services: &SettingsServices) -> FolderChoice {
    let result = services
        .application
        .choose_output_directory(&*services.picker, (services.platform_default)());
    match result {
        Ok(snapshot) => FolderChoice::Changed {
            recovery: scan_location(&snapshot.output_location, services.scan),
            location: snapshot.output_location,
        },
        Err(error) => {
            let message = choose_directory_message(&error, services.settings_file.as_deref());
            if error == ChooseDirectoryError::Picker(PortError::SelectionCancelled) {
                FolderChoice::Unchanged(message)
            } else {
                FolderChoice::Failed(message)
            }
        }
    }
}

/// Saves the countdown choice; returns the message to show, empty on success.
pub fn save_countdown(services: &SettingsServices, enabled: bool) -> String {
    let result = services
        .application
        .update((services.platform_default)(), |settings| {
            settings.countdown_enabled = enabled;
        });
    match result {
        Ok(_) => String::new(),
        Err(error) => format!(
            "Die Countdown-Auswahl gilt nur bis zum Beenden. {}",
            settings_error_message(&error, services.settings_file.as_deref())
        ),
    }
}

#[cfg(test)]
mod tests {
    use framelet_core::contract::fakes::{FakeSettings, Faults, Log};
    use framelet_core::ports::RecordingSettingsPort;

    use super::*;

    const DEFAULT: &str = if cfg!(windows) {
        r"C:\Videos"
    } else {
        "/videos"
    };
    const CHOSEN: &str = if cfg!(windows) { r"D:\new" } else { "/new" };

    fn directory(path: &str) -> OutputDirectory {
        OutputDirectory::new(path).unwrap()
    }

    struct FakeDialog(Result<OutputDirectory, PortError>);

    impl OutputDirectoryPicker for FakeDialog {
        fn pick(&self, _current: Option<&OutputDirectory>) -> Result<OutputDirectory, PortError> {
            self.0.clone()
        }
    }

    fn services(
        answer: Result<OutputDirectory, PortError>,
        faults: &Faults,
    ) -> (SettingsServices, FakeSettings) {
        let fake = FakeSettings::new(Log::default(), faults.clone());
        let services = SettingsServices {
            application: RecordingSettingsApplication::new(Arc::new(fake.clone())),
            settings_file: None,
            picker: Arc::new(FakeDialog(answer)),
            platform_default: || Some(directory(DEFAULT)),
            scan: |path| Ok(vec![path.join("left.part")]),
        };
        (services, fake)
    }

    #[test]
    fn chosen_folder_is_saved_and_scanned() {
        let (services, fake) = services(Ok(directory(CHOSEN)), &Faults::default());
        assert_eq!(
            choose_folder(&services),
            FolderChoice::Changed {
                location: OutputLocation::Chosen(directory(CHOSEN)),
                recovery: Some(Ok(vec![Path::new(CHOSEN).join("left.part")])),
            }
        );
        assert_eq!(
            fake.load().settings.output_directory,
            Some(directory(CHOSEN))
        );
    }

    #[test]
    fn cancelled_dialog_keeps_the_folder_and_writes_nothing() {
        let (services, fake) = services(Err(PortError::SelectionCancelled), &Faults::default());
        assert!(matches!(
            choose_folder(&services),
            FolderChoice::Unchanged(message) if message.contains("unverändert")
        ));
        assert_eq!(fake.stored_bytes(), None);
    }

    #[test]
    fn unusable_folder_and_failed_save_are_errors_that_change_nothing() {
        let faults = Faults::default();
        let (unusable, fake) = services(Err(PortError::InvalidInput("x".into())), &faults);
        assert!(matches!(choose_folder(&unusable), FolderChoice::Failed(_)));
        assert_eq!(fake.stored_bytes(), None);

        let (unwritable, fake) = services(Ok(directory(CHOSEN)), &faults);
        faults.add("settings.save");
        assert!(matches!(
            choose_folder(&unwritable),
            FolderChoice::Failed(message) if message.contains("unverändert")
        ));
        assert_eq!(fake.stored_bytes(), None);
    }

    #[test]
    fn countdown_choice_is_saved_and_a_failure_is_explained() {
        let faults = Faults::default();
        let (services, fake) = services(Err(PortError::SelectionCancelled), &faults);
        for enabled in [false, true] {
            assert_eq!(save_countdown(&services, enabled), "");
            assert_eq!(fake.load().settings.countdown_enabled, enabled);
        }
        faults.add("settings.save");
        let message = save_countdown(&services, false);
        assert!(message.contains("nur bis zum Beenden"), "{message}");
        assert!(fake.load().settings.countdown_enabled);
    }
}
