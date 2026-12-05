# Evidence record: mutation testing of framelet-core on main (CI)

- **Requirement IDs:** none directly; supports test-strength criterion A-9
- **Roadmap criterion:** A-9
- **Date:** 2026-11-29
- **Tester:** Maintainer (via Claude Code session), from GitHub Actions run logs
- **Commit SHA / build profile:** `e035633ab403dc21b0f4de24af13eea3e34434f3` (main, PR #29 merge) / debug (cargo-mutants default test profile)
- **Environment:** GitHub-hosted runner `ubuntu-24.04`; CI workflow "CI" run https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559 (job `mutants`: https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036308); no desktop/compositor needed
- **Hardware:** GitHub-hosted runner (not applicable / none)
- **Devices:** not applicable / none (core tests use fake ports only)
- **Runtime dependencies:** cargo-mutants 27.1.0; auto test timeout 20 s

## Procedure

1. CI job `mutants` runs the full (non-diff) step `cargo mutants -p framelet-core -j 2` on the committed SHA above.
2. Configuration `.cargo/mutants.toml` excludes `**/*_tests.rs` and `crates/core/src/contract/**` (test-only fakes and contract suites, ADR-0021/ADR-0022).
3. Read the step log summary line.

## Expected result

Zero missed mutants and zero timeouts, or every missed mutant justified in the referenced earlier record.

## Observed result

Log summary: `264 mutants tested in 6m: 165 caught, 99 unviable`.

The summary lists only non-zero categories, so 0 missed and 0 timeouts are derived from it (165 + 99 = 264, no other category listed). The job succeeded; cargo-mutants exits non-zero on missed mutants. Unviable mutants do not compile and are not test outcomes.

The earlier local run that this criterion builds on is recorded in [2026-11-27 Linux container: mutation testing of framelet-core](2026-11-27-linux-container-mutation-core.md), including the bounded-wait re-run (2026-11-28) and the removal of the single equivalent mutant (`timeline.rs` `active_elapsed`). That record shows no surviving mutant that needed justification on the final tree.

## Artifacts

CI job `mutants` uploads `mutants.out/` as artifact `mutants-out` (not committed; `.gitignore`).

## Verdict

Pass. The full mutation run on a committed SHA on `main` shows zero missed mutants and zero timeouts, satisfying the A-9 proof requirement.
