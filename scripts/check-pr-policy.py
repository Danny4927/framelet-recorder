#!/usr/bin/env python3
"""Deterministic pull-request policy guard (ADR-0024, docs/workflows/agentic-workflow.md).

Checks a pull request against the delivery rules that are not expressible as
compiler or test failures:

* the title follows Conventional Commits;
* the body links the GitHub issue it delivers (``Closes #N``);
* the body carries a filled-in ``## Proof`` section (acceptance criterion ->
  test / CI job / evidence record);
* the diff does not weaken a safeguard (ignored or removed tests, new lint
  ``allow``s, removed ``forbid(unsafe_code)``, ``continue-on-error`` in CI,
  new cargo-vet exemptions, changed ``deny.toml``) unless the maintainer set
  the ``policy-reviewed`` label;
* a dependency or core-port change comes with an ADR change unless the
  maintainer set the ``adr-not-needed`` label.

Usage in CI::

    python scripts/check-pr-policy.py --event "$GITHUB_EVENT_PATH" --base origin/main

Standard library only. Exit code 0 = compliant, 1 = findings, 2 = usage error.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

CONVENTIONAL_TITLE = re.compile(
    r"^(feat|fix|docs|test|refactor|perf|build|ci|chore|revert|style)"
    r"(\([A-Za-z0-9_./,-]+\))?!?: \S.*$"
)
ISSUE_LINK = re.compile(
    r"\b(close[sd]?|fix(e[sd])?|resolve[sd]?)\s+#\d+\b", re.IGNORECASE
)
PROOF_HEADING = re.compile(r"^##\s+(proof|nachweis)\b.*$", re.IGNORECASE | re.MULTILINE)
NEXT_HEADING = re.compile(r"^##\s+", re.MULTILINE)
PLACEHOLDER = re.compile(r"\bTODO\b|\bTBD\b|<!--|\.\.\.\s*\|", re.IGNORECASE)

TEST_ATTRIBUTE = re.compile(r"#\[(tokio::)?test\b")
IGNORE_ATTRIBUTE = re.compile(r"#\[ignore\b")
ALLOW_ATTRIBUTE = re.compile(r"#!?\[allow\(")
CFG_ATTR_ALLOW = re.compile(r"cfg_attr\([^)]*allow\(")
FORBID_UNSAFE = re.compile(r"forbid\(\s*unsafe_code\s*\)")
LOCK_PACKAGE_NAME = re.compile(r'^name = "([^"]+)"$')

OVERRIDE_SAFEGUARD = "policy-reviewed"
OVERRIDE_ADR = "adr-not-needed"
OVERRIDE_ISSUE = "no-issue"
DEPENDENCY_BOTS = {"dependabot[bot]"}

# Paths whose change is a port/boundary change and therefore needs an ADR.
PORT_PATHS = (
    "crates/core/src/ports.rs",
    "crates/core/src/data_plane.rs",
    "crates/capture-api/src/",
)
ADR_DIRECTORY = "docs/architecture/adr/"


@dataclass
class FileDiff:
    """Added and removed lines of one file in a unified diff."""

    path: str
    added: list[str] = field(default_factory=list)
    removed: list[str] = field(default_factory=list)


@dataclass
class PullRequest:
    """The parts of a pull-request event the policy needs."""

    title: str
    body: str
    labels: set[str]
    author: str


def parse_diff(text: str) -> dict[str, FileDiff]:
    """Parse ``git diff --unified=0`` output into per-file added/removed lines.

    A deleted file is keyed by its old path, every other file by its new path.
    """
    files: dict[str, FileDiff] = {}
    current: FileDiff | None = None
    old_path = ""
    for line in text.splitlines():
        if line.startswith("diff --git "):
            current = None
            old_path = ""
            continue
        if line.startswith("--- "):
            old_path = line[4:].removeprefix("a/")
            continue
        if line.startswith("+++ "):
            new_path = line[4:].removeprefix("b/")
            path = old_path if new_path == "/dev/null" else new_path
            current = files.setdefault(path, FileDiff(path))
            continue
        if current is None or line.startswith("@@"):
            continue
        if line.startswith("+"):
            current.added.append(line[1:])
        elif line.startswith("-"):
            current.removed.append(line[1:])
    return files


def pull_request_from_event(event: dict) -> PullRequest:
    """Extract the pull request from a GitHub ``pull_request`` event payload."""
    pr = event.get("pull_request")
    if not isinstance(pr, dict):
        raise ValueError("event has no pull_request object")
    labels = {
        label.get("name", "")
        for label in pr.get("labels", [])
        if isinstance(label, dict)
    }
    user = pr.get("user") or {}
    return PullRequest(
        title=str(pr.get("title") or ""),
        body=str(pr.get("body") or ""),
        labels=labels,
        author=str(user.get("login") or ""),
    )


def proof_section(body: str) -> str | None:
    """Return the text of the ``## Proof`` section, or ``None`` if absent."""
    heading = PROOF_HEADING.search(body)
    if heading is None:
        return None
    rest = body[heading.end():]
    following = NEXT_HEADING.search(rest)
    return rest[: following.start()] if following else rest


