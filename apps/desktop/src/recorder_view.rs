#![forbid(unsafe_code)]
//! Pure mapping from recorder updates to the German texts and state of the
//! main window. Adapter messages are never shown, only typed categories
//! translated into what happened and what the user can do.

use std::time::Duration;

use framelet_capture_api::{SourceDescriptor, SourceKind};
use framelet_core::ports::{ErrorCategory, PortError};
use framelet_core::{
    ApplicationError, AudioLoss, CapabilityFailure, RecordingCapability, RecordingMode,
    Recoverability, VideoLoss,
};

use crate::recorder::{
    Losses, MediaProblem, Outcome, Phase, RecorderStatus, RecordingFormat, RecordingFormats,
};

/// The modes in the order of the window's cards.
pub const MODES: [RecordingMode; 4] = [
    RecordingMode::Screen,
    RecordingMode::Microphone,
    RecordingMode::Webcam,
    RecordingMode::ScreenAndWebcam,
];

/// How a message is presented.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Tone {
    #[default]
    Neutral,
    Success,
    Warning,
    Error,
}

impl Tone {
    /// Name used by the window.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// Property values of the recording controls.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecorderView {
    /// `idle`, `busy`, `countdown`, `recording`, or `paused`.
    pub phase: &'static str,
    /// Large status text: elapsed time or countdown.
    pub headline: String,
    /// Result or problem.
    pub message: String,
    pub tone: Tone,
}

impl From<&RecorderStatus> for RecorderView {
    fn from(status: &RecorderStatus) -> Self {
        let time = elapsed_text(status.elapsed);
        let (phase, headline) = match status.phase {
            Phase::Idle => ("idle", "Bereit".to_owned()),
            Phase::Preparing => ("busy", "Aufnahme wird vorbereitet …".to_owned()),
            Phase::Countdown { seconds_left } => {
                ("countdown", format!("Aufnahme startet in {seconds_left} …"))
            }
            Phase::Recording => ("recording", format!("Aufnahme läuft  {time}")),
            Phase::Paused => ("paused", format!("Pausiert  {time}")),
            Phase::Finishing => ("busy", "Aufnahme wird gespeichert …".to_owned()),
        };
        let (message, tone) = status
            .outcome
            .as_ref()
            .map_or_else(Default::default, outcome_message);
        let (message, tone) = if status.microphone_lost && message.is_empty() {
            (
                "Das Mikrofon wurde getrennt. Die Aufnahme läuft ohne Ton weiter.".to_owned(),
                Tone::Warning,
            )
        } else {
            (message, tone)
        };
        Self {
            phase,
            headline,
            message,
            tone,
        }
    }
}

fn elapsed_text(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// What is left of a failed recording, appended to the reason.
const fn recoverability_text(recoverability: Recoverability) -> &'static str {
    match recoverability {
        Recoverability::Possible => {
            " Das bis dahin Aufgenommene bleibt als temporäre Datei (.part) im Speicherort und \
             lässt sich unter „Unterbrochene Aufnahmen“ möglicherweise wiederherstellen."
        }
        Recoverability::Nothing => " Es wurde nichts gesichert.",
        Recoverability::Unknown => {
            " Ob das bis dahin Aufgenommene erhalten ist, ließ sich nicht prüfen. Suche im \
             Speicherort nach einer temporären Datei (.part)."
        }
    }
}

