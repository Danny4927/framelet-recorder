#!/usr/bin/env python3
"""Unit tests for scripts/check-pr-policy.py (standard library only)."""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "check_pr_policy", Path(__file__).with_name("check-pr-policy.py")
)
assert _SPEC is not None and _SPEC.loader is not None
policy = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = policy
_SPEC.loader.exec_module(policy)

GOOD_BODY = """## Summary
Adds the thing.

Closes #12

## Proof
| Criterion | Evidence |
|---|---|
| C-3 no silent audio loss | `framelet_core::data_plane::tests::overflow_yields_discontinuity`, CI job "linux" |

## Notes
none
"""


def pr(title="feat(core): add timeline", body=GOOD_BODY, labels=(), author="Danny4927"):
    return policy.PullRequest(title=title, body=body, labels=set(labels), author=author)


def diff(*files: tuple[str, list[str], list[str]]) -> str:
    """Build a minimal ``git diff --unified=0`` text."""
    parts = []
    for path, added, removed in files:
        parts.append(f"diff --git a/{path} b/{path}")
        parts.append(f"--- a/{path}")
        parts.append(f"+++ b/{path}")
        parts.append("@@ -1 +1 @@")
        parts.extend(f"-{line}" for line in removed)
        parts.extend(f"+{line}" for line in added)
    return "\n".join(parts) + "\n"


class ParseDiffTests(unittest.TestCase):
    def test_collects_added_and_removed_lines_per_file(self):
        files = policy.parse_diff(diff(("a.rs", ["x"], ["y"]), ("b.rs", ["z"], [])))
        self.assertEqual(files["a.rs"].added, ["x"])
        self.assertEqual(files["a.rs"].removed, ["y"])
        self.assertEqual(files["b.rs"].added, ["z"])

    def test_deleted_file_is_keyed_by_old_path(self):
        text = "diff --git a/t.rs b/t.rs\n--- a/t.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-#[test]\n"
        files = policy.parse_diff(text)
        self.assertEqual(files["t.rs"].removed, ["#[test]"])

    def test_header_lines_are_not_content(self):
        files = policy.parse_diff(diff(("a.rs", [], [])))
        self.assertEqual(files["a.rs"].added, [])
        self.assertEqual(files["a.rs"].removed, [])


class MetadataTests(unittest.TestCase):
    def test_compliant_pull_request_has_no_findings(self):
        self.assertEqual(policy.evaluate(pr(), {}), [])

    def test_rejects_non_conventional_title(self):
        findings = policy.evaluate(pr(title="Add timeline"), {})
        self.assertTrue(any(f.startswith("title:") for f in findings))

    def test_accepts_breaking_change_title(self):
        self.assertEqual(policy.evaluate(pr(title="refactor(core)!: drop facade"), {}), [])

    def test_requires_issue_link(self):
        findings = policy.evaluate(pr(body=GOOD_BODY.replace("Closes #12", "")), {})
        self.assertTrue(any(f.startswith("issue:") for f in findings))

    def test_no_issue_label_waives_issue_link(self):
        body = GOOD_BODY.replace("Closes #12", "")
        self.assertEqual(policy.evaluate(pr(body=body, labels=["no-issue"]), {}), [])

    def test_requires_proof_section(self):
        body = GOOD_BODY.replace("## Proof", "## Other")
        findings = policy.evaluate(pr(body=body), {})
        self.assertTrue(any("no '## Proof' section" in f for f in findings))

    def test_german_heading_is_accepted(self):
        self.assertEqual(policy.evaluate(pr(body=GOOD_BODY.replace("## Proof", "## Nachweis")), {}), [])

    def test_proof_table_needs_a_row(self):
        body = "Closes #1\n\n## Proof\n| Criterion | Evidence |\n|---|---|\n"
        findings = policy.evaluate(pr(body=body), {})
        self.assertTrue(any("no criterion row" in f for f in findings))

    def test_proof_placeholders_are_rejected(self):
        body = GOOD_BODY.replace("CI job \"linux\"", "TODO")
        findings = policy.evaluate(pr(body=body), {})
        self.assertTrue(any("placeholders" in f for f in findings))

    def test_template_comment_counts_as_placeholder(self):
        body = GOOD_BODY.replace("| C-3", "| <!-- criterion --> C-3")
        findings = policy.evaluate(pr(body=body), {})
        self.assertTrue(any("placeholders" in f for f in findings))

    def test_dependabot_needs_only_a_conventional_title(self):
        bot = pr(title="build(deps): bump serde", body="bump", author="dependabot[bot]")
        self.assertEqual(policy.evaluate(bot, {}), [])


