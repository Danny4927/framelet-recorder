#![forbid(unsafe_code)]
//! Pure mapping from startup results to the text and state the main window
//! shows (roadmap C2). Every settings error variant is matched explicitly so
//! a new variant cannot reach the user without a message. Paths appear only
//! in UI text, never in logs.

use std::path::Path;

use framelet_core::ChooseDirectoryError;
use framelet_core::ports::PortError;
use framelet_core::settings::{
    OutputDirectoryViolation, OutputLocation, SettingsError, SettingsIoFailure,
};

use crate::startup::{RecoveryScan, StartupReport};

/// Property values for the main window after startup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartupView {
    /// Resolved output directory, or empty when none is available.
    pub output_directory: String,
    /// Where the output directory comes from.
    pub output_origin: String,
    /// Settings problem to show; empty when there is none.
    pub settings_message: String,
    /// Whether the recovery scan button can be used.
    pub recovery_enabled: bool,
    /// Short recovery scan result.
    pub recovery_message: String,
    /// Status line.
    pub status_message: String,
}

impl From<&StartupReport> for StartupView {
    fn from(report: &StartupReport) -> Self {
        let (output_directory, output_origin) = location_texts(&report.snapshot.output_location);
        let settings_message = report
            .snapshot
            .problem
            .as_ref()
            .map(|error| settings_error_message(error, report.settings_file.as_deref()))
            .unwrap_or_default();
        let RecoveryView {
            enabled: recovery_enabled,
            message: recovery_message,
            status: status_message,
        } = RecoveryView::from(report.recovery.as_ref());
        Self {
            output_directory,
            output_origin,
            settings_message,
            recovery_enabled,
            recovery_message,
            status_message,
        }
    }
}

/// Displayed directory (empty when none is available) and where it comes from.
pub fn location_texts(location: &OutputLocation) -> (String, String) {
    let origin = match location {
        OutputLocation::Chosen(_) => "Aus den gespeicherten Einstellungen.",
        OutputLocation::PlatformDefault(_) => {
            "Standardordner (keiner in den Einstellungen gespeichert)."
        }
        OutputLocation::Unavailable => {
            "Kein Speicherort verfügbar: weder gespeichert noch als Standardordner ermittelbar. \
             Wähle einen Ordner."
        }
    };
    let directory = location
        .directory()
        .map_or_else(String::new, |directory| directory.as_str().to_owned());
    (directory, origin.to_owned())
}

/// Recovery button state and texts after a scan attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryView {
    /// Whether the scan button can be used again.
    pub enabled: bool,
    /// Short recovery scan result.
    pub message: String,
    /// Status line.
    pub status: String,
}

impl From<Option<&RecoveryScan>> for RecoveryView {
    /// `None` means no output location was available, so nothing was scanned.
    fn from(scan: Option<&RecoveryScan>) -> Self {
        match scan {
            Some(scan) => {
                let (message, status) = recovery_messages(scan);
                Self {
                    enabled: true,
                    message,
                    status,
                }
            }
            None => Self {
                enabled: false,
                message: "Speicherort nicht verfügbar".to_owned(),
                status: "Temporäre Dateien können ohne Speicherort nicht geprüft werden."
                    .to_owned(),
            },
        }
    }
}

/// Short result and status line for a finished recovery scan.
pub fn recovery_messages(scan: &RecoveryScan) -> (String, String) {
    match scan {
        Ok(files) => (
            format!("{} temporäre Datei(en) gefunden", files.len()),
            if files.is_empty() {
                "Keine verwaisten temporären Dateien gefunden.".to_owned()
            } else {
                "Dateien bleiben unverändert; keine automatische Löschung.".to_owned()
            },
        ),
        Err(error) => (
            "Prüfung fehlgeschlagen".to_owned(),
            format!(
                "Recovery-Prüfung fehlgeschlagen: {}",
                port_error_message(error)
            ),
        ),
    }
}

fn port_error_message(error: &PortError) -> String {
    match error {
        PortError::PermissionDenied => "Zugriff verweigert.".to_owned(),
        PortError::SelectionCancelled => "Auswahl abgebrochen.".to_owned(),
        PortError::SourceUnavailable => "Quelle nicht verfügbar.".to_owned(),
        PortError::StorageExhausted => "Speicher voll.".to_owned(),
        PortError::Unsupported(_) => "Vorgang wird nicht unterstützt.".to_owned(),
        PortError::InvalidInput(_) => "Ungültiger Speicherort.".to_owned(),
        PortError::StorageFailed(_)
        | PortError::Failed(_)
        | PortError::CaptureFailed(_)
        | PortError::EncoderFailed(_)
        | PortError::PipelineOverrun { .. } => {
            "Der Speicherort konnte nicht gelesen werden.".to_owned()
        }
    }
}

