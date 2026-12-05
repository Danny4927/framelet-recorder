#![forbid(unsafe_code)]
//! Settings use case: load the recording settings through the
//! [`RecordingSettingsPort`] and resolve the output location (roadmap C2,
//! ADR-0023).
//!
//! The use case coordinates; the "no stored directory means platform
//! default" rule lives on [`RecordingSettings::output_location`]. Loading
//! blocks on the port, so inbound adapters call it from a worker thread.

use std::sync::Arc;

use crate::ports::RecordingSettingsPort;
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

/// Application service for loading recording settings.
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
    fn load_calls_the_port_exactly_once_and_never_saves() {
        let (application, _, log) = application();
        let _ = application.load(None);
        assert_eq!(log.entries(), vec!["settings.load".to_owned()]);
    }
}
