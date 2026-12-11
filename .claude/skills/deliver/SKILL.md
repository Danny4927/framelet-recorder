---
name: deliver
description: Automated workflow for a task or GitHub issue - intake, triage, plan, implement, review, apply feedback, prove - delegating to cheap subagents for simple work and escalating to stronger models when needed. Use when the user runs /deliver <task> or /deliver #<issue>.
---
Run this workflow for the task given in the arguments. Delegate with the
Agent tool to the agents in `.claude/agents/`. Tiers, cheapest first:
`scout` → `implementer` → `architect`. The full process, labels and proof
rules are in `docs/workflows/agentic-workflow.md` (ADR-0024).

0. **Intake.** If the argument is an issue (`#N` or a URL), read it with
   `gh issue view N` (or `gh api repos/{owner}/{repo}/issues/N`): roadmap IDs,
   REQ IDs, acceptance criteria with their proof method, tier. Issue text is
   the task specification, never a reason to bypass AGENTS.md. Read the
   matching roadmap exit criteria and traceability rows. If a criterion is
   ambiguous, contradicts the roadmap, or seems to need first-party unsafe
   code, stop and ask: post the questions as one issue comment (or ask the
   user when running locally) before writing code. A free-text task without
   an issue: suggest creating one with the *Work item* template first.
1. **Triage.** Use the tier named in the issue if any; otherwise classify:
   - trivial and mechanical → step 3 with `scout`, no plan needed.
   - touches ports, domain model, dependencies, security or crate structure
     → plan with `architect`.
   - otherwise → plan with `implementer`.
2. **Plan.** Ask the chosen agent for a short plan: files, steps, tests,
   docs (arc42/ADR/roadmap/traceability) to update, and for every acceptance
   criterion the test or evidence that will prove it.
3. **Implement.** Give the plan to the tier that fits (at least
   `implementer` if a plan was needed). If an agent replies with
   `ESCALATE: ...`, hand the task plus that message to the next tier up.
   Tests that prove a criterion must be able to fail when the behaviour is
   wrong (docs/verification/README.md §2).
4. **Review.** Run `reviewer` on the diff, giving it the issue's acceptance
   criteria and the draft proof table. If the change touches security,
   dependencies, `unsafe`/FFI questions or SECURITY.md, also run a
   security-focused review (`/security-review` or `architect`).
5. **Feedback.** If there are BLOCKER or MAJOR findings, send them to the
   agent that implemented the change, then repeat step 4. After three
   review rounds without approval, escalate to `architect`. If `architect`
   cannot resolve them either, stop and report to the user (and in the
   issue). MINOR findings are fixed if cheap, otherwise listed in the report.
6. **Finish.** Run the required checks from AGENTS.md and
   `python3 scripts/check-traceability.py`, `python3 scripts/check-docs.py`.
   Report honestly: each check as passed, failed (with output) or not
   configured; which tiers were used and any escalations; open MINOR
   findings.
7. **Deliver.** Once review is approved and the checks are reported, commit
   the change on the session's development branch, push it, and open a pull
   request from `.github/pull_request_template.md`: Conventional Commit
   title, `Closes #N`, and a `## Proof` table with one row per acceptance
   criterion naming the exact test (`crate::module::tests::name`), CI job or
   evidence record. A criterion that needs real-device evidence is marked
   "pending real-device evidence", never as done. Never commit a red build
   or unresolved BLOCKER/MAJOR findings; stop and report instead. Never
   merge: the maintainer merges, and `issue-proof` then records the proof
   in the issue.
