# ADR-0025: Move the serde pin to 1.0.230 and update crates hit by advisories and yanks

- **Date:** 11 December 2026
- **Status:** Accepted — 11 December 2026, requested by the maintainer on PR #73 ("Update the dependency"); the cargo-vet handling (decision 3) is a recorded deviation awaiting the maintainer's audit or trust decision, tracked in #74
- **Amends:** [ADR-0023](ADR-0023-toml-settings-persistence.md) decision 5 (exact `serde` version). The accepted text of ADR-0023 is not edited.
- **Related:** [quality gates](../quality-gates.md) (supply-chain audits); issue #74

## Context

The `dependency-audit` CI job failed on `main`'s unchanged lockfile on 11 December 2026 because of upstream events:

| Crate | Locked | Problem |
|---|---|---|
| `serde_json` (build-only, via `i-slint-core-macros`) | 1.0.154 | RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659 (published 2026-12-06; fixed in ≥ 1.0.157) |
| `serde`, `serde_core`, `serde_derive` | 1.0.229 | yanked from crates.io |
| `owned_ttf_parser` (via `ab_glyph` → `sctk-adwaita`) | 0.25.1 | yanked |

`serde` 1.0.229 cannot be replaced by `cargo update` because `crates/settings/Cargo.toml` pins `serde = "=1.0.229"` (ADR-0023 decision 5).

## Decision

1. `crates/settings` pins `serde = "=1.0.230"` (feature `derive`), the next non-yanked release. Exact pinning stays, for the reasons in ADR-0023.
2. `Cargo.lock` moves to `serde`/`serde_core`/`serde_derive` 1.0.230, `serde_json` 1.0.157, `owned_ttf_parser` 0.25.3 and `ab_glyph` 0.2.33. `ab_glyph` 0.2.32 does not compile against `owned_ttf_parser` 0.25.2 or 0.25.3 (private field `face`), and 0.2.33 requires `owned_ttf_parser` ^0.25.3. No other package changes.
3. **cargo-vet:** no imported audit set (Bytecode Alliance, Google, Mozilla, Zcash) covers the new versions. All six crates were already in the unaudited baseline (`[[exemptions]]` from `cargo vet init`). Their exemptions are **moved** to the new versions, as was done for `pin-project-lite`. This is a deviation, **not an audit**: the crates stay unaudited baseline. `cargo vet suggest` shows that importing the `isrg` audit set would shrink the `serde` 1.0.219 → 1.0.230 delta to 172 lines, and that Mozilla and the Bytecode Alliance trust the publisher `dtolnay`. Importing `isrg`, trusting `dtolnay`, or certifying the deltas is a trust-policy decision left to the maintainer (#74).

## Dependency review (AGENTS.md policy)

| Item | Finding |
|---|---|
| Need | Fix three RustSec vulnerabilities and three yanked versions that fail the blocking dependency gate |
| Maintenance | Patch releases by the same publishers as the locked versions (`dtolnay` for serde/serde_json, `alexheretic` for owned_ttf_parser per `cargo vet suggest`) |
| Licence | Unchanged licences; `cargo deny check` licenses ok |
| Advisories | After the update: `cargo audit --deny unsound` no vulnerabilities (7 allowed unmaintained warnings, all from the existing Slint graph); `cargo deny check` advisories, bans, licenses, sources ok |
| Transitive dependencies | None added or removed; versions of six existing packages change (`ab_glyph` comes in via `sctk-adwaita`) |
| Unsafe / FFI | Not reviewed line by line (see decision 3); no new crate enters the graph |
| Platforms | Pure Rust crates; Linux and Windows CI jobs run the full test suite |

## Alternatives

- **Unpin serde in `crates/settings`:** rejected here; ADR-0023 pins it deliberately, and changing that policy is a separate decision.
- **Certify the deltas now:** not done without a real line-by-line review; a certification would claim an audit that did not happen.
- **Ignore the advisories in `deny.toml`/`cargo audit`:** rejected; it would weaken the gate.

## Consequences

- The dependency gate is green again on this lockfile.
- The unaudited baseline does not shrink; #74 stays open until the maintainer decides decision 3.

## Validation

- Local run on 11 December 2026 (cargo-audit 0.23.0, cargo-deny 0.22.3, cargo-vet 0.10.4): `cargo audit --deny unsound` passes, `cargo deny check` passes, `cargo vet --locked` succeeds.
- `cargo test --workspace --locked` passes, including the settings adapter's malformed-input and deep-nesting tests; CI jobs "linux", "windows" and "dependency-audit" on PR #73.