fn outcome_message(outcome: &Outcome) -> (String, Tone) {
    match outcome {
        Outcome::Saved { location, losses } => {
            let mut text = format!("Gespeichert: {location}");
            if *losses == Losses::default() {
                return (text, Tone::Success);
            }
            let microphone = losses.microphone.then(|| {
                "Das Mikrofon wurde während der Aufnahme getrennt; danach fehlt der Ton.".to_owned()
            });
            for loss in [
                microphone,
                losses.audio.map(audio_loss_text),
                losses.video.map(video_loss_text),
            ]
            .into_iter()
            .flatten()
            {
                text.push('\n');
                text.push_str(&loss);
            }
            (text, Tone::Warning)
        }
        Outcome::Discarded(None) => ("Aufnahme verworfen.".to_owned(), Tone::Neutral),
        Outcome::Discarded(Some(_)) => (
            "Aufnahme verworfen, aber die temporäre Datei konnte nicht vollständig entfernt \
             werden. Sie liegt noch im Speicherort."
                .to_owned(),
            Tone::Warning,
        ),
        Outcome::NotStarted => (
            "Countdown abgebrochen, es wurde nichts aufgenommen.".to_owned(),
            Tone::Neutral,
        ),
        // Dismissing the system's question is a decision, not a problem.
        Outcome::Failed {
            error: ApplicationError::CapabilityFailed { failure, .. },
            ..
        } if failure.error == PortError::SelectionCancelled => (
            "Auswahl abgebrochen, es wurde nichts aufgenommen.".to_owned(),
            Tone::Neutral,
        ),
        Outcome::Failed {
            error,
            recoverability,
        } => {
            let mut text = format!("Nicht gespeichert: {}", application_error_text(error));
            if let Some(recoverability) = recoverability {
                text.push_str(recoverability_text(*recoverability));
            }
            (text, Tone::Error)
        }
        Outcome::CommandFailed(error) => (
            format!("Befehl nicht ausgeführt: {}", application_error_text(error)),
            Tone::Error,
        ),
    }
}

fn video_loss_text(loss: VideoLoss) -> String {
    let pictures = if loss.dropped_frames == 1 {
        "ein Bild wurde".to_owned()
    } else {
        format!("{} Bilder wurden", loss.dropped_frames)
    };
    format!(
        "Achtung: {pictures} ausgelassen; das Video kann an diesen Stellen ruckeln. Möglicherweise \
         war der Computer überlastet. Eine geringere Qualität hilft."
    )
}

fn audio_loss_text(loss: AudioLoss) -> String {
    let places = if loss.discontinuities == 1 {
        "einer Stelle".to_owned()
    } else {
        format!("{} Stellen", loss.discontinuities)
    };
    format!(
        "Achtung: An {places} fehlt Ton; die Lücken sind mit Stille gefüllt. Möglicherweise war \
         der Computer überlastet."
    )
}

fn application_error_text(error: &ApplicationError) -> String {
    match error {
        ApplicationError::CapabilityFailed { failure, .. } => failure_text(failure).to_owned(),
        ApplicationError::SourceLost { kind, .. } => match kind {
            SourceKind::Microphone => {
                "Das Mikrofon wurde getrennt oder liefert keinen Ton mehr. Prüfe die Verbindung \
                 und aktualisiere die Liste."
            }
            SourceKind::Camera => {
                "Die Kamera wurde getrennt oder liefert kein Bild mehr. Prüfe die Verbindung und \
                 aktualisiere die Liste."
            }
            SourceKind::Screen => {
                "Das aufgenommene Fenster wurde geschlossen, oder der Bildschirm ist nicht mehr \
                 verfügbar."
            }
        }
        .to_owned(),
        ApplicationError::CapabilityUnavailable(_) => {
            "Diese Aufnahmeart ist auf diesem Computer nicht verfügbar.".to_owned()
        }
        ApplicationError::CleanupIncomplete { .. } => {
            "Nicht alle Geräte oder Dateien konnten freigegeben werden.".to_owned()
        }
        ApplicationError::Domain(_)
        | ApplicationError::ResourcesMissing(_)
        | ApplicationError::RecordingNotFound(_)
        | ApplicationError::RecordingAlreadyExists(_) => {
            "Interner Fehler im Aufnahmeablauf. Bitte starte Framelet neu.".to_owned()
        }
    }
}

fn failure_text(failure: &CapabilityFailure) -> &'static str {
    let category = failure.error.category();
    match failure.capability {
        RecordingCapability::ScreenCapture => source_failure_text(SourceKind::Screen, category),
        RecordingCapability::CameraCapture => source_failure_text(SourceKind::Camera, category),
        RecordingCapability::MicrophoneCapture => {
            source_failure_text(SourceKind::Microphone, category)
        }
        RecordingCapability::MediaPipeline | RecordingCapability::Storage => None,
    }
    .unwrap_or_else(|| output_failure_text(failure.capability, category))
}

