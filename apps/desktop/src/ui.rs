#![forbid(unsafe_code)]
//! Connects the main window to the settings use case and the recorder worker.
//!
//! Runs on the UI thread and only forwards: every blocking call happens on a
//! worker, results come back through the event loop.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use framelet_capture_api::SourceDescriptor;
use framelet_core::ports::{OutputDirectoryPicker, PortError, SelectedSource};
use framelet_core::settings::{OutputDirectory, OutputLocation};
use framelet_core::{ChooseDirectoryError, RecordingSettingsApplication};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, VecModel, Weak};

use crate::MainWindow;
use crate::recorder::{Recorder, RecorderCommand, RecorderStatus, RecorderUpdate};
use crate::recorder_view::{RecorderView, microphone_names, microphones_message, selected_index};
use crate::settings_view::{
    RecoveryView, StartupView, choose_directory_message, location_texts, settings_error_message,
};
use crate::startup::{RecoveryScan, run_startup, scan_location};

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

/// Values behind the displayed texts. Used only on the UI thread; the mutex
/// makes it `Send` for `invoke_from_event_loop`.
#[derive(Default)]
struct UiState {
    location: Option<OutputLocation>,
    microphones: Vec<SourceDescriptor>,
    selected: Option<String>,
}

#[derive(Clone, Default)]
pub struct SharedUiState(Arc<Mutex<UiState>>);

impl SharedUiState {
    fn lock(&self) -> MutexGuard<'_, UiState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs `job` on a worker thread and `done` with its result on the UI thread.
/// Returns false when no thread could be started.
fn spawn_job<T: Send + 'static>(
    window: &Weak<MainWindow>,
    job: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&MainWindow, T) + Send + 'static,
) {
    let weak = window.clone();
    let started = std::thread::Builder::new()
        .name("framelet-job".into())
        .spawn(move || {
            let result = job();
            // Fails only when the event loop has ended; nothing to show then.
            let _ = weak.upgrade_in_event_loop(move |window| done(&window, result));
        });
    if started.is_err()
        && let Some(window) = window.upgrade()
    {
        window.set_status_message(
            "Der Vorgang konnte nicht gestartet werden; das System ist ausgelastet.".into(),
        );
    }
}

/// Handles recorder updates; called on the recorder worker.
pub fn recorder_publisher(
    window: &MainWindow,
    state: &SharedUiState,
) -> Box<dyn Fn(RecorderUpdate) + Send> {
    let weak = window.as_weak();
    let state = state.clone();
    Box::new(move |update| {
        let state = state.clone();
        let _ = weak.upgrade_in_event_loop(move |window| match update {
            RecorderUpdate::Microphones(result) => apply_microphones(&window, &state, result),
            RecorderUpdate::Status(status) => apply_status(&window, &status),
            RecorderUpdate::ShutDown { clean: true } => {
                // Ends `MainWindow::run` when the window is hidden.
                let _ = window.hide();
            }
            RecorderUpdate::ShutDown { clean: false } => window.set_status_message(
                "Die Aufnahme wurde nicht gespeichert. Schließe das Fenster erneut, um Framelet \
                 zu beenden."
                    .into(),
            ),
        });
    })
}

fn apply_status(window: &MainWindow, status: &RecorderStatus) {
    let view = RecorderView::from(status);
    if !matches!(view.phase, "recording" | "paused") {
        window.set_confirm_discard(false);
    }
    window.set_phase(view.phase.into());
    window.set_headline(view.headline.into());
    window.set_result_message(view.message.into());
    window.set_result_tone(view.tone.name().into());
}

