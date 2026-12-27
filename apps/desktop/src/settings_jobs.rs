#![forbid(unsafe_code)]
//! Blocking settings jobs behind the window's controls. They run on worker
//! threads and return finished texts, so they are testable with fake ports
//! and without a window.

use std::path::PathBuf;
use std::sync::Arc;

use framelet_core::ports::{OutputDirectoryPicker, PortError};
use framelet_core::recovery::InterruptedRecording;
use framelet_core::settings::{OutputDirectory, OutputLocation, RecordingSettings};
use framelet_core::{ChooseDirectoryError, RecordingSettingsApplication, RecoveryApplication};

use crate::recorder_view::Tone;
use crate::settings_view::{
    choose_directory_message, discarded_message, restored_message, settings_error_message,
};
use crate::startup::{RecoveryScan, scan_location};

/// Everything the settings workers need; injected by the composition root.
#[derive(Clone)]
pub struct SettingsServices {
    pub application: RecordingSettingsApplication,
    pub settings_file: Option<PathBuf>,
    pub picker: Arc<dyn OutputDirectoryPicker>,
    /// Platform default output directory; reads the environment and disk.
    pub platform_default: fn() -> Option<OutputDirectory>,
    /// Interrupted recordings.
    pub recovery: RecoveryApplication,
}

impl SettingsServices {
    /// Looks for interrupted recordings in the location, if there is one.
    pub fn scan(&self, location: &OutputLocation) -> Option<RecoveryScan> {
        scan_location(location, |directory| self.recovery.find(directory))
    }
}

/// What the user wants to do with an interrupted recording.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryChoice {
    Restore,
    /// Delete for good; the window has asked for confirmation.
    Discard,
}

/// Carries out the choice. Returns the message to show and what is left.
pub fn recover(
    services: &SettingsServices,
    directory: &OutputDirectory,
    recording: &InterruptedRecording,
    choice: RecoveryChoice,
) -> (String, Tone, RecoveryScan) {
    let (message, tone) = match choice {
        RecoveryChoice::Restore => {
            restored_message(&services.recovery.restore(directory, recording))
        }
        RecoveryChoice::Discard => {
            discarded_message(&services.recovery.discard(directory, recording))
        }
    };
    (message, tone, services.recovery.find(directory))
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
            recovery: services.scan(&snapshot.output_location),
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

/// Saves changed preferences; returns the message to show, empty on success.
pub fn save_preferences(
    services: &SettingsServices,
    change: impl FnOnce(&mut RecordingSettings),
) -> String {
    let result = services
        .application
        .update((services.platform_default)(), change);
    match result {
        Ok(_) => String::new(),
        Err(error) => format!(
            "Die geänderte Einstellung gilt nur bis zum Beenden. {}",
            settings_error_message(&error, services.settings_file.as_deref())
        ),
    }
}

#[cfg(test)]
mod tests {
    use framelet_core::contract::fakes::{FakeRecovery, FakeSettings, Faults, Log};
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
            recovery: RecoveryApplication::new(Arc::new(FakeRecovery::new(
                Log::default(),
                faults.clone(),
            ))),
        };
        (services, fake)
    }

    #[test]
    fn chosen_folder_is_saved_and_scanned() {
        let (services, fake) = services(Ok(directory(CHOSEN)), &Faults::default());
        match choose_folder(&services) {
            FolderChoice::Changed {
                location,
                recovery: Some(Ok(found)),
            } => {
                assert_eq!(location, OutputLocation::Chosen(directory(CHOSEN)));
                assert_eq!(found.len(), 1);
            }
            other => panic!("unexpected {other:?}"),
        }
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
    fn a_preference_is_saved_and_a_failure_is_explained() {
        let faults = Faults::default();
        let (services, fake) = services(Err(PortError::SelectionCancelled), &faults);
        for enabled in [false, true] {
            assert_eq!(
                save_preferences(&services, |settings| settings.countdown_enabled = enabled),
                ""
            );
            assert_eq!(fake.load().settings.countdown_enabled, enabled);
        }
        faults.add("settings.save");
        let message = save_preferences(&services, |settings| settings.countdown_enabled = false);
        assert!(message.contains("nur bis zum Beenden"), "{message}");
        assert!(fake.load().settings.countdown_enabled);
    }

    #[test]
    fn an_interrupted_recording_is_restored_or_discarded_and_the_folder_checked_again() {
        let faults = Faults::default();
        let (services, _) = services(Err(PortError::SelectionCancelled), &faults);
        let folder = directory(CHOSEN);
        let recording = services.recovery.find(&folder).unwrap().remove(0);
        for (choice, call, text) in [
            (RecoveryChoice::Restore, "recovery.restore", "restored.mp4"),
            (RecoveryChoice::Discard, "recovery.discard", "gelöscht"),
        ] {
            let (message, tone, scan) = recover(&services, &folder, &recording, choice);
            assert!(message.contains(text), "{message}");
            assert_ne!(tone, Tone::Error);
            assert_eq!(scan.unwrap().len(), 1);
            faults.add(call);
            let (message, tone, _) = recover(&services, &folder, &recording, choice);
            assert!(message.contains("anderes Programm"), "{message}");
            assert_eq!(tone, Tone::Error);
        }
    }
}