/// Text for a failure only this source can have.
const fn source_failure_text(kind: SourceKind, category: ErrorCategory) -> Option<&'static str> {
    Some(match (kind, category) {
        (SourceKind::Microphone, ErrorCategory::PermissionDenied) => {
            "Der Zugriff auf das Mikrofon wurde verweigert. Erlaube ihn in den \
             Datenschutzeinstellungen des Betriebssystems."
        }
        (SourceKind::Microphone, ErrorCategory::DeviceUnavailable) => {
            "Das Mikrofon ist nicht verfügbar. Prüfe die Verbindung und aktualisiere die Liste."
        }
        (SourceKind::Microphone, ErrorCategory::CaptureFailed) => {
            "Das Mikrofon konnte nicht geöffnet werden. Möglicherweise verwendet es ein anderes \
             Programm."
        }
        (SourceKind::Microphone, ErrorCategory::UnsupportedFormat) => {
            "Das Mikrofon bietet kein unterstütztes Audioformat. Wähle ein anderes."
        }
        (SourceKind::Camera, ErrorCategory::PermissionDenied) => {
            "Der Zugriff auf die Kamera wurde verweigert. Erlaube ihn in den \
             Datenschutzeinstellungen des Betriebssystems."
        }
        (SourceKind::Camera, ErrorCategory::DeviceUnavailable) => {
            "Die Kamera ist nicht verfügbar. Prüfe die Verbindung und aktualisiere die Liste."
        }
        (SourceKind::Camera, ErrorCategory::CaptureFailed) => {
            "Die Kamera konnte nicht geöffnet werden. Möglicherweise verwendet sie ein anderes \
             Programm, oder der Zugriff ist in den Datenschutzeinstellungen gesperrt."
        }
        (SourceKind::Camera, ErrorCategory::UnsupportedFormat) => {
            "Die Kamera bietet kein unterstütztes Bildformat. Wähle eine andere."
        }
        (SourceKind::Screen, ErrorCategory::PermissionDenied) => {
            "Die Bildschirmaufnahme wurde vom Betriebssystem verweigert."
        }
        (SourceKind::Screen, ErrorCategory::DeviceUnavailable) => {
            "Der Bildschirm oder das Fenster ist nicht mehr da. Aktualisiere die Liste und wähle \
             erneut."
        }
        (SourceKind::Screen, ErrorCategory::CaptureFailed) => {
            "Der Bildschirm oder das Fenster konnte nicht aufgenommen werden. Ein minimiertes \
             Fenster liefert kein Bild; stelle es wieder her."
        }
        (SourceKind::Screen, ErrorCategory::UnsupportedFormat) if cfg!(windows) => {
            "Dieses Windows unterstützt die Bildschirmaufnahme nicht."
        }
        (SourceKind::Screen, ErrorCategory::UnsupportedFormat) => {
            "Die Bildschirmaufnahme braucht eine Wayland-Sitzung mit XDG-Portal und PipeWire."
        }
        _ => return None,
    })
}

fn output_failure_text(capability: RecordingCapability, category: ErrorCategory) -> &'static str {
    match category {
        ErrorCategory::PermissionDenied => {
            "In den Speicherort darf nicht geschrieben werden. Wähle einen anderen Ordner."
        }
        ErrorCategory::InsufficientDiskSpace => {
            "Der Datenträger ist voll. Schaffe Platz oder wähle einen anderen Ordner."
        }
        ErrorCategory::StorageFailed => {
            "Auf den Speicherort konnte nicht zugegriffen werden. Prüfe den Ordner oder wähle \
             einen anderen."
        }
        ErrorCategory::EncoderFailed => "Die Datei konnte nicht geschrieben werden.",
        ErrorCategory::PipelineOverrun => {
            "Ton ging verloren, weil der Computer überlastet war. Schließe andere Programme und \
             versuche es erneut."
        }
        ErrorCategory::SourceSelectionCancelled => "Die Auswahl wurde abgebrochen.",
        ErrorCategory::DeviceUnavailable
        | ErrorCategory::CaptureFailed
        | ErrorCategory::UnsupportedFormat => "Diese Aufnahme ist hier nicht möglich.",
        ErrorCategory::Internal if matches!(capability, RecordingCapability::Storage) => {
            "Der Speicherort ist nicht verwendbar. Wähle einen anderen Ordner."
        }
        ErrorCategory::Internal => "Interner Fehler im Aufnahmeablauf.",
    }
}