fn apply_microphones(
    window: &MainWindow,
    state: &SharedUiState,
    result: Result<Vec<SourceDescriptor>, PortError>,
) {
    window.set_microphone_message(microphones_message(&result).into());
    let sources = result.unwrap_or_default();
    let mut state = state.lock();
    let index = selected_index(&sources, state.selected.as_deref());
    let names: Vec<SharedString> = microphone_names(&sources)
        .into_iter()
        .map(SharedString::from)
        .collect();
    state.selected = index
        .and_then(|index| sources.get(index))
        .map(|source| source.id.as_str().to_owned());
    state.microphones = sources;
    window.set_microphones(ModelRc::new(VecModel::from(names)));
    window.set_microphone_index(
        index
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(-1),
    );
    window.set_microphones_busy(false);
}

fn apply_location(window: &MainWindow, state: &SharedUiState, location: OutputLocation) {
    let (directory, origin) = location_texts(&location);
    window.set_output_directory(directory.into());
    window.set_output_origin(origin.into());
    state.lock().location = Some(location);
}

fn apply_recovery(window: &MainWindow, scan: Option<&RecoveryScan>) {
    let view = RecoveryView::from(scan);
    window.set_recovery_message(view.message.into());
    window.set_status_message(view.status.into());
    window.set_recovery_enabled(view.enabled);
}

/// Loads settings and scans for orphaned files without blocking the window.
pub fn start_startup(window: &MainWindow, state: &SharedUiState, services: &SettingsServices) {
    let (state, services) = (state.clone(), services.clone());
    spawn_job(
        &window.as_weak(),
        move || {
            run_startup(
                &services.application,
                (services.platform_default)(),
                services.settings_file,
                services.scan,
            )
        },
        move |window, report| {
            let view = StartupView::from(&report);
            window.set_settings_message(view.settings_message.into());
            window.set_recovery_enabled(view.recovery_enabled);
            window.set_recovery_message(view.recovery_message.into());
            window.set_status_message(view.status_message.into());
            window.set_countdown_enabled(report.snapshot.settings.countdown_enabled);
            apply_location(window, &state, report.snapshot.output_location);
            window.set_settings_busy(false);
        },
    );
}

/// Connects the settings, folder, and recovery controls.
pub fn connect_settings(window: &MainWindow, state: &SharedUiState, services: &SettingsServices) {
    window.on_choose_directory({
        let (weak, state, services) = (window.as_weak(), state.clone(), services.clone());
        move || {
            if let Some(window) = weak.upgrade() {
                window.set_settings_busy(true);
            }
            let (state, services) = (state.clone(), services.clone());
            let job = move || {
                let result = services
                    .application
                    .choose_output_directory(&*services.picker, (services.platform_default)());
                let scan = result
                    .as_ref()
                    .ok()
                    .and_then(|snapshot| scan_location(&snapshot.output_location, services.scan));
                (result, scan, services.settings_file)
            };
            spawn_job(&weak, job, move |window, (result, scan, file)| {
                match result {
                    Ok(snapshot) => {
                        window.set_settings_message("".into());
                        apply_location(window, &state, snapshot.output_location);
                        apply_recovery(window, scan.as_ref());
                    }
                    Err(ChooseDirectoryError::Picker(PortError::SelectionCancelled)) => {
                        let error = ChooseDirectoryError::Picker(PortError::SelectionCancelled);
                        window.set_status_message(
                            choose_directory_message(&error, file.as_deref()).into(),
                        );
                    }
                    Err(error) => window.set_settings_message(
                        choose_directory_message(&error, file.as_deref()).into(),
                    ),
                }
                window.set_settings_busy(false);
            });
        }
    });

    window.on_countdown_toggled({
        let (weak, services) = (window.as_weak(), services.clone());
        move |enabled| {
            if let Some(window) = weak.upgrade() {
                window.set_settings_busy(true);
            }
            let services = services.clone();
            let job = move || {
                let result =
                    services
                        .application
                        .update((services.platform_default)(), |settings| {
                            settings.countdown_enabled = enabled;
                        });
                (result, services.settings_file)
            };
            spawn_job(&weak, job, |window, (result, file)| {
                let message = match result {
                    Ok(_) => String::new(),
                    Err(error) => format!(
                        "Die Countdown-Auswahl gilt nur bis zum Beenden. {}",
                        settings_error_message(&error, file.as_deref())
                    ),
                };
                window.set_settings_message(message.into());
                window.set_settings_busy(false);
            });
        }
    });

    window.on_scan_recovery({
        let (weak, state, scan) = (window.as_weak(), state.clone(), services.scan);
        move || {
            let Some(location) = state.lock().location.clone() else {
                return;
            };
            if let Some(window) = weak.upgrade() {
                window.set_recovery_enabled(false);
                window.set_recovery_message("Prüfung läuft …".into());
            }
            let job = move || scan_location(&location, scan);
            spawn_job(&weak, job, |window, result| {
                apply_recovery(window, result.as_ref());
            });
        }
    });
}