/// Message after choosing a folder failed or was cancelled.
pub fn choose_directory_message(
    error: &ChooseDirectoryError,
    settings_file: Option<&Path>,
) -> String {
    match error {
        // The platform dialog reports "cancelled" and "could not be shown"
        // alike, so the text covers both.
        ChooseDirectoryError::Picker(PortError::SelectionCancelled) => {
            "Kein Ordner gewählt; der Speicherort bleibt unverändert. Falls kein Dialog \
             erschienen ist, fehlt der Desktop-Umgebung ein Dateidialog (XDG-Portal)."
                .to_owned()
        }
        ChooseDirectoryError::Picker(_) => {
            "Dieser Ordner kann nicht verwendet werden; der Speicherort bleibt unverändert."
                .to_owned()
        }
        ChooseDirectoryError::Settings(error) => settings_error_message(error, settings_file),
    }
}

/// German message for a settings error, naming the settings file if known.
pub fn settings_error_message(error: &SettingsError, settings_file: Option<&Path>) -> String {
    let file = settings_file.map_or_else(
        || "der Einstellungsdatei".to_owned(),
        |path| format!("„{}“", path.to_string_lossy()),
    );
    let defaults = "Es gelten die Standardeinstellungen; die Datei bleibt unverändert.";
    match error {
        SettingsError::LocationUnavailable => {
            "Der Ort der Einstellungsdatei konnte nicht ermittelt \
             werden (XDG_CONFIG_HOME/HOME bzw. APPDATA fehlt). Es gelten die Standardeinstellungen."
                .to_owned()
        }
        SettingsError::TooLarge { limit_bytes } => {
            format!("Einstellungen in {file} sind größer als {limit_bytes} Bytes. {defaults}")
        }
        SettingsError::Malformed { line } => format!(
            "Einstellungen in {file} sind fehlerhaft formatiert{}. {defaults}",
            line_suffix(*line)
        ),
        SettingsError::MissingSchemaVersion => {
            format!("Einstellungen in {file} enthalten keine schema_version. {defaults}")
        }
        SettingsError::UnsupportedSchemaVersion { found, supported } => format!(
            "Einstellungen in {file} nutzen Schema-Version {found}; diese Framelet-Version \
             unterstützt nur {supported}. {defaults}"
        ),
        SettingsError::SchemaMismatch { line } => format!(
            "Einstellungen in {file} enthalten einen unbekannten Schlüssel oder einen Wert \
             falschen Typs{}. {defaults}",
            line_suffix(*line)
        ),
        SettingsError::InvalidOutputDirectory(violation) => format!(
            "Der gespeicherte Speicherort in {file} ist ungültig: {}. {defaults}",
            violation_message(*violation)
        ),
        SettingsError::ReadFailed(failure) => format!(
            "{file} konnte nicht gelesen werden ({}). Es gelten die Standardeinstellungen.",
            io_failure_message(*failure)
        ),
        SettingsError::WriteFailed(failure) => format!(
            "Einstellungen konnten nicht in {file} gespeichert werden ({}); die bisherigen \
             Einstellungen sind unverändert.",
            io_failure_message(*failure)
        ),
    }
}

fn line_suffix(line: Option<std::num::NonZeroUsize>) -> String {
    line.map(|line| format!(" (Zeile {line})"))
        .unwrap_or_default()
}

fn violation_message(violation: OutputDirectoryViolation) -> &'static str {
    match violation {
        OutputDirectoryViolation::Empty => "der Pfad ist leer",
        OutputDirectoryViolation::TooLong => "der Pfad ist zu lang",
        OutputDirectoryViolation::ControlCharacter => "der Pfad enthält Steuerzeichen",
        OutputDirectoryViolation::NotAbsolute => "der Pfad ist nicht absolut",
        OutputDirectoryViolation::ParentComponent => "der Pfad enthält „..“",
    }
}