def check_metadata(pr: PullRequest) -> list[str]:
    """Title, issue link and proof section."""
    findings: list[str] = []
    is_bot = pr.author in DEPENDENCY_BOTS
    if not CONVENTIONAL_TITLE.match(pr.title.strip()):
        findings.append(
            f"title: '{pr.title}' does not follow Conventional Commits "
            "('type(scope): summary', e.g. 'feat(core): add timeline')"
        )
    if is_bot:
        return findings
    if OVERRIDE_ISSUE not in pr.labels and not ISSUE_LINK.search(pr.body):
        findings.append(
            "issue: the body links no issue; add 'Closes #<n>' for the issue this PR delivers"
        )
    section = proof_section(pr.body)
    if section is None:
        findings.append(
            "proof: the body has no '## Proof' section mapping each acceptance criterion to its evidence"
        )
        return findings
    rows = [
        line for line in section.splitlines()
        if line.strip().startswith("|") and not re.fullmatch(r"[\s|:-]+", line.strip())
    ]
    if len(rows) < 2:
        findings.append(
            "proof: the '## Proof' table has no criterion row (header plus at least one row required)"
        )
    if PLACEHOLDER.search(section):
        findings.append("proof: the '## Proof' section still contains placeholders (TODO, TBD, '...', comments)")
    return findings


def check_safeguards(files: dict[str, FileDiff]) -> list[str]:
    """Changes that weaken tests, lints, safety rules or supply-chain gates."""
    findings: list[str] = []
    for path, diff in sorted(files.items()):
        if path.endswith(".rs"):
            added_ignores = sum(bool(IGNORE_ATTRIBUTE.search(line)) for line in diff.added)
            if added_ignores:
                findings.append(f"{path}: adds {added_ignores} '#[ignore]' attribute(s)")
            added_allows = sum(
                bool(ALLOW_ATTRIBUTE.search(line) or CFG_ATTR_ALLOW.search(line))
                for line in diff.added
            )
            if added_allows:
                findings.append(f"{path}: adds {added_allows} lint 'allow' attribute(s)")
            removed_tests = sum(bool(TEST_ATTRIBUTE.search(line)) for line in diff.removed)
            added_tests = sum(bool(TEST_ATTRIBUTE.search(line)) for line in diff.added)
            if removed_tests > added_tests:
                findings.append(
                    f"{path}: removes {removed_tests - added_tests} test(s) net "
                    f"({removed_tests} removed, {added_tests} added)"
                )
            if any(FORBID_UNSAFE.search(line) for line in diff.removed) and not any(
                FORBID_UNSAFE.search(line) for line in diff.added
            ):
                findings.append(f"{path}: removes '#![forbid(unsafe_code)]'")
        if path.startswith(".github/workflows/"):
            if any("continue-on-error" in line for line in diff.added):
                findings.append(f"{path}: adds 'continue-on-error'")
            if any("-D warnings" in line for line in diff.removed) and not any(
                "-D warnings" in line for line in diff.added
            ):
                findings.append(f"{path}: removes '-D warnings'")
        if path == "supply-chain/config.toml":
            new_exemptions = sum(line.startswith("[[exemptions.") for line in diff.added)
            if new_exemptions:
                findings.append(f"{path}: adds {new_exemptions} cargo-vet exemption(s) instead of audits")
        if path == "deny.toml" and (diff.added or diff.removed):
            findings.append(f"{path}: changes the cargo-deny policy")
        if path.endswith("Cargo.toml") and any(
            re.search(r"\b(forbid|deny)\b", line) for line in diff.removed
        ):
            findings.append(f"{path}: removes a 'deny'/'forbid' lint level")
    return findings


