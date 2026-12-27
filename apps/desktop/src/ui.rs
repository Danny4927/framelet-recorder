#![forbid(unsafe_code)]
//! Connects the main window to the settings use case, the recorder worker,
//! and the camera preview.
//!
//! Runs on the UI thread and only forwards: every blocking call happens on a
//! worker, results come back through the event loop.

use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use framelet_capture_api::{SourceDescriptor, SourceKind};
use framelet_core::composition::{
    BubbleCorner, BubbleSize, CameraBubble, PictureSize, VideoQuality,
};
use framelet_core::ports::{PortError, SelectedSource};
use framelet_core::recovery::InterruptedRecording;
use framelet_core::settings::{OutputDirectory, OutputLocation, RecordingSettings};
use framelet_core::{RecordingConfiguration, RecordingMode, RecordingSources};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, Rgb8Pixel, SharedPixelBuffer,
    SharedString, VecModel, Weak,
};

use crate::preview::{Preview, PreviewUpdate};
use crate::recorder::{
    MediaProblem, Outcome, Recorder, RecorderCommand, RecorderStatus, RecorderUpdate,
    RecordingFormats,
};
use crate::recorder_view::{
    MODES, RecorderView, Tone, format_message, preview_failure_text, selected_index, source_names,
    sources_message,
};
use crate::settings_jobs::{
    FolderChoice, RecoveryChoice, SettingsServices, choose_folder, recover, save_preferences,
};
use crate::settings_view::{RecoveryView, StartupView, location_texts};
use crate::startup::{RecoveryScan, run_startup};
use crate::{InterruptedEntry, MainWindow};

/// Sources of one kind as last listed.
#[derive(Default)]
struct SourceList {
    sources: Vec<SourceDescriptor>,
    /// Identity of the selected source; survives a refresh.
    selected: Option<String>,
}

impl SourceList {
    fn select(&mut self, index: i32) {
        self.selected = self.at(index).map(|source| source.id.as_str().to_owned());
    }

    fn at(&self, index: i32) -> Option<&SourceDescriptor> {
        self.sources.get(usize::try_from(index).ok()?)
    }
}

/// Values behind the displayed texts. Used only on the UI thread; the mutex
/// makes it `Send` for `invoke_from_event_loop`.
#[derive(Default)]
struct UiState {
    location: Option<OutputLocation>,
    screens: SourceList,
    cameras: SourceList,
    microphones: SourceList,
    media: Option<Result<RecordingFormats, MediaProblem>>,
    interrupted: Vec<InterruptedRecording>,
    /// Size of the last preview picture, for the camera's shape.
    camera_size: Option<PictureSize>,
}

impl UiState {
    const fn list(&mut self, kind: SourceKind) -> &mut SourceList {
        match kind {
            SourceKind::Screen => &mut self.screens,
            SourceKind::Camera => &mut self.cameras,
            SourceKind::Microphone => &mut self.microphones,
        }
    }

    fn directory(&self) -> Option<OutputDirectory> {
        self.location
            .as_ref()
            .and_then(OutputLocation::directory)
            .cloned()
    }
}

#[derive(Clone, Default)]
pub struct SharedUiState(Arc<Mutex<UiState>>);

impl SharedUiState {
    fn lock(&self) -> MutexGuard<'_, UiState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs `job` on a worker thread and `done` with its result on the UI thread.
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
        window.set_settings_busy(false);
        window.set_status_message(
            "Der Vorgang konnte nicht gestartet werden; das System ist ausgelastet.".into(),
        );
    }
}

/// The mode of the selected card.
fn mode(window: &MainWindow) -> RecordingMode {
    usize::try_from(window.get_mode())
        .ok()
        .and_then(|index| MODES.get(index))
        .copied()
        .unwrap_or(RecordingMode::Screen)
}

/// Entry of a selection list; the lists of the window and of the core have
/// the same order. Without a selection the default applies.
fn at<T: Copy + Default>(values: &[T], index: i32) -> T {
    usize::try_from(index)
        .ok()
        .and_then(|index| values.get(index))
        .copied()
        .unwrap_or_default()
}

fn index_of<T: PartialEq>(values: &[T], value: &T) -> i32 {
    index(values.iter().position(|other| other == value))
}

/// Position as the window counts; -1 means none.
fn index(position: Option<usize>) -> i32 {
    position
        .and_then(|position| i32::try_from(position).ok())
        .unwrap_or(-1)
}

