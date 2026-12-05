# Evidence record: foundation verified by green main CI run

- **Requirement IDs:** none directly; supports roadmap criterion A-V1 (former Phase 0 and Phase 1 verification)
- **Roadmap criterion:** A-V1
- **Date:** 2026-11-29
- **Tester:** Maintainer (via Claude Code session), from GitHub Actions run logs
- **Commit SHA / build profile:** `e035633ab403dc21b0f4de24af13eea3e34434f3` (main, PR #29 merge) / CI profile as configured in `.github/workflows/ci.yml`
- **Environment:** GitHub-hosted runners: `ubuntu-24.04` for Linux jobs, `windows-latest` for the Windows job (per `.github/workflows/ci.yml`); CI workflow "CI" run https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559 (conclusion: success)
- **Hardware:** GitHub-hosted runners (not applicable / none)
- **Devices:** not applicable / none
- **Runtime dependencies:** as pinned by the workflow and `Cargo.lock`; cargo-mutants 27.1.0 (mutation job only)

## Procedure

1. Open the CI run above on the main commit.
2. Confirm the conclusion is success and that each required job is success:
   - linux: https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036374
   - windows: https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036360
   - security: https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036060
   - dependency-audit (commands per `.github/workflows/ci.yml`: `cargo audit --deny unsound`, `cargo deny check`, `cargo vet --locked`): https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036265
   - coverage: https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036259
   - mutants: https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036308
   - poc (microphone-cpal): https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036270
   - poc (wayland-portal): https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036327
   - poc (media-gstreamer): https://github.com/Danny4927/framelet-recorder/actions/runs/46285483559/job/141417036329

## Expected result

A green run on `main` covering Linux and Windows builds and tests, and the security and dependency audits (cargo audit, cargo deny, cargo vet).

## Observed result

Run conclusion `success` on 2026-11-29; all nine jobs listed above report `success`.

## Artifacts

CI run and job logs as linked above. No captured content.

## Verdict

Pass. The foundation checks pass on a committed `main` SHA on both platforms, with audits.