/// Why the camera shows no picture.
pub fn preview_failure_text(error: &PortError) -> &'static str {
    source_failure_text(SourceKind::Camera, error.category()).unwrap_or(
        "Die Kamera liefert kein Bild. Aktualisiere die Liste, um es erneut zu versuchen.",
    )
}

/// Tells before a recording in which format it will be saved, or why nothing
/// can be recorded in this mode.
pub fn format_message(
    media: Result<RecordingFormats, MediaProblem>,
    mode: RecordingMode,
) -> (String, Tone) {
    let video = mode != RecordingMode::Microphone;
    let format = match media {
        Ok(formats) if video => match formats.video {
            Some(format) => Ok(format),
            None => {
                return (
                    "Aufnahmen mit Bild sind nicht möglich: Auf diesem Computer arbeitet kein \
                     Video-Encoder. Mikrofonaufnahmen funktionieren."
                        .to_owned(),
                    Tone::Error,
                );
            }
        },
        Ok(formats) => Ok(formats.sound),
        Err(problem) => Err(problem),
    };
    let encoder = if video { "H.264" } else { "AAC" };
    match format {
        Ok(RecordingFormat {
            name,
            is_fallback: false,
        }) => (
            format!("Aufnahmen werden als {name} gespeichert."),
            Tone::Neutral,
        ),
        Ok(RecordingFormat {
            name,
            is_fallback: true,
        }) => (
            format!(
                "Dieses Windows bietet keinen {encoder}-Encoder. Aufnahmen werden deshalb als {name} \
                 gespeichert; nicht jedes Programm kann das abspielen."
            ),
            Tone::Warning,
        ),
        Err(MediaProblem::NotInstalled) if cfg!(windows) => (
            "Aufnahmen sind nicht möglich: GStreamer fehlt oder ist unvollständig. Installiere \
             Framelet neu."
                .to_owned(),
            Tone::Error,
        ),
        Err(MediaProblem::NotInstalled) => (
            "Aufnahmen sind nicht möglich: GStreamer fehlt oder ist unvollständig. Installiere \
             die GStreamer-Plugins „base“ und „good“ und starte Framelet neu."
                .to_owned(),
            Tone::Error,
        ),
        Err(MediaProblem::Refused) => (
            "Aufnahmen sind nicht möglich: GStreamer konnte nicht sicher gestartet werden. \
             Starte Framelet neu."
                .to_owned(),
            Tone::Error,
        ),
    }
}

/// Text below a source selection; empty when there is nothing to say.
pub fn sources_message(
    kind: SourceKind,
    result: &Result<Vec<SourceDescriptor>, PortError>,
) -> String {
    let text = match (kind, result) {
        (_, Ok(sources)) if !sources.is_empty() => "",
        (SourceKind::Microphone, Ok(_)) => {
            "Kein Mikrofon gefunden. Schließe eines an und aktualisiere die Liste."
        }
        (SourceKind::Camera, Ok(_)) => {
            "Keine Kamera gefunden. Schließe eine an und aktualisiere die Liste."
        }
        (SourceKind::Screen, Ok(_)) => "Kein Bildschirm gefunden.",
        (_, Err(error @ (PortError::PermissionDenied | PortError::Unsupported(_)))) => {
            source_failure_text(kind, error.category()).unwrap_or_default()
        }
        (SourceKind::Microphone, Err(_)) => {
            "Die Mikrofone konnten nicht ermittelt werden. Läuft der Audiodienst?"
        }
        (SourceKind::Camera, Err(_)) => "Die Kameras konnten nicht ermittelt werden.",
        (SourceKind::Screen, Err(_)) => "Bildschirme und Fenster konnten nicht ermittelt werden.",
    };
    text.to_owned()
}

/// Position to select after a refresh: the previously selected device if it
/// is still there, else the first. `None` when the list is empty.
pub fn selected_index(sources: &[SourceDescriptor], previous: Option<&str>) -> Option<usize> {
    previous
        .and_then(|previous| {
            sources
                .iter()
                .position(|source| source.id.as_str() == previous)
        })
        .or_else(|| (!sources.is_empty()).then_some(0))
}