fn bubble(window: &MainWindow) -> CameraBubble {
    CameraBubble {
        corner: at(&BubbleCorner::ALL, window.get_corner_index()),
        size: at(&BubbleSize::ALL, window.get_size_index()),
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
            RecorderUpdate::Sources(kind, result) => apply_sources(&window, &state, kind, result),
            RecorderUpdate::Status(status) => apply_status(&window, &status),
            RecorderUpdate::Media(media) => {
                state.lock().media = Some(media);
                apply_media(&window, &state);
            }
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

/// Handles preview updates; called on the preview worker and the camera's.
pub fn preview_publisher(
    window: &MainWindow,
    state: &SharedUiState,
) -> Arc<dyn Fn(PreviewUpdate) + Send + Sync> {
    let weak = window.as_weak();
    let state = state.clone();
    Arc::new(move |update| {
        let state = state.clone();
        let _ = weak.upgrade_in_event_loop(move |window| match update {
            PreviewUpdate::Picture(picture, _shown) => {
                let buffer = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                    &picture.rgb,
                    picture.width,
                    picture.height,
                );
                window.set_preview(Image::from_rgb8(buffer));
                window.set_preview_message("".into());
                window.set_preview_visible(true);
                let size = PictureSize::new(picture.width, picture.height);
                if state.lock().camera_size != size {
                    state.lock().camera_size = size;
                    apply_bubble(&window, &state);
                }
            }
            PreviewUpdate::Off => hide_preview(&window, ""),
            PreviewUpdate::Starting => hide_preview(&window, "Kamera wird geöffnet …"),
            PreviewUpdate::Failed(error) => hide_preview(&window, preview_failure_text(&error)),
        });
    })
}

fn hide_preview(window: &MainWindow, message: &str) {
    window.set_preview_visible(false);
    window.set_preview(Image::default());
    window.set_preview_message(message.into());
}

/// Shows where the camera will be, using the rule the recording uses.
#[allow(clippy::cast_precision_loss)] // Pixel positions are far below 2^24.
fn apply_bubble(window: &MainWindow, state: &SharedUiState) {
    let output = VideoQuality::default().picture_limit();
    // Before the first picture, a camera of the common shape is assumed.
    let camera = state.lock().camera_size.unwrap_or(output);
    let area = bubble(window).area(output, camera);
    let (width, height) = (output.width() as f32, output.height() as f32);
    window.set_bubble_left(area.left as f32 / width);
    window.set_bubble_top(area.top as f32 / height);
    window.set_bubble_width(area.size.width() as f32 / width);
    window.set_bubble_height(area.size.height() as f32 / height);
}

fn apply_media(window: &MainWindow, state: &SharedUiState) {
    let Some(media) = state.lock().media else {
        return;
    };
    let (message, tone) = format_message(media, mode(window));
    window.set_media_ready(tone != Tone::Error);
    window.set_format_message(message.into());
    window.set_format_tone(tone.name().into());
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
    if view.phase == "idle"
        && matches!(
            status.outcome,
            Some(Outcome::Failed {
                recoverability: Some(_),
                ..
            })
        )
    {
        // The unfinished file can be restored right away.
        window.invoke_scan_recovery();
    }
}

fn apply_sources(
    window: &MainWindow,
    state: &SharedUiState,
    kind: SourceKind,
    result: Result<Vec<SourceDescriptor>, PortError>,
) {
    let message = sources_message(kind, &result).into();
    let sources = result.unwrap_or_default();
    let names: Vec<SharedString> = source_names(&sources)
        .into_iter()
        .map(SharedString::from)
        .collect();
    let names = ModelRc::new(VecModel::from(names));
    let position = {
        let mut state = state.lock();
        let list = state.list(kind);
        list.sources = sources;
        let position = index(selected_index(&list.sources, list.selected.as_deref()));
        list.select(position);
        position
    };
    match kind {
        SourceKind::Screen => {
            window.set_screen_message(message);
            window.set_screens(names);
            window.set_screen_index(position);
            window.set_screens_busy(false);
        }
        SourceKind::Camera => {
            window.set_camera_message(message);
            window.set_cameras(names);
            window.set_camera_index(position);
            window.set_cameras_busy(false);
            window.invoke_camera_selected(position);
        }
        SourceKind::Microphone => {
            window.set_microphone_message(message);
            window.set_microphones(names);
            window.set_microphone_index(position);
            window.set_microphones_busy(false);
        }
    }
}

fn apply_location(window: &MainWindow, state: &SharedUiState, location: OutputLocation) {
    let (directory, origin) = location_texts(&location);
    window.set_output_directory(directory.into());
    window.set_output_origin(origin.into());
    state.lock().location = Some(location);
}

fn apply_recovery(window: &MainWindow, state: &SharedUiState, scan: Option<RecoveryScan>) {
    let view = RecoveryView::from(scan.as_ref());
    let entries: Vec<InterruptedEntry> = view
        .entries
        .into_iter()
        .map(|entry| InterruptedEntry {
            label: entry.label.into(),
            detail: entry.detail.into(),
            restorable: entry.restorable,
        })
        .collect();
    state.lock().interrupted = scan.and_then(Result::ok).unwrap_or_default();
    window.set_confirm_delete(-1);
    window.set_interrupted(ModelRc::new(VecModel::from(entries)));
    window.set_recovery_message(view.message.into());
    window.set_recovery_tone(view.tone.name().into());
    window.set_recovery_enabled(view.enabled);
}

fn apply_settings(window: &MainWindow, settings: &RecordingSettings) {
    window.set_countdown_enabled(settings.countdown_enabled);
    window.set_microphone_enabled(settings.microphone_enabled_by_default);
    window.set_mirror_preview(settings.mirror_camera_preview);
    window.set_quality_index(index_of(&VideoQuality::ALL, &settings.video_quality));
    window.set_corner_index(index_of(&BubbleCorner::ALL, &settings.camera_bubble.corner));
    window.set_size_index(index_of(&BubbleSize::ALL, &settings.camera_bubble.size));
}

/// Loads settings and scans for interrupted recordings without blocking the
/// window.
pub fn start_startup(window: &MainWindow, state: &SharedUiState, services: &SettingsServices) {
    let (state, services) = (state.clone(), services.clone());
    spawn_job(
        &window.as_weak(),
        move || {
            run_startup(
                &services.application,
                (services.platform_default)(),
                services.settings_file.clone(),
                |directory| services.recovery.find(directory),
            )
        },
        move |window, report| {
            let view = StartupView::from(&report);
            window.set_settings_message(view.settings_message.into());
            window.set_status_message("".into());
            apply_settings(window, &report.snapshot.settings);
            window.invoke_mirror_changed();
            apply_bubble(window, &state);
            apply_location(window, &state, report.snapshot.output_location);
            apply_recovery(window, &state, report.recovery);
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
            spawn_job(
                &weak,
                move || choose_folder(&services),
                move |window, choice| {
                    match choice {
                        FolderChoice::Changed { location, recovery } => {
                            window.set_settings_message("".into());
                            window.set_status_message("".into());
                            apply_location(window, &state, location);
                            apply_recovery(window, &state, recovery);
                        }
                        FolderChoice::Unchanged(message) => {
                            window.set_status_message(message.into());
                        }
                        FolderChoice::Failed(message) => {
                            window.set_settings_message(message.into());
                        }
                    }
                    window.set_settings_busy(false);
                },
            );
        }
    });

    window.on_preferences_changed({
        let (weak, state, services) = (window.as_weak(), state.clone(), services.clone());
        move || {
            let Some(window) = weak.upgrade() else { return };
            window.invoke_mirror_changed();
            apply_bubble(&window, &state);
            window.set_settings_busy(true);
            let countdown = window.get_countdown_enabled();
            let microphone = window.get_microphone_enabled();
            let mirror = window.get_mirror_preview();
            let quality = at(&VideoQuality::ALL, window.get_quality_index());
            let bubble = bubble(&window);
            let services = services.clone();
            spawn_job(
                &weak,
                move || {
                    save_preferences(&services, |settings| {
                        settings.countdown_enabled = countdown;
                        settings.microphone_enabled_by_default = microphone;
                        settings.mirror_camera_preview = mirror;
                        settings.video_quality = quality;
                        settings.camera_bubble = bubble;
                    })
                },
                |window, message| {
                    window.set_settings_message(message.into());
                    window.set_settings_busy(false);
                },
            );
        }
    });
    connect_recovery(window, state, services);
}

