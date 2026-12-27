#![forbid(unsafe_code)]
//! Settings use case: load the recording settings through the
//! [`RecordingSettingsPort`] and resolve the output location (roadmap C2,
//! ADR-0023).
//!
//! The use case coordinates; the "no stored directory means platform
//! default" rule lives on [`RecordingSettings::output_location`]. Every call
//! blocks on a port, so inbound adapters call it from a worker thread.

use std::fmt;
use std::sync::Arc;

use crate::ports::{OutputDirectoryPicker, PortError, RecordingSettingsPort};
use crate::settings::{OutputDirectory, OutputLocation, RecordingSettings, SettingsError};

/// The settings in effect after loading, with the resolved output location
/// and the problem the user must be shown, if any.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsSnapshot {
    /// Settings to use (defaults when nothing usable is stored).
    pub settings: RecordingSettings,
    /// Where recordings go.
    pub output_location: OutputLocation,
    /// Why stored settings were not used; `None` when they were used or
    /// nothing is stored yet.
    pub problem: Option<SettingsError>,
}

/// Why choosing an output directory changed nothing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChooseDirectoryError {
    /// The dialog was cancelled or failed.
    Picker(PortError),
    /// The chosen directory could not be saved.
    Settings(SettingsError),
}

impl fmt::Display for ChooseDirectoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Picker(error) => write!(f, "no directory chosen: {error}"),
            Self::Settings(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ChooseDirectoryError {}

/// Application service for loading and changing recording settings.
#[derive(Clone)]
pub struct RecordingSettingsApplication {
    settings: Arc<dyn RecordingSettingsPort>,
}

impl RecordingSettingsApplication {
    /// Creates the use case over a settings port.
    #[must_use]
    pub fn new(settings: Arc<dyn RecordingSettingsPort>) -> Self {
        Self { settings }
    }

    /// Loads the settings once and resolves the output location against the
    /// platform default directory. Never writes.
    #[must_use]
    pub fn load(&self, platform_default: Option<OutputDirectory>) -> SettingsSnapshot {
        let loaded = self.settings.load();
        let problem = loaded.error().copied();
        let output_location = loaded.settings.output_location(platform_default);
        SettingsSnapshot {
            settings: loaded.settings,
            output_location,
            problem,
        }
    }

    /// Applies `change` to the currently stored settings and saves the result.
    ///
    /// On failure the previously stored settings stay in effect. When the
    /// stored settings are unusable, the change is applied to the defaults and
    /// replaces them: saving is always an explicit user action.
    pub fn update(
        &self,
        platform_default: Option<OutputDirectory>,
        change: impl FnOnce(&mut RecordingSettings),
    ) -> Result<SettingsSnapshot, SettingsError> {
        let mut settings = self.settings.load().settings;
        change(&mut settings);
        self.settings.save(&settings)?;
        let output_location = settings.output_location(platform_default);
        Ok(SettingsSnapshot {
            settings,
            output_location,
            problem: None,
        })
    }

    /// Lets the user pick an output directory and saves it (REQ-STOR-04).
    ///
    /// Cancelling the dialog keeps the previous directory and writes nothing.
    pub fn choose_output_directory(
        &self,
        picker: &dyn OutputDirectoryPicker,
        platform_default: Option<OutputDirectory>,
    ) -> Result<SettingsSnapshot, ChooseDirectoryError> {
        let current = self.load(platform_default.clone()).output_location;
        let chosen = picker
            .pick(current.directory())
            .map_err(ChooseDirectoryError::Picker)?;
        self.update(platform_default, |settings| {
            settings.output_directory = Some(chosen);
        })
        .map_err(ChooseDirectoryError::Settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::fakes::{FakeSettings, Faults, Log};

    #[cfg(unix)]
    const DEFAULT: &str = "/home/user/Videos/Framelet";
    #[cfg(windows)]
    const DEFAULT: &str = r"C:\Users\user\Videos\Framelet";
    #[cfg(unix)]
    const STORED: &str = "/srv/recordings";
    #[cfg(windows)]
    const STORED: &str = r"D:\recordings";

    fn directory(value: &str) -> OutputDirectory {
        OutputDirectory::new(value).unwrap()
    }

    fn application() -> (RecordingSettingsApplication, FakeSettings, Log) {
        let log = Log::default();
        let fake = FakeSettings::new(log.clone(), Faults::default());
        (
            RecordingSettingsApplication::new(Arc::new(fake.clone())),
            fake,
            log,
        )
    }

    #[test]
    fn load_reports_no_problem_when_nothing_is_stored() {
        let (application, _, _) = application();
        let snapshot = application.load(Some(directory(DEFAULT)));
        assert_eq!(snapshot.problem, None);
        assert_eq!(snapshot.settings, RecordingSettings::default());
        assert_eq!(
            snapshot.output_location,
            OutputLocation::PlatformDefault(directory(DEFAULT))
        );
    }

    #[test]
    fn load_surfaces_unusable_settings_error_with_defaults() {
        let (application, fake, _) = application();
        fake.store_unusable();
        let snapshot = application.load(Some(directory(DEFAULT)));
        assert_eq!(
            snapshot.problem,
            Some(SettingsError::Malformed { line: None })
        );
        assert_eq!(snapshot.settings, RecordingSettings::default());
        assert_eq!(
            snapshot.output_location,
            OutputLocation::PlatformDefault(directory(DEFAULT))
        );
    }

    #[test]
    fn load_uses_stored_directory_over_platform_default() {
        let (application, fake, _) = application();
        let stored = RecordingSettings {
            output_directory: Some(directory(STORED)),
            microphone_enabled_by_default: true,
            countdown_enabled: false,
            ..RecordingSettings::default()
        };
        fake.save(&stored).unwrap();
        let snapshot = application.load(Some(directory(DEFAULT)));
        assert_eq!(snapshot.problem, None);
        assert_eq!(snapshot.settings, stored);
        assert_eq!(
            snapshot.output_location,
            OutputLocation::Chosen(directory(STORED))
        );
    }

    #[test]
    fn choose_directory_errors_name_their_cause() {
        let picker = ChooseDirectoryError::Picker(PortError::SelectionCancelled);
        assert!(picker.to_string().contains("no directory chosen"));
        assert!(
            picker
                .to_string()
                .contains(&PortError::SelectionCancelled.to_string())
        );
        let settings = SettingsError::LocationUnavailable;
        assert_eq!(
            ChooseDirectoryError::Settings(settings).to_string(),
            settings.to_string()
        );
    }

    struct ScriptedPicker(Result<OutputDirectory, PortError>);

    impl OutputDirectoryPicker for ScriptedPicker {
        fn pick(&self, current: Option<&OutputDirectory>) -> Result<OutputDirectory, PortError> {
            assert_eq!(current, Some(&directory(DEFAULT)));
            self.0.clone()
        }
    }

    #[test]
    fn update_saves_the_change_and_keeps_other_settings() {
        let (application, fake, _) = application();
        fake.save(&RecordingSettings {
            output_directory: Some(directory(STORED)),
            microphone_enabled_by_default: true,
            countdown_enabled: true,
            ..RecordingSettings::default()
        })
        .unwrap();
        let snapshot = application
            .update(None, |settings| settings.countdown_enabled = false)
            .unwrap();
        assert_eq!(
            snapshot.settings,
            RecordingSettings {
                output_directory: Some(directory(STORED)),
                microphone_enabled_by_default: true,
                countdown_enabled: false,
                ..RecordingSettings::default()
            }
        );
        assert_eq!(application.load(None), snapshot);
    }

    #[test]
    fn failed_update_reports_the_error_and_keeps_previous_settings() {
        let log = Log::default();
        let faults = Faults::default();
        let fake = FakeSettings::new(log, faults.clone());
        let application = RecordingSettingsApplication::new(Arc::new(fake));
        faults.add("settings.save");
        let before = application.load(None);
        assert!(matches!(
            application.update(None, |settings| settings.countdown_enabled = false),
            Err(SettingsError::WriteFailed(_))
        ));
        assert_eq!(application.load(None), before);
    }

    #[test]
    fn chosen_directory_is_saved_and_resolved() {
        let (application, _, _) = application();
        let picker = ScriptedPicker(Ok(directory(STORED)));
        let snapshot = application
            .choose_output_directory(&picker, Some(directory(DEFAULT)))
            .unwrap();
        assert_eq!(
            snapshot.output_location,
            OutputLocation::Chosen(directory(STORED))
        );
        assert_eq!(application.load(Some(directory(DEFAULT))), snapshot);
    }

    #[test]
    fn cancelled_dialog_keeps_the_previous_directory_and_writes_nothing() {
        let (application, _, log) = application();
        let picker = ScriptedPicker(Err(PortError::SelectionCancelled));
        assert_eq!(
            application.choose_output_directory(&picker, Some(directory(DEFAULT))),
            Err(ChooseDirectoryError::Picker(PortError::SelectionCancelled))
        );
        assert_eq!(log.entries(), vec!["settings.load".to_owned()]);
    }

    #[test]
    fn load_calls_the_port_exactly_once_and_never_saves() {
        let (application, _, log) = application();
        let _ = application.load(None);
        assert_eq!(log.entries(), vec!["settings.load".to_owned()]);
    }
}