class SafeguardTests(unittest.TestCase):
    def findings(self, *files, labels=()):
        return policy.evaluate(pr(labels=labels), policy.parse_diff(diff(*files)))

    def test_flags_ignored_test(self):
        found = self.findings(("crates/core/src/x.rs", ["#[ignore]"], []))
        self.assertTrue(any("#[ignore]" in f for f in found))

    def test_flags_new_allow(self):
        found = self.findings(("crates/core/src/x.rs", ["#[allow(dead_code)]"], []))
        self.assertTrue(any("'allow'" in f for f in found))

    def test_flags_cfg_attr_allow(self):
        found = self.findings(("crates/core/src/x.rs", ["#[cfg_attr(test, allow(unused))]"], []))
        self.assertTrue(any("'allow'" in f for f in found))

    def test_flags_net_removed_tests(self):
        found = self.findings(("crates/core/src/x_tests.rs", [], ["#[test]", "#[test]"]))
        self.assertTrue(any("removes 2 test(s) net" in f for f in found))

    def test_moved_test_is_not_a_removal(self):
        self.assertEqual(self.findings(("crates/core/src/x_tests.rs", ["#[test]"], ["#[test]"])), [])

    def test_flags_removed_forbid_unsafe(self):
        found = self.findings(("crates/core/src/lib.rs", [], ["#![forbid(unsafe_code)]"]))
        self.assertTrue(any("forbid(unsafe_code)" in f for f in found))

    def test_flags_continue_on_error(self):
        found = self.findings((".github/workflows/ci.yml", ["    continue-on-error: true"], []))
        self.assertTrue(any("continue-on-error" in f for f in found))

    def test_flags_removed_deny_warnings(self):
        found = self.findings((".github/workflows/ci.yml", ["- run: cargo clippy"], ["- run: cargo clippy -- -D warnings"]))
        self.assertTrue(any("-D warnings" in f for f in found))

    def test_flags_new_vet_exemption(self):
        found = self.findings(("supply-chain/config.toml", ["[[exemptions.foo]]"], []))
        self.assertTrue(any("cargo-vet exemption" in f for f in found))

    def test_flags_deny_policy_change(self):
        found = self.findings(("deny.toml", ['allow = ["MIT"]'], []))
        self.assertTrue(any("cargo-deny policy" in f for f in found))

    def test_flags_removed_lint_level(self):
        found = self.findings(("Cargo.toml", ['unsafe_code = "warn"'], ['unsafe_code = "deny"']))
        self.assertTrue(any("lint level" in f for f in found))

    def test_policy_reviewed_label_waives_safeguards(self):
        found = self.findings(("crates/core/src/x.rs", ["#[ignore]"], []), labels=["policy-reviewed"])
        self.assertEqual(found, [])


class AdrTests(unittest.TestCase):
    def findings(self, *files, labels=()):
        return policy.evaluate(pr(labels=labels), policy.parse_diff(diff(*files)))

    def test_new_crate_requires_adr(self):
        found = self.findings(("Cargo.lock", ['name = "newcrate"', 'version = "1.0.0"'], []))
        self.assertTrue(any(f.startswith("adr:") and "newcrate" in f for f in found))

    def test_version_bump_does_not_require_adr(self):
        found = self.findings(("Cargo.lock", ['version = "1.0.1"'], ['version = "1.0.0"']))
        self.assertEqual(found, [])

    def test_port_change_requires_adr(self):
        found = self.findings(("crates/core/src/ports.rs", ["pub trait X {}"], []))
        self.assertTrue(any(f.startswith("adr:") and "ports.rs" in f for f in found))

    def test_adr_change_satisfies_rule(self):
        found = self.findings(
            ("crates/core/src/ports.rs", ["pub trait X {}"], []),
            ("docs/architecture/adr/ADR-0099-x.md", ["# ADR"], []),
        )
        self.assertEqual(found, [])

    def test_waiver_label_satisfies_rule(self):
        found = self.findings(("crates/core/src/ports.rs", ["// doc"], []), labels=["adr-not-needed"])
        self.assertEqual(found, [])


class EventTests(unittest.TestCase):
    def test_reads_pull_request_fields(self):
        event = {
            "pull_request": {
                "title": "fix: x",
                "body": None,
                "labels": [{"name": "policy-reviewed"}],
                "user": {"login": "someone"},
            }
        }
        parsed = policy.pull_request_from_event(event)
        self.assertEqual(parsed.title, "fix: x")
        self.assertEqual(parsed.body, "")
        self.assertEqual(parsed.labels, {"policy-reviewed"})
        self.assertEqual(parsed.author, "someone")

    def test_rejects_event_without_pull_request(self):
        with self.assertRaises(ValueError):
            policy.pull_request_from_event({"issue": {}})


if __name__ == "__main__":
    unittest.main()