fn connect_recovery(window: &MainWindow, state: &SharedUiState, services: &SettingsServices) {
    window.on_scan_recovery({
        let (weak, state, services) = (window.as_weak(), state.clone(), services.clone());
        move || {
            let Some(location) = state.lock().location.clone() else {
                return;
            };
            if let Some(window) = weak.upgrade() {
                window.set_recovery_enabled(false);
                window.set_recovery_tone(Tone::Neutral.name().into());
                window.set_recovery_message("Prüfung läuft …".into());
            }
            let (state, services) = (state.clone(), services.clone());
            spawn_job(
                &weak,
                move || services.scan(&location),
                move |window, scan| apply_recovery(window, &state, scan),
            );
        }
    });
    let act = |choice: RecoveryChoice| {
        let (weak, state, services) = (window.as_weak(), state.clone(), services.clone());
        move |position: i32| {
            // The recording shown in the list is the one changed.
            let target = {
                let state = state.lock();
                usize::try_from(position)
                    .ok()
                    .and_then(|position| state.interrupted.get(position).cloned())
                    .zip(state.directory())
            };
            let Some((recording, directory)) = target else {
                return;
            };
            if let Some(window) = weak.upgrade() {
                window.set_recovery_enabled(false);
            }
            let (state, services) = (state.clone(), services.clone());
            spawn_job(
                &weak,
                move || recover(&services, &directory, &recording, choice),
                move |window, (message, tone, scan)| {
                    apply_recovery(window, &state, Some(scan));
                    window.set_result_message(message.into());
                    window.set_result_tone(tone.name().into());
                },
            );
        }
    };
    window.on_restore_interrupted(act(RecoveryChoice::Restore));
    window.on_delete_interrupted(act(RecoveryChoice::Discard));
}

