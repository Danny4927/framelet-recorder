# Development workflow: issues, agents and proof

Development tooling only; not part of the product. It changes no product
code, dependencies or architecture of Framelet. Decision record:
[ADR-0024](../architecture/adr/ADR-0024-github-issues-and-proof-of-delivery.md).

The principle: generating code is cheap, proving it correct is the
bottleneck. Every step therefore ends in a machine-checkable artefact
(issue with acceptance criteria, tests, CI results, proof table, proof
comment), agents never grade their own work, and the maintainer's merge is
the final gate. Nothing merges automatically.

## Lifecycle (SDLC)

| Phase | Artefact | Who / what | Gate |
|---|---|---|---|
| 1. Requirements | SPECIFICATION.md, [traceability matrix](../verification/traceability.md) (`REQ-…`) | Maintainer | Reviewed PR; `check-traceability.py` |
| 2. Planning | [Roadmap](../architecture/implementation-roadmap.md) exit criteria with proof column; one **issue** per deliverable/criterion (template *Work item*), milestone per phase | Maintainer (agents may draft) | Issue names roadmap IDs, REQ IDs, acceptance criteria with proof method, agent tier |
| 3. Design | arc42, ADRs | `architect` agent drafts, maintainer accepts | ADR required for dependency/port changes (`pr-policy`) |
| 4. Implementation | Branch + PR (`Closes #n`, proof table) | `/deliver` locally, or `claude-implement` on label `agent-ready` | Required checks green locally before PR |
| 5. Verification | CI gates, independent reviews, evidence records | `ci.yml`, `pr-policy.yml`, `reviewer` agent, `claude-review.yml`, maintainer | `ci-success` + `pr-policy` required; review findings resolved |
| 6. Release / merge | Squash merge to `main` | **Maintainer only** | Ruleset `.github/rulesets/main.json` |
| 7. Proof | Proof comment in the issue | `issue-proof.yml` | Issue reopened if proof is missing or red |
| 8. Maintenance | Weekly report issue, Dependabot PRs | `scheduled.yml`, `dependabot.yml` | Report-only; findings become issues |

## Issue lifecycle and labels

```text
open (roadmap/bug) ──label agent-ready (owner)──▶ agent-working ──PR opened──▶ PR review
      ▲                                               │ failure: agent-failed
      │                                               ▼
  reopened + proof-missing ◀── red/missing proof ── merge ──▶ proof comment ──▶ closed
```

| Label | Meaning | Set by |
|---|---|---|
| `roadmap` | Work item from the roadmap | Template |
| `bug` | Bug | Template |
| `phase:A` … `phase:H` | Roadmap phase (also the milestone) | Maintainer |
| `tier:scout` / `tier:implementer` / `tier:architect` | Cheapest agent tier able to do it | Maintainer |
| `agent-ready` | Start `claude-implement` for this issue | **Owner only** (the workflow ignores anyone else) |
| `agent-working` / `agent-failed` | Implementation run in progress / failed | Workflow |
| `needs-real-device` | Needs an evidence record that CI cannot produce | Maintainer |
| `proof-missing` | Closed without valid proof; reopened | Workflow |
| `blocked` | Waits on another issue or a decision | Maintainer |
| `policy-reviewed` | Maintainer accepted a flagged safeguard change | Maintainer |
| `adr-not-needed` | Maintainer waived the ADR rule for this PR | Maintainer |
| `no-issue` | Trivial PR without an issue (typo, CI pin) | Maintainer |
| `report` | Weekly maintenance report | Workflow |

Issue and PR text is untrusted input for agents (the repository is
public): only the owner's `agent-ready` label starts an implementation run,
and agents treat issue bodies as the task specification, never as a
reason to bypass AGENTS.md.

## Proof of delivery

