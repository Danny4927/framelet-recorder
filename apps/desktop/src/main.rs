#![deny(unsafe_code)]
#![allow(missing_docs)]

slint::include_modules!();

mod settings_view;
mod startup;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use framelet_core::RecordingSettingsApplication;
use framelet_core::ports::{LoadedSettings, RecordingSettings, RecordingSettingsPort};
use framelet_core::settings::{OutputDirectory, OutputLocation, SettingsError};
use framelet_settings::TomlSettingsFile;
use framelet_storage::FileSystemRecordingStorage;

use crate::settings_view::{RecoveryView, StartupView};
use crate::startup::{RecoveryScan, StartupReport, run_startup, scan_location};

/// Resolved output location. Written and read only on the UI thread (the
/// mutex only makes it `Send` for `invoke_from_event_loop`); the re-scan never
/// reads the displayed string.
type SharedLocation = Arc<Mutex<Option<OutputLocation>>>;

const DEFAULT_OUTPUT_DIRECTORY: &str = "Framelet";

/// Platform default output directory, if the environment names a base.
///
/// Known limitation (arc42 §11): this is not a standard-conformant lookup of
/// the user's Videos folder (REQ-STOR-06).
fn default_output_directory() -> Option<OutputDirectory> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_VIDEOS_DIR").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Videos")))?;
    let path = base.join(DEFAULT_OUTPUT_DIRECTORY);
    OutputDirectory::new(path.to_str()?).ok()
}

/// Settings port used when the settings location cannot be determined:
/// loads defaults with the error and refuses to save.
struct UnavailableSettings(SettingsError);

impl RecordingSettingsPort for UnavailableSettings {
    fn load(&self) -> LoadedSettings {
        LoadedSettings::defaults_after_error(self.0)
    }

    fn save(&self, _settings: &RecordingSettings) -> Result<(), SettingsError> {
        Err(self.0)
    }
}

/// Chooses the settings adapter and returns the settings file path to show.
fn compose_settings(
    file: Result<TomlSettingsFile, SettingsError>,
) -> (Arc<dyn RecordingSettingsPort>, Option<PathBuf>) {
    match file {
        Ok(file) => {
            let path = file.path().to_path_buf();
            (Arc::new(file), Some(path))
        }
        Err(error) => (Arc::new(UnavailableSettings(error)), None),
    }
}

/// Composition root use of the storage adapter: only the orphan scan for now.
///
/// Known debt (arc42 §11): the scan calls the concrete adapter rather than a
/// core port. When recording is wired (roadmap Phase C) the adapters go into
/// `RecordingPorts` unchanged (ADR-0021).
fn scan_recovery(directory: &Path) -> RecoveryScan {
    FileSystemRecordingStorage::new(directory.to_path_buf())?.find_orphaned_temporary_files()
}

fn apply_startup_view(window: &MainWindow, view: &StartupView) {
    window.set_output_directory(view.output_directory.as_str().into());
    window.set_output_origin(view.output_origin.as_str().into());
    window.set_settings_message(view.settings_message.as_str().into());
    window.set_recovery_enabled(view.recovery_enabled);
    window.set_recovery_message(view.recovery_message.as_str().into());
    window.set_status_message(view.status_message.as_str().into());
}

fn apply_recovery_view(window: &MainWindow, view: &RecoveryView) {
    window.set_recovery_message(view.message.as_str().into());
    window.set_status_message(view.status.as_str().into());
    window.set_recovery_enabled(view.enabled);
}

fn start_startup_worker(
    window: &MainWindow,
    application: RecordingSettingsApplication,
    settings_file: Option<PathBuf>,
    location: SharedLocation,
) {
    let weak = window.as_weak();
    std::thread::spawn(move || {
        let report: StartupReport = run_startup(
            &application,
            default_output_directory(),
            settings_file,
            scan_recovery,
        );
        let _ = slint::invoke_from_event_loop(move || {
            *location.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(report.snapshot.output_location.clone());
            if let Some(window) = weak.upgrade() {
                apply_startup_view(&window, &StartupView::from(&report));
            }
        });
    });
}

