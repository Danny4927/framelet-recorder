# Evidence record: mutation testing of framelet-core

- **Requirement IDs:** none directly; supports test-strength criterion A-9
- **Roadmap criterion:** A-9
- **Date:** 2026-11-27
- **Tester:** coding agent (Claude Code), awaiting maintainer review
- **Commit SHA / build profile:** working tree on top of `6205b0c0bfe51c94703abc648bd5eaef96896161` containing the tests added with this record (uncommitted at run time; re-run after merge for the merge commit) / debug (cargo-mutants default test profile)
- **Environment:** Linux cloud container, Ubuntu 24.04.5 LTS, kernel 6.18.44, 4 vCPUs; no desktop/compositor needed
- **Hardware:** container vCPUs; no GPU used
- **Devices:** none (core tests use fake ports only)
- **Runtime dependencies:** rustc 1.100, cargo-mutants 27.1.0 (`cargo install --locked cargo-mutants@27.1.0`)

## Procedure

1. `cargo install --locked cargo-mutants@27.1.0`
2. Configuration `.cargo/mutants.toml` excludes `**/*_tests.rs` and `crates/core/src/contract/**` (test-only fakes and contract suites, ADR-0021/ADR-0022).
3. `cargo mutants -p framelet-core -j 2`

## Expected result

Zero missed mutants, or every missed mutant justified as equivalent below.

## Observed result

First run (before new tests): 256 mutants; 134 caught, 26 missed, 94 unviable, 2 timeouts. The misses were untested `Display`/`Debug` impls, accessors (`RecordingId::value`, `includes_microphone`, `as_nanos`, `duration_nanos`, `StorageSessionId::as_str`), `RecordingSession::resume`, `recv_timeout` predicate, and a timeline comparison. Tests were added in `domain.rs`, `ports.rs`, `timeline_tests.rs`, `data_plane_tests.rs` and `application_tests.rs` (exact messages, round-trip values, resume transition, immediate `recv_timeout` with a queued item, sink drop visible to the monitor, first sample at a closed pause start).

Final run: **256 mutants tested in 5 m: 159 caught, 1 missed, 94 unviable, 2 timeouts.**

- Unviable (94): mutants that do not compile (for example `Default::default()` for types without `Default`); not test outcomes.
- Timeouts (2, superseded by the 2026-11-28 re-run below): `data_plane.rs:242 Shared<T>::end with ()` and `data_plane.rs:373 <impl Drop for VideoSink>::drop with ()`. With the stream end never recorded, consumer tests waiting for `Received::Ended` block until cargo-mutants' timeout; the test suite does not pass, so the mutants are detected. `dropping_a_video_sink_is_visible_to_its_monitor` fails on them as well, but the run is aborted by the hanging tests first.

### Justified survivor (superseded: the mutant no longer exists after the 2026-11-28 follow-up below)

| Mutant | Why it is equivalent |
|---|---|
| `timeline.rs:282:37` replace `<` with `<=` in `RecordingTimeline::active_elapsed` (`let covered_end = if ts < segment.end { ts } else { segment.end };`) | The two branches differ only when `ts == segment.end`, and then both yield the same value (`ts` and `segment.end` are equal). No observable behaviour can change. `inside` is computed on the next line independently of this expression. |

### Re-run 2026-11-28: bounded waits

CI job `mutants` (PR diff run) exited with code 3: 135 tested, 61 caught, 70 unviable, 4 timeouts (`data_plane.rs:219 Shared<T>::admit with ()`, `:242 Shared<T>::end with ()`, `:269 && with || in Shared<T>::recv_timeout`, `:373 <impl Drop for VideoSink>::drop with ()`). Timeouts fail the job, so they were turned into caught mutants by bounding every blocking wait in `data_plane_tests.rs` (production code unchanged):

- `recv_timeout_wakes_on_item_and_on_end`: waits use `WAIT_BOUND` (3 s) instead of 10 s.
- `concurrent_producer_never_exceeds_capacity`: polls with 100 ms `recv_timeout` under an overall 3 s deadline that fails an assertion, instead of looping on 10 s waits forever when the stream never ends or never fills.
- `recv_timeout_returns_a_queued_item_without_waiting`: 8 s timeout, asserts elapsed < 6 s (slack for loaded CI, below the 20 s mutants test timeout).

No other test or fake blocks: the contract suites, application tests and the media fake's drain use `try_recv` only.

Results on the working tree (on top of `6205b0c`, uncommitted):

- `cargo mutants -p framelet-core -j 2 -f crates/core/src/data_plane.rs`: **86 tested: 36 caught, 50 unviable, 0 missed, 0 timeouts.**
- `cargo mutants -p framelet-core -j 2`: **267 tested in 6 m: 167 caught, 1 missed, 99 unviable, 0 timeouts.** The one miss is the justified equivalent `timeline.rs:282:37` below.

## Artifacts

`mutants.out/` is not committed (`.gitignore`); CI job `mutants` uploads it as artifact `mutants-out`.

## Verdict

> Superseded for A-9 by [2026-11-29-ci-main-mutation-core.md](2026-11-29-ci-main-mutation-core.md) (full CI mutation run on `main` commit `e035633`). The text below is the historical local record.

Pass on the uncommitted working tree: zero unjustified surviving mutants. This record is not the proof for ticking A-9: that requires ADR-0022 acceptance and a recorded mutation run on a committed SHA (the `mutants` CI full run on `main`).

### Follow-up 2026-11-28: equivalent mutant removed

`timeline.rs` `active_elapsed` now computes `covered_end` as `ts.min(segment.end)` instead of an `if ts < segment.end` expression. Behaviour is identical (the branches only differed at `ts == segment.end`, where both yield the same value), and the previously justified equivalent mutant `timeline.rs:282:37` no longer exists. `cargo mutants -p framelet-core -j 2 -f crates/core/src/timeline.rs` on the uncommitted working tree: 57 mutants, 46 caught, 11 unviable, 0 missed, 0 timeouts. Combined with the bounded-wait re-run above, no mutant of `framelet-core` is expected to survive or time out; a run on a committed SHA (CI full run on `main`) is still required before A-9 is ticked.
