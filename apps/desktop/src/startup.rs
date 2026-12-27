#![forbid(unsafe_code)]
//! Startup sequence run on a worker thread (roadmap C2): load the settings
//! through the core use case, resolve the output location, then scan it for
//! orphaned temporary files.
//!
//! Pure with respect to adapters: the settings port arrives inside the use
//! case and the recovery scan is injected, so this module names no concrete
//! adapter and its tests run with fakes.

use std::path::PathBuf;

use framelet_core::ports::PortError;
use framelet_core::recovery::InterruptedRecording;
use framelet_core::settings::{OutputDirectory, OutputLocation};
use framelet_core::{RecordingSettingsApplication, SettingsSnapshot};

/// Result of a recovery scan: the interrupted recordings found.
pub type RecoveryScan = Result<Vec<InterruptedRecording>, PortError>;

/// Everything the UI needs after startup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartupReport {
    /// Loaded settings and resolved output location.
    pub snapshot: SettingsSnapshot,
    /// Settings file location, if known; shown to the user, never logged.
    pub settings_file: Option<PathBuf>,
    /// Recovery scan of the output location; `None` when no location exists.
    pub recovery: Option<RecoveryScan>,
}

/// Loads the settings, resolves the output location and scans it.
pub fn run_startup(
    application: &RecordingSettingsApplication,
    platform_default: Option<OutputDirectory>,
    settings_file: Option<PathBuf>,
    scan: impl FnOnce(&OutputDirectory) -> RecoveryScan,
) -> StartupReport {
    let snapshot = application.load(platform_default);
    let recovery = scan_location(&snapshot.output_location, scan);
    StartupReport {
        snapshot,
        settings_file,
        recovery,
    }
}

/// Scans the resolved location, or returns `None` when there is none.
pub fn scan_location(
    location: &OutputLocation,
    scan: impl FnOnce(&OutputDirectory) -> RecoveryScan,
) -> Option<RecoveryScan> {
    location.directory().map(scan)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use framelet_core::contract::fakes::{FakeSettings, Faults, Log};
    use framelet_core::ports::RecordingSettingsPort;
    use framelet_core::settings::RecordingSettings;

    use super::*;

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

    fn application(fake: &FakeSettings) -> RecordingSettingsApplication {
        RecordingSettingsApplication::new(Arc::new(fake.clone()))
    }

    #[test]
    fn scan_uses_stored_directory() {
        let fake = FakeSettings::new(Log::default(), Faults::default());
        fake.save(&RecordingSettings {
            output_directory: Some(directory(STORED)),
            microphone_enabled_by_default: false,
            countdown_enabled: false,
            ..RecordingSettings::default()
        })
        .unwrap();
        let scanned = RefCell::new(None);
        let report = run_startup(
            &application(&fake),
            Some(directory(DEFAULT)),
            None,
            |directory| {
                *scanned.borrow_mut() = Some(directory.clone());
                Ok(Vec::new())
            },
        );
        assert_eq!(scanned.into_inner(), Some(directory(STORED)));
        assert_eq!(report.recovery, Some(Ok(Vec::new())));
    }

    #[test]
    fn scan_failure_is_shown_not_swallowed() {
        let fake = FakeSettings::new(Log::default(), Faults::default());
        let report = run_startup(&application(&fake), Some(directory(DEFAULT)), None, |_| {
            Err(PortError::PermissionDenied)
        });
        assert_eq!(report.recovery, Some(Err(PortError::PermissionDenied)));
    }

    #[test]
    fn no_location_skips_the_scan() {
        let fake = FakeSettings::new(Log::default(), Faults::default());
        let report = run_startup(&application(&fake), None, None, |_| {
            panic!("must not scan without a location")
        });
        assert_eq!(report.recovery, None);
        assert_eq!(report.snapshot.output_location, OutputLocation::Unavailable);
    }
}
