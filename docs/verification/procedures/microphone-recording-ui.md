# Manual UI procedure: microphone recording (roadmap C1, C2)

Status: **written; not executed in a reference environment.** A run in a Linux
container with a virtual microphone is recorded in
[2026-12-23-linux-container-microphone-wav.md](../evidence/2026-12-23-linux-container-microphone-wav.md);
a later one with WebM in
[2026-12-23-linux-container-microphone-webm.md](../evidence/2026-12-23-linux-container-microphone-webm.md);
they do not replace ENV-L1/L2 and ENV-W10/W11 records with real microphones.

Covers REQ-MODE-MIC, REQ-MEDIA-02, REQ-UX-01 to REQ-UX-08, REQ-LIFE-12, REQ-STOR-03,
REQ-STOR-04, REQ-STOR-06, REQ-CFG-03, REQ-ERR-02, REQ-ERR-06, and criteria C-1,
C-2, C-5, C-6, D-2. Use [TEMPLATE.md](../evidence/TEMPLATE.md) for the record. Never
commit the recordings themselves.

Preparation: build and start Framelet as described in the [README](../../../README.md#development-workspace).

Optional check before the UI steps, with the real device:
`FRAMELET_MICROPHONE_TEST="<part of the name>" cargo test -p framelet-capture-audio --test device`.

| # | Action | Expected |
|---|---|---|
| 1 | Start Framelet without a settings file | "Mikrofon" is selected, the other modes are greyed out as "Noch nicht verfügbar". The folder is the system's videos folder plus `Framelet`. The list holds the connected microphones and no speakers or monitors. The storage area says that recordings are saved as M4A (Windows) or WebM (Linux); on Windows without an AAC encoder it warns and names WebM. |
| 2 | Choose a microphone, press "Aufnahme starten" | "Aufnahme startet in 3 …", 2, 1, then "Aufnahme läuft" with the elapsed time. Speak a counted sentence. |
| 3 | Press "Pausieren", speak, press "Fortsetzen" | The time stands still during the pause. The text spoken during the pause is missing from the file. |
| 4 | Press "Stoppen und speichern" | "Gespeichert:" with the path appears only at the end. The file is `.m4a` on Windows and `.webm` on Linux and plays completely, with seeking, in two players that do not share a decoder; note both with their versions (D-2). `ffprobe` shows the duration displayed (less than one second of difference). |
| 5 | Start again and press "Abbrechen" during the countdown | "Es wurde nichts aufgenommen"; no new file in the folder. |
| 6 | Start, press "Verwerfen …" | A warning asks for confirmation. "Behalten" continues the recording. "Endgültig löschen" removes it; no file and no `.part` file remain. |
| 7 | Turn the countdown off, restart Framelet | The checkbox stays off; recording starts at once. |
| 8 | "Ordner wählen …", choose a folder | The folder is shown, used by the next recording, and still set after a restart. Cancelling the dialog changes nothing. The window stays usable while the dialog is open. |
| 9 | Make `settings.toml` read-only, choose another folder | A message says that saving failed; the previous folder stays. |
| 10 | Unplug the microphone while recording (USB) | Within about five seconds "Nicht gespeichert: Das Mikrofon wurde getrennt …". "Temporäre Dateien prüfen" finds one file. Renamed to `.webm` (Linux) or `.m4a` (Windows), it plays up to about the last second before the disconnect. |
| 11 | Choose a folder without write permission and record | "In den Speicherort darf nicht geschrieben werden"; no recording starts. |
| 12 | Close the window while recording | The recording is saved before the program ends. |
| 13 | End the process forcibly while recording, restart | One temporary file is reported, unchanged. Renamed to `.webm` or `.m4a`, it plays up to about the last second before the end. |
| 14 | Deny microphone access (Windows: Settings → Privacy → Microphone) and record | A message names the missing permission and where to allow it. |
| 15 | Record for 10 minutes (standard run) | No warning about missing audio; duration as displayed; memory use stays constant. |

During every step the window can be moved and reacts to input.