/// Connects the recording controls and the window's close button.
pub fn connect_recorder(window: &MainWindow, state: &SharedUiState, recorder: &Rc<Recorder>) {
    let send = {
        let (weak, recorder) = (window.as_weak(), Rc::clone(recorder));
        move |command| {
            let sent = recorder.send(command);
            if !sent && let Some(window) = weak.upgrade() {
                window.set_status_message(
                    "Befehl nicht angenommen: Die Aufnahmesteuerung antwortet nicht.".into(),
                );
            }
            sent
        }
    };

    window.on_microphone_selected({
        let state = state.clone();
        move |index| {
            let mut state = state.lock();
            state.selected = usize::try_from(index)
                .ok()
                .and_then(|index| state.microphones.get(index))
                .map(|source| source.id.as_str().to_owned());
        }
    });
    window.on_refresh_microphones({
        let (weak, send) = (window.as_weak(), send.clone());
        move || {
            if send(RecorderCommand::RefreshMicrophones)
                && let Some(window) = weak.upgrade()
            {
                window.set_microphones_busy(true);
            }
        }
    });
    window.on_start_recording({
        let (weak, state, send) = (window.as_weak(), state.clone(), send.clone());
        move || {
            let Some(window) = weak.upgrade() else { return };
            let command = {
                let state = state.lock();
                // The device shown in the list is the device recorded.
                let source = usize::try_from(window.get_microphone_index())
                    .ok()
                    .and_then(|index| state.microphones.get(index));
                let directory = state.location.as_ref().and_then(OutputLocation::directory);
                source
                    .zip(directory)
                    .map(|(source, directory)| RecorderCommand::Start {
                        source: SelectedSource {
                            id: source.id.clone(),
                            display_name: source.name.clone(),
                        },
                        directory: directory.clone(),
                        countdown: window.get_countdown_enabled(),
                    })
            };
            if let Some(command) = command
                && send(command)
            {
                // Prevents a second click before the worker's first status.
                window.set_phase("busy".into());
            }
        }
    });
    let forward = |command: RecorderCommand| {
        let send = send.clone();
        move || {
            send(command.clone());
        }
    };
    window.on_pause_recording(forward(RecorderCommand::Pause));
    window.on_resume_recording(forward(RecorderCommand::Resume));
    window.on_stop_recording(forward(RecorderCommand::Stop));
    window.on_discard_recording(forward(RecorderCommand::Discard));

    window.window().on_close_requested({
        let (weak, recorder) = (window.as_weak(), Rc::clone(recorder));
        move || {
            let Some(window) = weak.upgrade() else {
                return CloseRequestResponse::HideWindow;
            };
            // A second request closes in any case: `Recorder::finish` still
            // waits for the worker after the window is gone.
            if window.get_closing()
                || window.get_phase() == "idle"
                || !recorder.send(RecorderCommand::Shutdown)
            {
                return CloseRequestResponse::HideWindow;
            }
            window.set_closing(true);
            window.set_status_message("Die Aufnahme wird vor dem Beenden gespeichert …".into());
            CloseRequestResponse::KeepWindowShown
        }
    });
}