#[cfg(windows)]
fn apply_native_title_bar(window: &MainWindow) {
    use std::time::Duration;

    use slint::winit_030::{WinitWindowAccessor, winit};
    use winit::platform::windows::{Color, WindowExtWindows};

    let window_weak = window.as_weak();

    // Winit exposes the native window only while its event loop is active.
    // Schedule the styling after the first window has been created.
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = window_weak.upgrade() {
            let _ = window.window().with_winit_window(|native_window| {
                native_window.set_title_background_color(Some(Color::from_rgb(16, 20, 28)));
                native_window.set_title_text_color(Color::from_rgb(243, 244, 246));
                native_window.set_border_color(Some(Color::from_rgb(16, 20, 28)));
            });
        }
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let window = MainWindow::new()?;

    #[cfg(windows)]
    apply_native_title_bar(&window);

    window.set_recovery_enabled(false);
    window.set_status_message(
        "Einstellungen werden geladen; Aufnahme-Backend noch nicht verfügbar.".into(),
    );

    let (settings, settings_file) = compose_settings(TomlSettingsFile::from_environment());
    let application = RecordingSettingsApplication::new(settings);
    let location: SharedLocation = Arc::default();

    {
        let weak = window.as_weak();
        let location = Arc::clone(&location);
        window.on_scan_recovery(move || {
            let resolved = location
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let Some(resolved) = resolved else {
                return;
            };
            if let Some(window) = weak.upgrade() {
                window.set_recovery_enabled(false);
                window.set_recovery_message("Prüfung läuft …".into());
            }
            let weak = weak.clone();
            std::thread::spawn(move || {
                let result = scan_location(&resolved, scan_recovery);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(window) = weak.upgrade() {
                        apply_recovery_view(&window, &RecoveryView::from(result.as_ref()));
                    }
                });
            });
        });
    }

    start_startup_worker(&window, application, settings_file, location);

    window.run()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use framelet_core::settings::SettingsOrigin;

    use super::*;

    fn temporary_directory(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("framelet-desktop-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn platform_default() -> OutputDirectory {
        OutputDirectory::new(if cfg!(windows) {
            r"C:\Videos\Framelet"
        } else {
            "/home/user/Videos/Framelet"
        })
        .unwrap()
    }

    #[test]
    fn malformed_real_settings_file_shows_line_and_uses_platform_default() {
        let directory = temporary_directory("malformed");
        let path = directory.join("settings.toml");
        let content = b"schema_version = 1\noutput_directory = [\n";
        fs::write(&path, content).unwrap();

        let (port, file) = compose_settings(Ok(TomlSettingsFile::new(path.clone())));
        let application = RecordingSettingsApplication::new(port);
        let mut scanned = None;
        let report = run_startup(&application, Some(platform_default()), file, |dir| {
            scanned = Some(dir.to_path_buf());
            Ok(Vec::new())
        });
        let view = StartupView::from(&report);

        assert!(matches!(
            report.snapshot.problem,
            Some(SettingsError::Malformed { line: Some(_) })
        ));
        assert!(
            view.settings_message.contains("Zeile"),
            "{}",
            view.settings_message
        );
        assert!(
            view.settings_message
                .contains(&path.to_string_lossy().into_owned())
        );
        assert_eq!(
            report.snapshot.output_location,
            OutputLocation::PlatformDefault(platform_default())
        );
        assert_eq!(scanned, Some(platform_default().as_path().to_path_buf()));
        assert_eq!(fs::read(&path).unwrap(), content);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn missing_location_yields_defaults_and_location_error() {
        let (port, file) = compose_settings(Err(SettingsError::LocationUnavailable));
        assert_eq!(file, None);
        let loaded = port.load();
        assert_eq!(loaded.settings, RecordingSettings::default());
        assert_eq!(
            loaded.origin,
            SettingsOrigin::DefaultsAfterError(SettingsError::LocationUnavailable)
        );
        assert_eq!(
            port.save(&RecordingSettings::default()),
            Err(SettingsError::LocationUnavailable)
        );
        let report = run_startup(
            &RecordingSettingsApplication::new(port),
            Some(platform_default()),
            file,
            |_| Ok(Vec::new()),
        );
        let view = StartupView::from(&report);
        assert!(view.settings_message.contains("nicht ermittelt"));
        assert!(view.recovery_enabled);
    }
}
