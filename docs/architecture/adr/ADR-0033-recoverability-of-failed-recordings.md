# ADR-0033: Say what is left of a failed recording

- **Date:** 23 December 2026
- **Status:** Accepted — 23 December 2026, decided by the maintainer
- **Amends:** ADR-0021 (one more operation on the storage port)
- **Related:** ADR-0014, ADR-0017, ADR-0031; REQ-ERR-07, REQ-LIFE-05; roadmap D-3; issue #52

## Context

A failed recording keeps its temporary file. The application did not know whether that file holds anything, yet the window always said that the audio recorded so far remains. After a failure before the first block this was wrong. SPECIFICATION.md §9 asks to report whether the output is recoverable.

## Decision

1. The core gets the value `Recoverability`: `Possible` (the kept file holds data), `Nothing` (nothing was written), `Unknown` (the file could not be examined). The event `RecordingEvent::Failed` carries it.
2. `RecordingStoragePort::keep(&session)` ends the reservation of a failed recording, leaves the file untouched, and returns this value. Afterwards `abort` has no effect on the file and `publish` is refused.
3. The core calls `keep` on every failure after capture started. A failed start still removes the file and reports `Nothing`. If `keep` fails, the core reports `Unknown` and the original error; it never claims that something was saved.
4. `Possible` is deliberately not "playable". Storage looks at the size only; whether a player opens the file depends on where the encoder stopped. The window says "möglicherweise" (possibly).

## Alternatives

- **The media adapter reports recoverability:** rejected; it knows what it sent to the encoder, not what reached the file, and a publication can fail after the media adapter is done.
- **Open and check the file after a failure:** rejected for now; it needs a demuxer at the moment something already went wrong. It belongs to repairing files found at startup.
- **Remove empty files:** rejected; a failure never deletes anything (ADR-0014). They are counted at the next start.

## Consequences

- Every storage adapter has to implement `keep`; the shared contract suite checks it.
- A file that holds only a container header counts as `Possible`.
- The media adapter's encoder description became a value of the pipeline, so tests can put a failing step in front of the real encoder.

## Validation

- Core: `framelet_core::application::tests::every_failure_reports_what_is_left_of_the_recording`, `framelet_core::application::tests::a_failed_start_leaves_nothing_to_recover`.
- Storage contract: `framelet_storage::contract::filesystem_storage_keeps_failed_output_for_recovery`, and the same suite against the fake.
- Core, GStreamer, and file storage together: `framelet_media_gstreamer::failure_tests`. An encoder error, an end that takes too long, and a killed process are tested on Linux and Windows. The write error is real but tested on Linux only: the file system refuses to let the file grow.
- Window text: `framelet_desktop::recorder_view::tests::a_failed_recording_tells_what_is_left`.