def new_lock_packages(files: dict[str, FileDiff]) -> list[str]:
    """Package names that appear in Cargo.lock only after the change."""
    lock = files.get("Cargo.lock")
    if lock is None:
        return []
    added = {m.group(1) for line in lock.added if (m := LOCK_PACKAGE_NAME.match(line))}
    removed = {m.group(1) for line in lock.removed if (m := LOCK_PACKAGE_NAME.match(line))}
    return sorted(added - removed)


def check_adr(files: dict[str, FileDiff], pr: PullRequest) -> list[str]:
    """Dependency and port changes need an ADR change or an explicit waiver."""
    if pr.author in DEPENDENCY_BOTS or OVERRIDE_ADR in pr.labels:
        return []
    if any(path.startswith(ADR_DIRECTORY) for path in files):
        return []
    reasons: list[str] = []
    packages = new_lock_packages(files)
    if packages:
        reasons.append("new crates in Cargo.lock: " + ", ".join(packages))
    ports = sorted(
        path for path in files if any(path.startswith(prefix) for prefix in PORT_PATHS)
    )
    if ports:
        reasons.append("port/boundary files changed: " + ", ".join(ports))
    if not reasons:
        return []
    return [
        "adr: " + "; ".join(reasons)
        + f" -> add or amend an ADR under {ADR_DIRECTORY} or ask the maintainer for the '{OVERRIDE_ADR}' label"
    ]


def evaluate(pr: PullRequest, files: dict[str, FileDiff]) -> list[str]:
    """All findings for one pull request."""
    findings = check_metadata(pr)
    safeguards = check_safeguards(files)
    if safeguards and OVERRIDE_SAFEGUARD not in pr.labels:
        findings.extend(
            f"safeguard: {item} (maintainer review required; label '{OVERRIDE_SAFEGUARD}')"
            for item in safeguards
        )
    findings.extend(check_adr(files, pr))
    return findings


def git_diff(base: str) -> str:
    """Unified diff of the pull request against the merge base with ``base``."""
    result = subprocess.run(
        ["git", "diff", "--unified=0", "--no-color", "--no-renames", f"{base}...HEAD"],
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout


def write_summary(findings: list[str]) -> None:
    """Append the result to the GitHub job summary when running in Actions."""
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if not summary:
        return
    with Path(summary).open("a", encoding="utf-8") as handle:
        handle.write("## PR policy\n\n")
        if findings:
            handle.writelines(f"- {item}\n" for item in findings)
        else:
            handle.write("All policy checks passed.\n")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--event", required=True, help="path to the pull_request event JSON")
    parser.add_argument("--base", required=True, help="base ref, e.g. origin/main")
    args = parser.parse_args(argv)
    try:
        event = json.loads(Path(args.event).read_text(encoding="utf-8"))
        pr = pull_request_from_event(event)
    except (OSError, ValueError) as error:
        print(f"cannot read pull request event: {error}", file=sys.stderr)
        return 2
    try:
        files = parse_diff(git_diff(args.base))
    except subprocess.CalledProcessError as error:
        print(f"git diff failed: {error.stderr}", file=sys.stderr)
        return 2
    findings = evaluate(pr, files)
    write_summary(findings)
    if findings:
        print("PR policy findings:")
        for item in findings:
            print(f"  - {item}")
        return 1
    print("PR policy: all checks passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