/// Names for the selection list; equal names get a number so that the user
/// can tell the entries apart.
pub fn source_names(sources: &[SourceDescriptor]) -> Vec<String> {
    sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let same = |other: &&SourceDescriptor| other.name == source.name;
            if sources.iter().filter(same).count() < 2 {
                return source.name.clone();
            }
            let number = sources.iter().take(index).filter(same).count();
            format!("{} ({})", source.name, number.saturating_add(1))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use framelet_capture_api::SourceId;
    use framelet_core::RecordingId;

    use super::*;

    fn source(id: &str, name: &str) -> SourceDescriptor {
        SourceDescriptor {
            id: SourceId::new(id).unwrap(),
            name: name.to_owned(),
            kind: SourceKind::Microphone,
        }
    }

    fn failed(capability: RecordingCapability, error: PortError) -> RecorderStatus {
        RecorderStatus {
            outcome: Some(Outcome::Failed {
                error: ApplicationError::CapabilityFailed {
                    failure: CapabilityFailure { capability, error },
                    additional_failures: Vec::new(),
                },
                recoverability: None,
            }),
            ..RecorderStatus::default()
        }
    }

    #[test]
    fn elapsed_time_is_readable() {
        assert_eq!(elapsed_text(Duration::ZERO), "00:00");
        assert_eq!(elapsed_text(Duration::from_secs(754)), "12:34");
        assert_eq!(elapsed_text(Duration::from_secs(3 * 3600 + 5)), "3:00:05");
    }

    #[test]
    fn every_phase_has_its_controls_and_text() {
        let phases = [
            (Phase::Idle, "idle"),
            (Phase::Preparing, "busy"),
            (Phase::Countdown { seconds_left: 3 }, "countdown"),
            (Phase::Recording, "recording"),
            (Phase::Paused, "paused"),
            (Phase::Finishing, "busy"),
        ];
        let mut headlines = HashSet::new();
        for (phase, name) in phases {
            let view = RecorderView::from(&RecorderStatus {
                phase,
                ..RecorderStatus::default()
            });
            assert_eq!(view.phase, name);
            assert!(headlines.insert(view.headline));
            assert_eq!(view.message, "");
        }
    }

    #[test]
    fn audio_loss_turns_success_into_a_warning() {
        let saved = |audio| {
            RecorderView::from(&RecorderStatus {
                outcome: Some(Outcome::Saved {
                    location: "/v/a.webm".into(),
                    losses: Losses {
                        audio,
                        ..Losses::default()
                    },
                }),
                ..RecorderStatus::default()
            })
        };
        let clean = saved(None);
        assert_eq!(clean.tone, Tone::Success);
        assert_eq!(clean.message, "Gespeichert: /v/a.webm");
        let degraded = saved(Some(AudioLoss {
            lost_frames: 480,
            discontinuities: 2,
        }));
        assert_eq!(degraded.tone, Tone::Warning);
        assert!(degraded.message.contains("/v/a.webm"));
        assert!(degraded.message.contains("2 Stellen fehlt Ton"));
    }

    #[test]
    fn a_failed_recording_tells_what_is_left() {
        let view = |recoverability| {
            RecorderView::from(&RecorderStatus {
                outcome: Some(Outcome::Failed {
                    error: ApplicationError::CapabilityFailed {
                        failure: CapabilityFailure {
                            capability: RecordingCapability::MediaPipeline,
                            error: PortError::EncoderFailed("adapter detail".into()),
                        },
                        additional_failures: Vec::new(),
                    },
                    recoverability,
                }),
                ..RecorderStatus::default()
            })
        };
        let texts = [
            Some(Recoverability::Possible),
            Some(Recoverability::Nothing),
            Some(Recoverability::Unknown),
            None,
        ]
        .map(|recoverability| {
            let view = view(recoverability);
            assert_eq!(view.tone, Tone::Error);
            assert!(view.message.starts_with("Nicht gespeichert"));
            view.message
        });
        assert!(texts[0].contains(".part") && texts[0].contains("möglicherweise"));
        assert!(texts[1].contains("nichts gesichert") && !texts[1].contains(".part"));
        assert!(texts[2].contains("nicht prüfen"));
        assert_eq!(texts.iter().collect::<HashSet<_>>().len(), texts.len());
    }

    #[test]
    fn kept_partial_file_is_mentioned() {
        let status = RecorderStatus {
            outcome: Some(Outcome::Failed {
                error: ApplicationError::SourceLost {
                    kind: SourceKind::Microphone,
                    additional_failures: Vec::new(),
                },
                recoverability: Some(Recoverability::Possible),
            }),
            ..RecorderStatus::default()
        };
        let view = RecorderView::from(&status);
        assert_eq!(view.tone, Tone::Error);
        assert!(view.message.starts_with("Nicht gespeichert"));
        assert!(view.message.contains("getrennt"));
        assert!(view.message.contains(".part"));
    }

    #[test]
    fn port_failures_are_distinct_actionable_and_hide_adapter_details() {
        let secret = "adapter detail /home/someone".to_owned();
        let microphone = [
            PortError::PermissionDenied,
            PortError::SourceUnavailable,
            PortError::CaptureFailed(secret.clone()),
            PortError::Unsupported(secret.clone()),
        ]
        .map(|error| failed(RecordingCapability::MicrophoneCapture, error));
        let storage = [
            PortError::PermissionDenied,
            PortError::StorageExhausted,
            PortError::StorageFailed(secret.clone()),
            PortError::InvalidInput(secret.clone()),
        ]
        .map(|error| failed(RecordingCapability::Storage, error));
        let media = [
            PortError::EncoderFailed(secret.clone()),
            PortError::PipelineOverrun { lost_frames: 1 },
            PortError::Failed(secret.clone()),
        ]
        .map(|error| failed(RecordingCapability::MediaPipeline, error));
        let mut texts = HashSet::new();
        for status in microphone.iter().chain(&storage).chain(&media) {
            let view = RecorderView::from(status);
            assert_eq!(view.tone, Tone::Error);
            assert!(!view.message.contains("adapter"), "{}", view.message);
            assert!(!view.message.contains(".part"), "{}", view.message);
            assert!(texts.insert(view.message));
        }
    }

    #[test]
    fn internal_errors_do_not_expose_identities() {
        let status = RecorderStatus {
            outcome: Some(Outcome::CommandFailed(ApplicationError::RecordingNotFound(
                RecordingId::new(4711),
            ))),
            ..RecorderStatus::default()
        };
        assert!(!RecorderView::from(&status).message.contains("4711"));
    }

    #[test]
    fn the_format_or_the_reason_against_recording_is_shown() {
        let formats = |is_fallback| {
            Ok(RecordingFormats {
                sound: RecordingFormat {
                    name: "M4A",
                    is_fallback,
                },
                video: Some(RecordingFormat {
                    name: "WebM",
                    is_fallback,
                }),
            })
        };
        let (sound, tone) = format_message(formats(false), RecordingMode::Microphone);
        assert_eq!(sound, "Aufnahmen werden als M4A gespeichert.");
        assert_eq!(tone, Tone::Neutral);
        let (video, _) = format_message(formats(false), RecordingMode::Screen);
        assert_eq!(video, "Aufnahmen werden als WebM gespeichert.");
        let (fallback, tone) = format_message(formats(true), RecordingMode::Webcam);
        assert!(fallback.contains("H.264") && fallback.contains("als WebM"));
        assert_eq!(tone, Tone::Warning);
        assert!(
            format_message(formats(true), RecordingMode::Microphone)
                .0
                .contains("AAC")
        );
        for mode in MODES {
            let (missing, tone) = format_message(Err(MediaProblem::NotInstalled), mode);
            assert!(missing.contains("nicht möglich") && missing.contains("Installiere"));
            assert_eq!(tone, Tone::Error);
            let (refused, tone) = format_message(Err(MediaProblem::Refused), mode);
            assert!(refused.contains("nicht möglich") && refused != missing);
            assert_eq!(tone, Tone::Error);
        }
    }

    #[test]
    fn without_a_video_encoder_only_sound_is_offered() {
        let media = Ok(RecordingFormats {
            sound: RecordingFormat {
                name: "M4A",
                is_fallback: false,
            },
            video: None,
        });
        for mode in MODES {
            let (text, tone) = format_message(media, mode);
            let possible = mode == RecordingMode::Microphone;
            assert_eq!(tone == Tone::Neutral, possible);
            assert_eq!(text.contains("nicht möglich"), !possible, "{text}");
        }
    }

    #[test]
    fn every_kind_of_loss_is_named() {
        let view = RecorderView::from(&RecorderStatus {
            outcome: Some(Outcome::Saved {
                location: "/v/a.webm".into(),
                losses: Losses {
                    audio: Some(AudioLoss {
                        lost_frames: 480,
                        discontinuities: 1,
                    }),
                    video: Some(VideoLoss { dropped_frames: 7 }),
                    microphone: true,
                },
            }),
            ..RecorderStatus::default()
        });
        assert_eq!(view.tone, Tone::Warning);
        for part in [
            "/v/a.webm",
            "getrennt",
            "einer Stelle fehlt Ton",
            "7 Bilder",
        ] {
            assert!(view.message.contains(part), "{}", view.message);
        }
    }

    #[test]
    fn a_running_recording_tells_that_its_microphone_is_gone() {
        let view = RecorderView::from(&RecorderStatus {
            phase: Phase::Recording,
            microphone_lost: true,
            ..RecorderStatus::default()
        });
        assert_eq!(view.tone, Tone::Warning);
        assert!(view.message.contains("ohne Ton weiter"));
    }

    #[test]
    fn dismissing_the_system_question_is_no_error() {
        let view = RecorderView::from(&failed(
            RecordingCapability::ScreenCapture,
            PortError::SelectionCancelled,
        ));
        assert_eq!(view.tone, Tone::Neutral);
        assert!(view.message.contains("nichts aufgenommen"));
    }

    #[test]
    fn sources_have_their_own_messages() {
        let kinds = [
            SourceKind::Screen,
            SourceKind::Camera,
            SourceKind::Microphone,
        ];
        let mut texts = HashSet::new();
        for kind in kinds {
            for error in [
                PortError::PermissionDenied,
                PortError::Unsupported("adapter detail".into()),
                PortError::CaptureFailed("adapter detail".into()),
            ] {
                let text = sources_message(kind, &Err(error));
                assert!(!text.is_empty() && !text.contains("adapter"));
                assert!(texts.insert(text));
            }
            assert!(texts.insert(sources_message(kind, &Ok(Vec::new()))));
            let lost = RecorderView::from(&RecorderStatus {
                outcome: Some(Outcome::Failed {
                    error: ApplicationError::SourceLost {
                        kind,
                        additional_failures: Vec::new(),
                    },
                    recoverability: None,
                }),
                ..RecorderStatus::default()
            });
            assert!(texts.insert(lost.message));
        }
        assert!(!preview_failure_text(&PortError::Failed("adapter".into())).contains("adapter"));
    }

    #[test]
    fn missing_microphones_are_explained() {
        assert_eq!(
            sources_message(SourceKind::Microphone, &Ok(vec![source("a", "A")])),
            ""
        );
        assert!(sources_message(SourceKind::Microphone, &Ok(Vec::new())).contains("Kein Mikrofon"));
        assert!(
            sources_message(SourceKind::Microphone, &Err(PortError::PermissionDenied))
                .contains("verweigert")
        );
        assert!(
            sources_message(
                SourceKind::Microphone,
                &Err(PortError::CaptureFailed("x".into()))
            )
            .contains("Audiodienst")
        );
    }

    #[test]
    fn refresh_keeps_the_selected_microphone() {
        let sources = [source("a", "A"), source("b", "B")];
        assert_eq!(selected_index(&sources, Some("b")), Some(1));
        assert_eq!(selected_index(&sources, Some("gone")), Some(0));
        assert_eq!(selected_index(&sources, None), Some(0));
        assert_eq!(selected_index(&[], Some("a")), None);
    }

    #[test]
    fn equal_names_are_numbered() {
        let sources = [
            source("a", "USB"),
            source("b", "Intern"),
            source("c", "USB"),
        ];
        assert_eq!(source_names(&sources), ["USB (1)", "Intern", "USB (2)"]);
    }
}