fn io_failure_message(failure: SettingsIoFailure) -> &'static str {
    match failure {
        SettingsIoFailure::PermissionDenied => "Zugriff verweigert",
        SettingsIoFailure::ReadOnly => "schreibgeschützt",
        SettingsIoFailure::StorageFull => "kein Speicherplatz frei",
        SettingsIoFailure::NotAFile => "am Einstellungsort liegt keine Datei",
        SettingsIoFailure::Other => "Ein-/Ausgabefehler",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::num::NonZeroUsize;
    use std::path::PathBuf;

    use framelet_core::SettingsSnapshot;
    use framelet_core::settings::RecordingSettings;

    use super::*;

    fn every_error() -> Vec<SettingsError> {
        let line = NonZeroUsize::new(3);
        let mut errors = vec![
            SettingsError::LocationUnavailable,
            SettingsError::TooLarge { limit_bytes: 65536 },
            SettingsError::Malformed { line },
            SettingsError::Malformed { line: None },
            SettingsError::MissingSchemaVersion,
            SettingsError::UnsupportedSchemaVersion {
                found: 9,
                supported: 1,
            },
            SettingsError::SchemaMismatch { line },
            SettingsError::SchemaMismatch { line: None },
        ];
        for violation in [
            OutputDirectoryViolation::Empty,
            OutputDirectoryViolation::TooLong,
            OutputDirectoryViolation::ControlCharacter,
            OutputDirectoryViolation::NotAbsolute,
            OutputDirectoryViolation::ParentComponent,
        ] {
            errors.push(SettingsError::InvalidOutputDirectory(violation));
        }
        for failure in [
            SettingsIoFailure::PermissionDenied,
            SettingsIoFailure::ReadOnly,
            SettingsIoFailure::StorageFull,
            SettingsIoFailure::NotAFile,
            SettingsIoFailure::Other,
        ] {
            errors.push(SettingsError::ReadFailed(failure));
            errors.push(SettingsError::WriteFailed(failure));
        }
        errors
    }

    fn report(
        location: OutputLocation,
        problem: Option<SettingsError>,
        recovery: Option<RecoveryScan>,
    ) -> StartupReport {
        StartupReport {
            snapshot: SettingsSnapshot {
                settings: RecordingSettings::default(),
                output_location: location,
                problem,
            },
            settings_file: Some(PathBuf::from("/cfg/framelet/settings.toml")),
            recovery,
        }
    }

    #[test]
    fn every_settings_error_has_a_distinct_german_message() {
        let errors = every_error();
        let messages: HashSet<String> = errors
            .iter()
            .map(|error| settings_error_message(error, None))
            .collect();
        assert_eq!(messages.len(), errors.len());
        for message in &messages {
            assert!(!message.contains("settings could not"), "{message}");
            assert!(message.contains("Einstellung"), "{message}");
        }
    }

    #[test]
    fn malformed_message_names_line_and_file() {
        let message = settings_error_message(
            &SettingsError::Malformed {
                line: NonZeroUsize::new(7),
            },
            Some(Path::new("/cfg/framelet/settings.toml")),
        );
        assert!(message.contains("Zeile 7"), "{message}");
        assert!(message.contains("/cfg/framelet/settings.toml"), "{message}");
    }

    #[test]
    fn write_failed_message_says_previous_settings_unchanged() {
        let message = settings_error_message(
            &SettingsError::WriteFailed(SettingsIoFailure::ReadOnly),
            None,
        );
        assert!(
            message.contains("bisherigen Einstellungen sind unverändert"),
            "{message}"
        );
    }

    #[test]
    fn unavailable_location_disables_recovery_and_explains_why() {
        let view = StartupView::from(&report(OutputLocation::Unavailable, None, None));
        assert!(!view.recovery_enabled);
        assert_eq!(view.output_directory, "");
        assert!(view.output_origin.contains("Kein Speicherort"));
        assert!(view.status_message.contains("ohne Speicherort"));
    }

    #[test]
    fn defaults_not_stored_shows_no_warning() {
        let default = framelet_core::settings::OutputDirectory::new(if cfg!(windows) {
            r"C:\Videos\Framelet"
        } else {
            "/home/user/Videos/Framelet"
        })
        .unwrap();
        let view = StartupView::from(&report(
            OutputLocation::PlatformDefault(default.clone()),
            None,
            Some(Ok(Vec::new())),
        ));
        assert_eq!(view.settings_message, "");
        assert!(view.recovery_enabled);
        assert_eq!(view.output_directory, default.as_str());
    }

    #[test]
    fn recovery_without_location_is_reported_and_stays_disabled() {
        let view = RecoveryView::from(None);
        assert!(!view.enabled);
        assert_eq!(view.message, "Speicherort nicht verfügbar");
    }

    #[test]
    fn finished_rescan_reenables_the_button() {
        assert!(RecoveryView::from(Some(&Ok(Vec::new()))).enabled);
        assert!(RecoveryView::from(Some(&Err(PortError::StorageExhausted))).enabled);
    }

    #[test]
    fn adapter_failure_text_is_never_shown() {
        let secret = "/home/someone/private adapter detail";
        let errors = [
            PortError::Unsupported(secret.to_owned()),
            PortError::InvalidInput(secret.to_owned()),
            PortError::Failed(secret.to_owned()),
        ];
        let statuses: HashSet<String> = errors
            .iter()
            .map(|error| recovery_messages(&Err(error.clone())).1)
            .collect();
        assert_eq!(statuses.len(), errors.len());
        for status in statuses {
            assert!(!status.contains(secret), "{status}");
            assert!(!status.contains("adapter"), "{status}");
        }
    }

    #[test]
    fn every_directory_choice_failure_says_nothing_changed() {
        for error in [
            ChooseDirectoryError::Picker(PortError::SelectionCancelled),
            ChooseDirectoryError::Picker(PortError::InvalidInput("detail".into())),
            ChooseDirectoryError::Settings(SettingsError::WriteFailed(SettingsIoFailure::ReadOnly)),
        ] {
            let message = choose_directory_message(&error, None);
            assert!(message.contains("unverändert"), "{message}");
            assert!(!message.contains("detail"), "{message}");
        }
    }

    #[test]
    fn recovery_failure_is_shown() {
        let (recovery, status) = recovery_messages(&Err(PortError::PermissionDenied));
        assert_eq!(recovery, "Prüfung fehlgeschlagen");
        assert!(status.contains("Zugriff verweigert"), "{status}");
    }
}
