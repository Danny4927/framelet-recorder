# ADR-0040: Restore or discard interrupted recordings

- **Date:** 27 December 2026
- **Status:** Proposed
- **Amends:** ADR-0014 and ADR-0033 (what happens to kept temporary files)
- **Related:** REQ-STOR-03, REQ-STOR-10, REQ-STOR-12

## Context

After a crash the recording is still there as `.framelet-pending-*.part`, and it is playable up to about the last second (ADR-0031). Framelet only counted such files; users had to find and rename a hidden file. The count was also made by the composition root and not through a port.

## Decision

1. The core owns `RecordingRecoveryPort` and the use case `RecoveryApplication` with `find`, `restore`, and `discard`. The storage crate implements the port.
2. The window lists interrupted recordings with time and size. **Restore** gives the file a visible name; **discard** deletes it after a confirmation. Nothing happens without a click.
3. The extension follows from the first bytes of the file (WebM, MP4 with a picture, M4A). An empty or unknown file is never offered as a recording; it stays or can be discarded.
4. Restoring links the file to a new name and then removes the old one, as publication does. An existing recording is never replaced.
5. A file that is still being written, for example by a second Framelet, is neither listed nor touched. On Windows this is checked by asking for exclusive access; elsewhere the recording holds an advisory lock (`File::try_lock`). On file systems without locks this protection is missing.
6. Only names Framelet creates itself are accepted, without any folder part.

## Consequences

- "Restored" means visible, not repaired: the end is missing, and players may show a wrong length for an MP4 file.
- The debt "scan calls the concrete adapter" in arc42 §11 is settled.

## Validation

`framelet_storage::recovery::tests::a_restored_recording_keeps_its_content_under_a_visible_name`, `framelet_storage::recovery::tests::restoring_never_replaces_a_recording`, `framelet_storage::recovery::tests::a_file_in_use_is_neither_listed_nor_touched`, `framelet_core::recovery::tests::an_empty_file_is_never_presented_as_a_recording`, `framelet_desktop::settings_jobs::tests::an_interrupted_recording_is_restored_or_discarded_and_the_folder_checked_again`; a killed process on Windows in the [evidence](../../verification/evidence/2026-12-27-windows-all-modes.md). The lock on Linux is covered by the same tests in CI only.