/// Connects mode, camera, and mirror to the preview.
pub fn connect_preview(window: &MainWindow, state: &SharedUiState, preview: &Rc<Preview>) {
    let update = {
        let (weak, state, preview) = (window.as_weak(), state.clone(), Rc::clone(preview));
        move || {
            let Some(window) = weak.upgrade() else { return };
            // The camera is on only in the modes that record it.
            let uses_camera = matches!(
                mode(&window),
                RecordingMode::Webcam | RecordingMode::ScreenAndWebcam
            );
            let camera = uses_camera
                .then(|| selected(&state.lock().cameras, window.get_camera_index()))
                .flatten();
            preview.show(camera);
        }
    };
    window.on_camera_selected({
        let (state, update) = (state.clone(), update.clone());
        move |index| {
            {
                let mut state = state.lock();
                state.cameras.select(index);
                state.camera_size = None;
            }
            update();
        }
    });
    window.on_mode_selected({
        let (weak, state) = (window.as_weak(), state.clone());
        move |_| {
            if let Some(window) = weak.upgrade() {
                window.set_result_message("".into());
                apply_media(&window, &state);
            }
            update();
        }
    });
    window.on_mirror_changed({
        let (weak, preview) = (window.as_weak(), Rc::clone(preview));
        move || {
            if let Some(window) = weak.upgrade() {
                preview.set_mirrored(window.get_mirror_preview());
            }
        }
    });
}

fn selected(list: &SourceList, index: i32) -> Option<SelectedSource> {
    list.at(index).map(|source| SelectedSource {
        id: source.id.clone(),
        display_name: source.name.clone(),
    })
}

/// Everything the window says about the recording to start, or `None` when
/// something is missing; the window does not offer to start then.
fn start_command(window: &MainWindow, state: &UiState) -> Option<RecorderCommand> {
    let mode = mode(window);
    let microphone = mode != RecordingMode::Microphone && window.get_microphone_enabled();
    let configuration = RecordingConfiguration::new(mode, microphone)
        .ok()?
        .with_video_quality(at(&VideoQuality::ALL, window.get_quality_index()))
        .with_camera_bubble(bubble(window));
    // The sources shown in the lists are the sources recorded.
    let source = |kind, list: &SourceList, index| {
        configuration
            .requires_source(kind)
            .then(|| selected(list, index))
            .flatten()
    };
    let sources = RecordingSources {
        screen: source(
            SourceKind::Screen,
            &state.screens,
            window.get_screen_index(),
        ),
        camera: source(
            SourceKind::Camera,
            &state.cameras,
            window.get_camera_index(),
        ),
        microphone: source(
            SourceKind::Microphone,
            &state.microphones,
            window.get_microphone_index(),
        ),
    };
    let complete = [
        SourceKind::Screen,
        SourceKind::Camera,
        SourceKind::Microphone,
    ]
    .into_iter()
    .all(|kind| configuration.requires_source(kind) == sources.get(kind).is_some());
    let directory = state.directory()?;
    complete.then(|| RecorderCommand::Start {
        configuration,
        sources,
        directory,
        countdown: window.get_countdown_enabled(),
    })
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

    window.on_screen_selected({
        let state = state.clone();
        move |index| state.lock().screens.select(index)
    });
    window.on_microphone_selected({
        let state = state.clone();
        move |index| state.lock().microphones.select(index)
    });
    let refresh = |kind: SourceKind, busy: fn(&MainWindow, bool)| {
        let (weak, send) = (window.as_weak(), send.clone());
        move || {
            if send(RecorderCommand::Refresh(kind))
                && let Some(window) = weak.upgrade()
            {
                busy(&window, true);
            }
        }
    };
    window.on_refresh_screens(refresh(SourceKind::Screen, MainWindow::set_screens_busy));
    window.on_refresh_cameras(refresh(SourceKind::Camera, MainWindow::set_cameras_busy));
    window.on_refresh_microphones(refresh(
        SourceKind::Microphone,
        MainWindow::set_microphones_busy,
    ));
    window.on_start_recording({
        let (weak, state, send) = (window.as_weak(), state.clone(), send.clone());
        move || {
            let Some(window) = weak.upgrade() else { return };
            let command = start_command(&window, &state.lock());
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