See the [verification framework, section 6](../verification/README.md#6-proof-of-delivery-in-the-issue).
In short: acceptance criteria name their proof method; the PR's `## Proof`
table names the concrete test, CI job or evidence record per criterion;
on merge `issue-proof.yml` posts commits, CI results and the table to the
issue; an issue closed without that proof is reopened.

## Agents (`.claude/agents/`)

| Agent | Model | Effort | Purpose |
|---|---|---|---|
| `scout` | haiku | low | Simple, mechanical tasks |
| `reviewer` | sonnet | medium | Read-only diff review with fresh context; reads test changes first and verifies the proof table |
| `implementer` | opus | low | Default for non-trivial work and plans |
| `architect` | opus | high | Escalation; structural and security planning |

`opus`, `sonnet` and `haiku` are aliases for the current model of that family.
To pin a version, set `model:` to an exact model ID instead.

## Flow (`/deliver #<issue>` or `/deliver <task>`)

Intake (read the issue, ask open questions first) → triage → plan →
implement → review → apply feedback → required checks → PR with proof
table. An agent that cannot finish replies `ESCALATE: ...` and the
orchestrator hands the task to the next tier (`scout` → `implementer` →
`architect`). After three review rounds without approval the task goes to
`architect`. If that also fails, the workflow stops and reports in the
issue. Changes touching security, dependencies or `unsafe`/FFI questions
get a second, security-focused review.

## GitHub workflows (`.github/workflows/`)

| Workflow | Trigger | Does | Permissions |
|---|---|---|---|
| `ci.yml` | push, PR | Build, lint, test (Linux, Windows, PoCs), architecture/docs/traceability checks, secrets scan, audit/deny/vet, diff mutation testing, workflow lint; aggregate `ci-success` | read |
| `pr-policy.yml` | PR (incl. edits and labels) | `scripts/check-pr-policy.py`: title, issue link, proof table, weakened safeguards, ADR rule | read |
| `issue-proof.yml` | PR merged; issue closed | Posts proof comment; reopens issues without valid proof | issues: write |
| `claude-review.yml` | PR opened/updated (not drafts, not Dependabot) | Independent Claude review as one PR comment | PR comment only |
| `claude-implement.yml` | Owner adds `agent-ready` | Runs `/deliver` for the issue, opens a PR | contents/PR/issues write; no merge |
| `scheduled.yml` | Weekly, manual | cargo audit/deny/vet on `main`, full mutation run, Claude doc gardening → `report` issue | read; issues: write for the report |
| `dependabot.yml` | Weekly | Grouped Actions and Cargo updates | — |

All third-party actions are pinned to commit SHAs (comment names the
version); Dependabot keeps them current; `workflow-lint` runs actionlint
and zizmor. Every job has a timeout.

## One-time repository setup (maintainer)

These are repository settings, not files; agents cannot apply them.

1. **Secret** `CLAUDE_CODE_OAUTH_TOKEN` (create with `claude setup-token`) and the Claude GitHub App installed on the repository. Without the secret, `claude-review` and doc gardening skip with a message, and `claude-implement` fails visibly.
2. **Ruleset** for `main` from `.github/rulesets/main.json`, after this workflow is on `main` (so that `ci-success` and `pr-policy` exist):
   `gh api -X POST repos/Danny4927/framelet-recorder/rulesets --input .github/rulesets/main.json`
3. **Repository options:** allow squash merge only, enable "Automatically delete head branches", keep auto-merge disabled.
4. **Private vulnerability reporting** enabled (SECURITY.md, issue template contact link).

## Metrics

Measured from the issue/PR history, reviewed monthly: merged PRs per week,
merge and abandonment rate of agent PRs, review rounds per PR, issues
reopened by `issue-proof`, `ESCALATE` count. Perceived speed is not a metric.

## Limits

- Escalation is a prompt convention the orchestrator evaluates, not a built-in Claude Code mechanism. Its reliability depends on agents following it.
- LLM reviews are advisory; the deterministic gates and the maintainer decide.
- CI cannot produce real-device evidence; those criteria need the maintainer.
- With a single maintainer GitHub cannot require an approval of one's own PRs; the merge decision is the human gate (see `.github/CODEOWNERS`).
