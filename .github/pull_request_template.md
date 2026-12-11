<!-- Title: Conventional Commit, e.g. "feat(core): add recording timeline". -->

## Summary

<!-- What changed and why, in the ubiquitous language. -->

Closes #<!-- issue number -->

## Proof

<!-- One row per acceptance criterion of the linked issue. Name the exact proof:
     an automated test (`crate::module::tests::name`), a CI job ("CI job \"linux\""),
     an evidence record (docs/verification/evidence/...), or "review". A criterion
     that still needs real-device evidence says "pending real-device evidence" and
     keeps the issue open. Remove every comment before marking the PR ready;
     pr-policy rejects placeholders. This section is copied into the issue on merge. -->

| Criterion | Proof | Result |
|---|---|---|
| <!-- C-3 no silent audio loss --> | <!-- `framelet_core::...::tests::...` --> | <!-- passes locally / CI --> |

## Required checks

<!-- Each as passed, failed (with output) or not configured (AGENTS.md). -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo audit` / `cargo deny check` / `cargo vet` (if dependencies changed)

## Slice Definition of Done (Phase C onwards, roadmap)

- [ ] Reachable in the running desktop app with real state and typed error feedback
- [ ] Not-yet-implemented controls visibly disabled with an explanation
- [ ] Composition root is the only place constructing the new adapter
- [ ] No capture, encoding, enumeration or filesystem work on the UI thread
- [ ] Adapter passes the shared port contract suite
- [ ] Traceability rows, manual procedure and evidence records updated
- [ ] Previously working UI flows still pass their procedures
- [ ] arc42, roadmap and affected ADRs updated in this PR

## Agent report

<!-- Tiers used, escalations, review rounds, open MINOR findings. "n/a" for human-only PRs. -->
