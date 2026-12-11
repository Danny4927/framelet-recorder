# ADR-0024: GitHub issues as the work queue, with proof of delivery in every issue

- **Date:** 11 December 2026
- **Status:** Accepted — 11 December 2026, decided by the maintainer. Supersedes the "Planning and tracking policy" of the [roadmap](../implementation-roadmap.md) and the former wording of SPECIFICATION.md §4.7 (REQ-PROC-02); amends [ADR-0022](ADR-0022-cargo-mutants-mutation-testing.md) decision 3 (full mutation run moves from every push to `main` to a weekly schedule)
- **Related:** [agentic workflow](../../workflows/agentic-workflow.md); [quality gates](../quality-gates.md); [verification framework](../../verification/README.md); ADR-0018 (re-sequencing)

## Context

Until now, all planning lived in Markdown files and GitHub Issues were explicitly forbidden. That kept the plan reviewable, but it left no queue that agents can pick up work from, no place where a single deliverable's discussion, status and outcome are visible together, and no automated link between "this criterion is done" and the evidence for it. The work is increasingly done by coding agents (Claude Code with the tiered `/deliver` workflow). Their output is cheap; showing that it is correct is the bottleneck. Every delivery therefore has to carry its own proof, and that proof has to be checked by machines first and by the maintainer last.

Constraints that remain: the roadmap's exit criteria, the traceability matrix and evidence records stay the authority for *what* proves a requirement (verification framework); no network service, accounts or cloud features are added to the product (this decision concerns development tooling only); the maintainer is the only person who merges.

## Decision

1. **Issues are the work queue.** Every open roadmap deliverable or exit criterion, bug, and other planned change is a GitHub issue created from a template in `.github/ISSUE_TEMPLATE/`. Each roadmap issue names its roadmap IDs (e.g. `C-3`) and requirement IDs (`REQ-…`), lists acceptance criteria with the proof each needs, and names the agent tier. Phases are GitHub milestones (`Phase A` … `Phase H`).
2. **The Markdown documents remain the source of truth for scope and proof.** SPECIFICATION.md, the roadmap (phases, exit criteria, proof column), arc42, ADRs, the traceability matrix and evidence records are still updated in the delivering pull request. The roadmap links each open criterion to its issue; an issue never redefines a criterion.
3. **One issue, one pull request.** A pull request closes its issue with `Closes #N`, has a Conventional Commit title and a `## Proof` table with one row per acceptance criterion naming the test (`crate::module::tests::name`), CI job or evidence record that proves it. The `pr-policy` workflow (`scripts/check-pr-policy.py`) rejects a pull request without these, and flags weakened safeguards (ignored or removed tests, new lint `allow`s, removed `forbid(unsafe_code)`, `continue-on-error`, new cargo-vet exemptions, changed `deny.toml`) and dependency or port changes without an ADR. The maintainer can waive a finding only with the labels `policy-reviewed`, `adr-not-needed` or `no-issue`.
4. **Proof is posted in the issue.** When a pull request is merged, the `issue-proof` workflow posts a proof comment on every issue it closes: merge and head commit, the result of every CI check on the head commit, and the pull request's proof table. If a required check (`ci-success`, `pr-policy`) did not pass or the proof table is missing, the issue is reopened with the label `proof-missing`. An issue closed as *completed* without a proof comment from that workflow or the owner is reopened. Closing as *not planned* is always possible.
5. **Real-device criteria stay open until the record exists.** CI cannot produce real-device evidence. A pull request may deliver the code and the procedure; the issue stays open (or a follow-up issue labelled `needs-real-device` is created) until the maintainer links the evidence record.
6. **Automation around the queue** (all in `.github/workflows/`):
   - `ci.yml` — the existing gates plus `workflow-lint` (actionlint, zizmor) and the aggregate required check `ci-success`; third-party actions are pinned to commit SHAs; every job has a timeout.
   - `pr-policy.yml` — decision 3.
   - `issue-proof.yml` — decision 4.
   - `claude-review.yml` — an independent Claude reviewer with fresh context comments on every non-draft pull request (read-only, comment-only). It complements, never replaces, the deterministic gates and the maintainer.
   - `claude-implement.yml` — when the **repository owner** adds the label `agent-ready`, Claude runs `/deliver` for that issue and opens a pull request. Commits use the Claude GitHub App token so CI runs on them. One run at a time, bounded turns and timeout; no merge permission is used.
   - `scheduled.yml` — weekly, report-only: cargo audit/deny/vet against `main`, the full mutation run on `framelet-core` (moved here from every push to `main`), and a Claude documentation-gardening pass that reports drift between docs, issues and code into one `report` issue.
   - `dependabot.yml` — weekly grouped updates for GitHub Actions and Cargo; updated crates still need cargo-vet coverage.
7. **Branch protection** is defined as code in `.github/rulesets/main.json` (pull request required, squash only, linear history, no force-push or deletion, required checks `ci-success` and `pr-policy`, review threads resolved) and applied by the maintainer.

## Alternatives

- **Keep Markdown-only planning:** rejected; no queue for agents and no per-delivery proof trail.
- **Issues as the only source of truth (drop the roadmap/traceability files):** rejected; issues are not versioned with the code, cannot be checked by `check-traceability.py`, and an agent with write access could change them silently.
- **External project tool (Jira, Linear):** rejected; adds an account and a service outside the repository, and agents cannot see it from the checkout.
- **Autonomous merge of agent pull requests:** rejected; no evaluated source recommends it, and the maintainer's merge is the final gate.
- **LLM review as the only check:** rejected; deterministic checks run first, the LLM review is advisory.

## Consequences

- The issue history shows for every delivered item what was delivered, on which commit, with which checks and which evidence; closing without proof is undone automatically.
- Pull requests need slightly more ceremony (issue link, proof table); human-only trivial changes can use the `no-issue` label.
- `claude-review`, `claude-implement` and documentation gardening need the repository secret `CLAUDE_CODE_OAUTH_TOKEN` and the Claude GitHub App; without the secret the review and gardening jobs skip with a message and the implement job fails visibly.
- Issue text is untrusted input for agents (the repository is public). Only the owner's label starts an implementation run, and the agents treat issue text as data.
- The full mutation run no longer runs on every push to `main`; pull requests still mutate their core diff, and the weekly run reports regressions.

## Validation

- `scripts/test_check_pr_policy.py` and `scripts/test_issue_proof.py` (run in CI step "Test the PR policy and issue proof scripts") cover the policy rules and the proof comment logic, including untrusted proof markers and failed required checks.
- The first pull request merged after this decision must produce a proof comment on its issue; that comment is the end-to-end check of decision 4.
