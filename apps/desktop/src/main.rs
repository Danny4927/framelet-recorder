#![deny(unsafe_code)]
#![allow(missing_docs)]

slint::include_modules!();

mod clock;
mod recorder;
mod recorder_view;
mod settings_view;
mod startup;
mod ui;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use framelet_capture_api::SourceDescriptor;
use framelet_capture_audio::MicrophoneCapture;
use framelet_core::ports::{
    LoadedSettings, MicrophoneCapturePort, MonotonicClock, PortError, RecordingEventPublisher,
    RecordingSettings, RecordingSettingsPort,
};
use framelet_core::settings::{OutputDirectory, SettingsError};
use framelet_core::{RecordingId, RecordingPorts, RecordingSettingsApplication};
use framelet_folder_dialog::NativeFolderDialog;
use framelet_media_wav::WavMediaPipeline;
use framelet_settings::TomlSettingsFile;
use framelet_storage::{FileSystemRecordingStorage, RecordingFileExtension};

use crate::clock::ProcessClock;
use crate::recorder::{Recorder, RecordingBackend};
use crate::startup::RecoveryScan;
use crate::ui::{SettingsServices, SharedUiState};

/// Builds the concrete adapters of each recording. One clock is shared by the
/// capture and media adapters, so their timestamps are comparable (ADR-0026).
struct DesktopBackend {
    clock: Arc<dyn MonotonicClock>,
}

impl RecordingBackend for DesktopBackend {
    fn microphones(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        MicrophoneCapture::new(Arc::clone(&self.clock)).list_sources()
    }

    fn ports(
        &mut self,
        directory: &OutputDirectory,
        events: Box<dyn RecordingEventPublisher>,
    ) -> Result<RecordingPorts, PortError> {
        let extension = RecordingFileExtension::new(framelet_media_wav::FILE_EXTENSION)?;
        let storage =
            FileSystemRecordingStorage::new(directory.as_path())?.with_extension(extension);
        Ok(RecordingPorts {
            storage: Box::new(storage),
            media: Box::new(WavMediaPipeline::new(Arc::clone(&self.clock))),
            // Later roadmap phases; the core reports them as unavailable.
            screen: None,
            camera: None,
            microphone: Some(Box::new(MicrophoneCapture::new(Arc::clone(&self.clock)))),
            events,
        })
    }

    fn next_id(&mut self) -> RecordingId {
        clock::recording_id_now()
    }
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

/// Orphan scan of an output directory. The scan is a storage maintenance
/// operation outside the recording ports (arc42 §11).
fn scan_recovery(directory: &Path) -> RecoveryScan {
    FileSystemRecordingStorage::new(directory.to_path_buf())?.find_orphaned_temporary_files()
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

    window.set_status_message("Einstellungen werden geladen.".into());

    let state = SharedUiState::default();
    let (settings, settings_file) = compose_settings(TomlSettingsFile::from_environment());
    let services = SettingsServices {
        application: RecordingSettingsApplication::new(settings),
        settings_file,
        picker: Arc::new(NativeFolderDialog::new()),
        platform_default: framelet_settings::default_output_directory,
        scan: scan_recovery,
    };
    ui::connect_settings(&window, &state, &services);

    let clock: Arc<dyn MonotonicClock> = Arc::new(ProcessClock::start());
    let recorder = Recorder::spawn(
        Box::new(DesktopBackend {
            clock: Arc::clone(&clock),
        }),
        clock,
        ui::recorder_publisher(&window, &state),
    )
    .map(Rc::new)
    .map_err(|error| slint::PlatformError::OtherError(Box::new(error)))?;
    ui::connect_recorder(&window, &state, &recorder);

    ui::start_startup(&window, &state, &services);

    let result = window.run();
    // Whatever ended the event loop, an active recording is finalized before
    // the process exits.
    recorder.finish();
    result
}

#[cfg(test)]
mod tests {
    use std::fs;

    use framelet_core::settings::{OutputLocation, SettingsOrigin};

    use super::*;
    use crate::settings_view::StartupView;
    use crate::startup::run_startup;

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
