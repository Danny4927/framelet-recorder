#!/usr/bin/env python3
"""Proof of delivery in GitHub issues (ADR-0024).

Two subcommands, used by .github/workflows/issue-proof.yml:

``comment``
    Build the proof comment for a merged pull request: the issues it closes,
    the merge and head commits, every CI check on the head commit and the
    pull request's ``## Proof`` section (acceptance criterion -> evidence).
    Prints a JSON object ``{"issues": [...], "body": "...", "all_green": bool}``.

``has-proof``
    Exit 0 if an issue's comments contain a proof comment written by the
    workflow bot or the repository owner, otherwise exit 1.

Standard library only; the workflow does all GitHub API I/O with ``gh``.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

MARKER = "<!-- framelet-proof -->"
CLOSING_REFERENCE = re.compile(
    r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s+#(\d+)\b", re.IGNORECASE
)
PROOF_HEADING = re.compile(r"^##\s+(?:proof|nachweis)\b.*$", re.IGNORECASE | re.MULTILINE)
NEXT_HEADING = re.compile(r"^##\s+", re.MULTILINE)

# Checks that must have succeeded on the head commit for the delivery to count
# as proven. They are also the required status checks of the main ruleset.
REQUIRED_CHECKS = ("ci-success", "pr-policy")
PASSING = {"success", "skipped", "neutral"}
TRUSTED_AUTHORS = {"github-actions[bot]"}
TRUSTED_ASSOCIATIONS = {"OWNER"}


def closing_issues(body: str) -> list[int]:
    """Issue numbers referenced with a closing keyword, in order, without duplicates."""
    seen: list[int] = []
    for match in CLOSING_REFERENCE.finditer(body or ""):
        number = int(match.group(1))
        if number not in seen:
            seen.append(number)
    return seen


def proof_section(body: str) -> str:
    """The pull request's ``## Proof`` section without its heading, or an empty string."""
    heading = PROOF_HEADING.search(body or "")
    if heading is None:
        return ""
    rest = body[heading.end():]
    following = NEXT_HEADING.search(rest)
    return (rest[: following.start()] if following else rest).strip()


def latest_runs(check_runs: list[dict], exclude: set[str]) -> dict[str, dict]:
    """The most recent completed or pending run per check name."""
    latest: dict[str, dict] = {}
    for run in check_runs:
        name = str(run.get("name", ""))
        if not name or name in exclude:
            continue
        previous = latest.get(name)
        if previous is None or str(run.get("started_at") or "") >= str(previous.get("started_at") or ""):
            latest[name] = run
    return latest


def run_result(run: dict) -> str:
    """A check run's conclusion, or its status while it has none."""
    if run.get("status") != "completed":
        return str(run.get("status") or "unknown")
    return str(run.get("conclusion") or "unknown")


def required_checks_green(runs: dict[str, dict]) -> tuple[bool, list[str]]:
    """Whether every required check exists and passed, and the problems if not."""
    problems = []
    for name in REQUIRED_CHECKS:
        run = runs.get(name)
        if run is None:
            problems.append(f"`{name}` did not run on the head commit")
        elif run_result(run) not in PASSING:
            problems.append(f"`{name}` is `{run_result(run)}`")
    return not problems, problems


def comment_body(pr: dict, runs: dict[str, dict]) -> tuple[str, bool]:
    """Markdown proof comment and whether the required checks are green."""
    green, problems = required_checks_green(runs)
    number = pr.get("number")
    merged_by = (pr.get("merged_by") or {}).get("login", "unknown")
    head_sha = (pr.get("head") or {}).get("sha", "unknown")
    lines = [
        MARKER,
        f"## Proof of delivery: #{number}",
        "",
        f"- Pull request: #{number} \"{pr.get('title', '')}\", merged by @{merged_by} at {pr.get('merged_at', 'unknown')}",
        f"- Merge commit: `{pr.get('merge_commit_sha', 'unknown')}`",
        f"- Verified head commit: `{head_sha}`",
        "",
        "### Required checks",
        "",
    ]
    if green:
        lines.append("✅ All required checks (" + ", ".join(f"`{n}`" for n in REQUIRED_CHECKS) + ") passed on the head commit.")
    else:
        lines.append("❌ Delivery is **not proven**:")
        lines.extend(f"- {problem}" for problem in problems)
    lines += ["", "<details><summary>All checks on the head commit</summary>", "", "| Check | Result |", "|---|---|"]
    for name in sorted(runs):
        run = runs[name]
        url = run.get("html_url") or ""
        label = f"[{name}]({url})" if url else name
        lines.append(f"| {label} | {run_result(run)} |")
    lines += ["", "</details>", "", "### Evidence per acceptance criterion (from the pull request)", ""]
    section = proof_section(str(pr.get("body") or ""))
    lines.append(section if section else "❌ The pull request has no `## Proof` section.")
    if not section:
        green = False
    return "\n".join(lines) + "\n", green


def has_proof(comments: list[dict]) -> bool:
    """Whether a trusted author posted a proof comment."""
    for comment in comments:
        author = (comment.get("user") or {}).get("login", "")
        association = comment.get("author_association", "")
        trusted = author in TRUSTED_AUTHORS or association in TRUSTED_ASSOCIATIONS
        if trusted and MARKER in str(comment.get("body") or ""):
            return True
    return False


def load_json(path: str):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    comment = commands.add_parser("comment", help="build the proof comment for a merged PR")
    comment.add_argument("--event", required=True, help="pull_request event JSON")
    comment.add_argument("--checks", required=True, help="check-runs API response JSON")
    comment.add_argument("--exclude", action="append", default=[], help="check name to ignore")
    proof = commands.add_parser("has-proof", help="exit 0 if the comments contain a proof")
    proof.add_argument("--comments", required=True, help="issue comments API response JSON")
    args = parser.parse_args(argv)

    try:
        if args.command == "comment":
            pr = load_json(args.event)["pull_request"]
            checks = load_json(args.checks)
            check_runs = checks.get("check_runs", []) if isinstance(checks, dict) else checks
            runs = latest_runs(check_runs, set(args.exclude))
            body, green = comment_body(pr, runs)
            json.dump(
                {"issues": closing_issues(str(pr.get("body") or "")), "body": body, "all_green": green},
                sys.stdout,
            )
            return 0
        comments = load_json(args.comments)
        return 0 if has_proof(comments) else 1
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"issue-proof: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
