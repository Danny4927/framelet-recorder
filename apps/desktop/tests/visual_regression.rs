#![deny(unsafe_code)]
#![allow(missing_docs)]

use std::path::Path;

use slint::ComponentHandle;
use slint_snapshot::{
    SnapshotRuntime,
    testing::{SnapshotAssertion, SnapshotMode, SnapshotStore},
};
slint::include_modules!();

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Renders the window in a state and compares it with its reference.
///
/// One test covers every state because the platform can be set up only once
/// per process.
#[test]
fn main_window_states_match_references() -> TestResult {
    if std::env::var_os("FRAMELET_RUN_VISUAL_TESTS").is_none() {
        return Ok(());
    }

    let runtime = SnapshotRuntime::new()?;
    let mode = SnapshotMode::from_env()?.unwrap_or_default();
    // A new window per state: changing a shown window would start colour
    // transitions of the controls and make the picture depend on time.
    let compare = |name: &str, set_state: &dyn Fn(&MainWindow)| -> TestResult {
        let window = MainWindow::new()?;
        set_state(&window);
        runtime.set_size(window.window(), (760, 680), 1.0)?;
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let store = SnapshotStore::new(
            manifest_dir.join("tests/snapshots"),
            manifest_dir.join("../../target/slint-snapshots"),
        );
        SnapshotAssertion::try_new(name, runtime.render(window.window())?)?
            .store(store)
            .mode(mode)
            .assert_match();
        Ok(())
    };
    compare("main-window/default", &|_| {})?;
    compare("main-window/recording", &|window| {
        show_loaded_settings(window);
        window.set_phase("recording".into());
        window.set_headline("Aufnahme läuft  00:42".into());
    })?;
    // Every message at once must not push the controls out of the window.
    compare("main-window/messages", &|window| {
        show_loaded_settings(window);
        window.set_result_tone("error".into());
        window.set_result_message(
            "Nicht gespeichert: Das Mikrofon wurde getrennt oder liefert keinen Ton mehr. Prüfe \
             die Verbindung und aktualisiere die Liste. Der bis dahin aufgenommene Ton bleibt als \
             temporäre Datei (.part) im Speicherort."
                .into(),
        );
        window.set_settings_message(
            "Einstellungen konnten nicht gespeichert werden (schreibgeschützt); die bisherigen \
             Einstellungen sind unverändert. Diese Meldung ist lang genug für zwei Zeilen im \
             Fenster."
                .into(),
        );
        window.set_microphone_message("Meldung zu den Mikrofonen.".into());
        window.set_status_message("Statuszeile".into());
    })
}

fn show_loaded_settings(window: &MainWindow) {
    window.set_settings_busy(false);
    window.set_microphones_busy(false);
    window.set_microphone_message("".into());
    window.set_microphones(slint::ModelRc::new(slint::VecModel::from(vec![
        "Testmikrofon".into(),
    ])));
    window.set_microphone_index(0);
    window.set_output_directory("/home/user/Videos/Framelet".into());
    window.set_output_origin("Aus den gespeicherten Einstellungen.".into());
    window.set_recovery_enabled(true);
    window.set_recovery_message("0 temporäre Datei(en) gefunden".into());
}
