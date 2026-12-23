#![forbid(unsafe_code)]
//! Pure mapping from recorder updates to the German texts and state of the
//! main window. Adapter messages are never shown, only typed categories
//! translated into what happened and what the user can do.

use std::time::Duration;

use framelet_capture_api::SourceDescriptor;
use framelet_core::ports::{ErrorCategory, PortError};
use framelet_core::{
    ApplicationError, AudioLoss, CapabilityFailure, RecordingCapability, Recoverability,
};

use crate::recorder::{MediaProblem, Outcome, Phase, RecorderStatus, RecordingFormat};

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
            " Der bis dahin aufgenommene Ton bleibt als temporäre Datei (.part) im Speicherort \
             und lässt sich möglicherweise noch abspielen."
        }
        Recoverability::Nothing => " Es wurde kein Ton gesichert.",
        Recoverability::Unknown => {
            " Ob der bis dahin aufgenommene Ton erhalten ist, ließ sich nicht prüfen. Suche im \
             Speicherort nach einer temporären Datei (.part)."
        }
    }
}

fn outcome_message(outcome: &Outcome) -> (String, Tone) {
    match outcome {
        Outcome::Saved {
            location,
            loss: None,
        } => (format!("Gespeichert: {location}"), Tone::Success),
        Outcome::Saved {
            location,
            loss: Some(loss),
        } => (
            format!("Gespeichert: {location}\n{}", loss_text(*loss)),
            Tone::Warning,
        ),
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

fn loss_text(loss: AudioLoss) -> String {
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
        ApplicationError::SourceLost { .. } => {
            "Das Mikrofon wurde getrennt oder liefert keinen Ton mehr. Prüfe die Verbindung und \
             aktualisiere die Liste."
                .to_owned()
        }
        ApplicationError::CapabilityUnavailable(_) => {
            "Diese Aufnahmeart ist noch nicht verfügbar.".to_owned()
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
    let microphone = failure.capability == RecordingCapability::MicrophoneCapture;
    match failure.error.category() {
        ErrorCategory::PermissionDenied if microphone => {
            "Der Zugriff auf das Mikrofon wurde verweigert. Erlaube ihn in den \
             Datenschutzeinstellungen des Betriebssystems."
        }
        ErrorCategory::PermissionDenied => {
            "In den Speicherort darf nicht geschrieben werden. Wähle einen anderen Ordner."
        }
        ErrorCategory::DeviceUnavailable => {
            "Das Mikrofon ist nicht verfügbar. Prüfe die Verbindung und aktualisiere die Liste."
        }
        ErrorCategory::CaptureFailed => {
            "Das Mikrofon konnte nicht geöffnet werden. Möglicherweise verwendet es ein anderes \
             Programm."
        }
        ErrorCategory::UnsupportedFormat => {
            "Das Mikrofon bietet kein unterstütztes Audioformat. Wähle ein anderes."
        }
        ErrorCategory::InsufficientDiskSpace => {
            "Der Datenträger ist voll. Schaffe Platz oder wähle einen anderen Ordner."
        }
        ErrorCategory::StorageFailed => {
            "Auf den Speicherort konnte nicht zugegriffen werden. Prüfe den Ordner oder wähle \
             einen anderen."
        }
        ErrorCategory::EncoderFailed => "Die Audiodatei konnte nicht geschrieben werden.",
        ErrorCategory::PipelineOverrun => {
            "Ton ging verloren, weil der Computer überlastet war. Schließe andere Programme und \
             versuche es erneut."
        }
        ErrorCategory::SourceSelectionCancelled => "Die Auswahl wurde abgebrochen.",
        ErrorCategory::Internal if failure.capability == RecordingCapability::Storage => {
            "Der Speicherort ist nicht verwendbar. Wähle einen anderen Ordner."
        }
        ErrorCategory::Internal => "Interner Fehler im Aufnahmeablauf.",
    }
}

/// Tells before a recording in which format it will be saved, or why nothing
/// can be recorded.
pub fn format_message(media: Result<RecordingFormat, MediaProblem>) -> (String, Tone) {
    match media {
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
                "Dieses Windows bietet keinen AAC-Encoder. Aufnahmen werden deshalb als {name} \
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

/// Text below the microphone selection; empty when there is nothing to say.
pub fn microphones_message(result: &Result<Vec<SourceDescriptor>, PortError>) -> String {
    match result {
        Ok(sources) if sources.is_empty() => {
            "Kein Mikrofon gefunden. Schließe eines an und aktualisiere die Liste.".to_owned()
        }
        Ok(_) => String::new(),
        Err(error) => match error.category() {
            ErrorCategory::PermissionDenied => {
                "Der Zugriff auf Mikrofone wurde verweigert. Erlaube ihn in den \
                 Datenschutzeinstellungen des Betriebssystems."
            }
            _ => "Die Mikrofone konnten nicht ermittelt werden. Läuft der Audiodienst?",
        }
        .to_owned(),
    }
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
pub fn microphone_names(sources: &[SourceDescriptor]) -> Vec<String> {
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

    use framelet_capture_api::{SourceId, SourceKind};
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
        let saved = |loss| {
            RecorderView::from(&RecorderStatus {
                outcome: Some(Outcome::Saved {
                    location: "/v/a.webm".into(),
                    loss,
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
        assert!(texts[1].contains("kein Ton gesichert") && !texts[1].contains(".part"));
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
        let format = |is_fallback| {
            Ok(RecordingFormat {
                name: "WebM",
                is_fallback,
            })
        };
        let (normal, tone) = format_message(format(false));
        assert_eq!(normal, "Aufnahmen werden als WebM gespeichert.");
        assert_eq!(tone, Tone::Neutral);
        let (fallback, tone) = format_message(format(true));
        assert!(fallback.contains("AAC") && fallback.contains("als WebM"));
        assert_eq!(tone, Tone::Warning);
        let (missing, tone) = format_message(Err(MediaProblem::NotInstalled));
        assert!(missing.contains("nicht möglich") && missing.contains("Installiere"));
        assert_eq!(tone, Tone::Error);
        let (refused, tone) = format_message(Err(MediaProblem::Refused));
        assert!(refused.contains("nicht möglich") && refused != missing);
        assert_eq!(tone, Tone::Error);
    }

    #[test]
    fn missing_microphones_are_explained() {
        assert_eq!(microphones_message(&Ok(vec![source("a", "A")])), "");
        assert!(microphones_message(&Ok(Vec::new())).contains("Kein Mikrofon"));
        assert!(microphones_message(&Err(PortError::PermissionDenied)).contains("verweigert"));
        assert!(
            microphones_message(&Err(PortError::CaptureFailed("x".into()))).contains("Audiodienst")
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
        assert_eq!(microphone_names(&sources), ["USB (1)", "Intern", "USB (2)"]);
    }
}
