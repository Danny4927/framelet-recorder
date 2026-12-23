# Manual UI procedure: settings at startup (roadmap C2)

Status: **written, not executed.** No evidence record exists for this
procedure yet. Executing it produces an evidence record under
[`../evidence/`](../evidence/) using [TEMPLATE.md](../evidence/TEMPLATE.md),
naming the commit SHA, build profile, and environment (ENV-L1/L2, ENV-W10/W11).
Only then may REQ-CFG-03 and REQ-STOR-03 in
[traceability.md](../traceability.md) be raised to `ui-integrated`.

Covers REQ-CFG-01, REQ-CFG-03, REQ-STOR-03 and the startup sequence in
arc42 §6.5. Folder selection and saving settings are covered by
[microphone-recording-ui.md](microphone-recording-ui.md).

Settings file: Linux `$XDG_CONFIG_HOME/framelet/settings.toml` (or
`$HOME/.config/framelet/settings.toml`); Windows
`%APPDATA%\Framelet\settings.toml`. Record a SHA-256 of the file before and
after each step that has a file; it must not change.

| # | Setup | Expected |
|---|---|---|
| 1 | No settings file | No warning in SPEICHERORT; origin says "Standardordner"; recovery scan runs and its result is shown. No settings file is created. |
| 2 | File `schema_version = 1` + `output_directory = [` (malformed TOML) | Amber warning naming the file path and "Zeile 2"; defaults apply; platform default directory shown; file unchanged. |
| 3 | File with `schema_version = 1` and `output_directory = "relative/dir"` (out of range) | Warning "Der gespeicherte Speicherort … ist ungültig: der Pfad ist nicht absolut"; defaults apply; file unchanged. |
| 4 | File with `schema_version = 99` | Warning names schema version 99 and the supported version; file unchanged. |
| 5 | Linux: start with `XDG_CONFIG_HOME` and `HOME` unset (`env -u XDG_CONFIG_HOME -u HOME`) | Warning "Der Ort der Einstellungsdatei konnte nicht ermittelt werden"; with no default output base the button "Temporäre Dateien prüfen" is disabled and the status explains that no location is available. Windows equivalent: unset `APPDATA`; the videos folder is still found, so the second half does not apply. |
| 6 | Valid file with `output_directory` set to an existing absolute directory containing a leftover `.framelet-*.part` file (create one by hand) | Directory and origin "Aus den gespeicherten Einstellungen" shown; scan reports 1 file; the file is not deleted. Pressing "Temporäre Dateien prüfen" rescans the same directory. |
| 7 | Responsiveness: settings directory on a slow or hung mount (for example an unresponsive network share or a FUSE mount that blocks reads) | The window appears and can be moved and resized while the settings load; the scan button stays disabled until the result arrives. |

Do not include captured content or personal paths in the evidence record
beyond what the procedure needs.
