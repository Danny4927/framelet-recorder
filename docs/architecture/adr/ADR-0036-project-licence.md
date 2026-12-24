# ADR-0036: Framelet is licensed under MIT or Apache-2.0

- **Date:** 24 December 2026
- **Status:** Accepted — 24 December 2026, decided by the maintainer
- **Related:** ADR-0030, ADR-0031; REQ-SEC-02; roadmap D-5, H-5

> This is an engineering assessment, not legal advice.

## Context

`Cargo.toml` said MIT, the README said that no licence is granted, and there was no licence file. The repository is public. The dependencies set conditions for distributing the application, most of all Slint and GStreamer.

## Decision

1. **First-party code is licensed under `MIT OR Apache-2.0`,** at the user's choice. The texts are in `LICENSE-MIT` and `LICENSE-APACHE`. Contributions come in under the same terms.
2. **Slint is used under its Royalty-free License 2.0.** It asks for the `AboutSlint` widget in the application or the Slint badge on a public web page. The README shows the badge.
3. **No GPL component is bundled.** x264 stays excluded (ADR-0030).

## Consequences

- Dependencies keep their own licences. A distributed package has to meet all of them:
  - **Rust crates:** licence texts and copyright notices.
  - **GStreamer (LGPL):** the duties listed in ADR-0031.
  - **libvpx and libopus (BSD):** their notices.
- These notices do not exist yet. They are part of packaging (D-5), and must be there before the first binary release.
- If binaries are offered on another page than this repository, that page should show the badge as well.
- Anyone may use the code in closed-source software.
- Patents of third parties, for example on H.264 and AAC, are not covered. That question stays open (ADR-0030).

## Alternatives

- **MIT only:** shorter, but without an express patent grant from contributors.
- **GPL-3.0:** distributed forks would stay open and x264 could be bundled, but reuse is limited and a later change needs the consent of all contributors.
- **MPL-2.0:** keeps changes to Framelet's own files open; less common in the Rust ecosystem.
- **Slint under GPL-3.0:** no badge needed, but the distributed application as a whole would be under GPL-3.0.

## Validation

- `cargo deny check licenses` accepts the first-party crates and all dependencies.
- The badge is visible in the README.
