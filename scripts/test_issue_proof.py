#!/usr/bin/env python3
"""Unit tests for scripts/issue-proof.py (standard library only)."""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location("issue_proof", Path(__file__).with_name("issue-proof.py"))
assert _SPEC is not None and _SPEC.loader is not None
proof = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = proof
_SPEC.loader.exec_module(proof)

BODY = """Closes #7, fixes #9 and closes #7 again. Refs #11.

## Proof
| Criterion | Evidence |
|---|---|
| C-3 | `framelet_core::x::tests::y` |

## Notes
irrelevant
"""


def run(name, conclusion="success", status="completed", started="2026-12-11T10:00:00Z"):
    return {"name": name, "status": status, "conclusion": conclusion, "started_at": started, "html_url": f"https://x/{name}"}


def pr(body=BODY):
    return {
        "number": 42,
        "title": "feat(core): x",
        "body": body,
        "merged_by": {"login": "Danny4927"},
        "merged_at": "2026-12-11T12:00:00Z",
        "merge_commit_sha": "abc",
        "head": {"sha": "def"},
    }


class ClosingIssueTests(unittest.TestCase):
    def test_collects_closing_keywords_once_in_order(self):
        self.assertEqual(proof.closing_issues(BODY), [7, 9])

    def test_plain_reference_does_not_close(self):
        self.assertEqual(proof.closing_issues("Refs #3"), [])

    def test_empty_body(self):
        self.assertEqual(proof.closing_issues(""), [])


class CommentTests(unittest.TestCase):
    def green_runs(self):
        return proof.latest_runs([run("ci-success"), run("pr-policy"), run("coverage", "failure")], set())

    def test_green_when_required_checks_pass(self):
        body, green = proof.comment_body(pr(), self.green_runs())
        self.assertTrue(green)
        self.assertIn(proof.MARKER, body)
        self.assertIn("`framelet_core::x::tests::y`", body)
        self.assertNotIn("irrelevant", body)
        self.assertIn("| [coverage](https://x/coverage) | failure |", body)

    def test_missing_required_check_is_not_proven(self):
        runs = proof.latest_runs([run("ci-success")], set())
        body, green = proof.comment_body(pr(), runs)
        self.assertFalse(green)
        self.assertIn("`pr-policy` did not run", body)

    def test_failed_required_check_is_not_proven(self):
        runs = proof.latest_runs([run("ci-success", "failure"), run("pr-policy")], set())
        body, green = proof.comment_body(pr(), runs)
        self.assertFalse(green)
        self.assertIn("`ci-success` is `failure`", body)

    def test_pending_required_check_is_not_proven(self):
        runs = proof.latest_runs([run("ci-success", None, "in_progress"), run("pr-policy")], set())
        self.assertFalse(proof.comment_body(pr(), runs)[1])

    def test_latest_run_wins(self):
        runs = proof.latest_runs(
            [run("ci-success", "failure", started="2026-12-11T09:00:00Z"), run("ci-success"), run("pr-policy")],
            set(),
        )
        self.assertTrue(proof.comment_body(pr(), runs)[1])

    def test_excluded_check_is_ignored(self):
        runs = proof.latest_runs([run("Post proof to issues", None, "in_progress")], {"Post proof to issues"})
        self.assertEqual(runs, {})

    def test_missing_proof_section_is_not_proven(self):
        body, green = proof.comment_body(pr(body="Closes #7"), self.green_runs())
        self.assertFalse(green)
        self.assertIn("has no `## Proof` section", body)


class HasProofTests(unittest.TestCase):
    def test_bot_comment_with_marker_is_proof(self):
        comments = [{"user": {"login": "github-actions[bot]"}, "author_association": "NONE", "body": proof.MARKER}]
        self.assertTrue(proof.has_proof(comments))

    def test_owner_comment_with_marker_is_proof(self):
        comments = [{"user": {"login": "Danny4927"}, "author_association": "OWNER", "body": "x " + proof.MARKER}]
        self.assertTrue(proof.has_proof(comments))

    def test_untrusted_marker_is_not_proof(self):
        comments = [{"user": {"login": "stranger"}, "author_association": "NONE", "body": proof.MARKER}]
        self.assertFalse(proof.has_proof(comments))

    def test_no_comments(self):
        self.assertFalse(proof.has_proof([]))


if __name__ == "__main__":
    unittest.main()
