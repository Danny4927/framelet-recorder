#!/usr/bin/env python3
"""Unit tests for the media backend rules of scripts/check-architecture.py."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "check_architecture", Path(__file__).with_name("check-architecture.py")
)
assert _SPEC is not None and _SPEC.loader is not None
ca = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(ca)


class MediaBackendTest(unittest.TestCase):
    def violations(
        self, crate: str, manifest: str, workspace: str = "[workspace]\n", rule=ca.media_backend_violations
    ) -> list[str]:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "Cargo.toml").write_text(workspace, encoding="utf-8")
            path = root / crate / "Cargo.toml"
            path.parent.mkdir(parents=True)
            path.write_text(manifest, encoding="utf-8")
            return rule(root)

    def test_only_the_adapters_and_the_evaluation_may_depend_on_the_backend(self) -> None:
        manifest = '[dependencies]\ngstreamer = "=0.25.4"\n'
        self.assertEqual(self.violations("crates/media-gstreamer", manifest), [])
        self.assertEqual(self.violations("crates/capture-gstreamer", manifest), [])
        self.assertEqual(self.violations("poc/media-gstreamer", manifest), [])
        for crate in ("crates/core", "crates/media-wav", "crates/capture-audio", "apps/desktop"):
            self.assertEqual(
                self.violations(crate, manifest), [f"{crate}/Cargo.toml depends on ['gstreamer']"]
            )

    def test_only_the_capture_adapter_may_select_screens(self) -> None:
        for manifest in (
            "[target.'cfg(windows)'.dependencies]\nwinsafe = \"=0.0.29\"\n",
            '[dependencies]\nportal = { package = "ashpd", version = "0.14" }\n',
        ):
            rule = ca.screen_selection_violations
            self.assertEqual(self.violations("crates/capture-gstreamer", manifest, rule=rule), [])
            self.assertEqual(len(self.violations("apps/desktop", manifest, rule=rule)), 1, manifest)

    def test_every_kind_of_dependency_is_checked(self) -> None:
        for manifest in (
            '[dev-dependencies]\ngstreamer-app = "0.25"\n',
            '[build-dependencies]\nglib-sys = "0.22"\n',
            "[target.'cfg(windows)'.dependencies]\nffmpeg-next = \"9\"\n",
            '[dependencies]\nrsmpeg = "0.18"\n',
            '[dependencies]\nopenh264 = "0.9"\n',
            '[dependencies]\nlibvpx-sys = "1"\n',
        ):
            self.assertEqual(len(self.violations("crates/core", manifest)), 1, manifest)

    def test_renaming_does_not_hide_the_backend(self) -> None:
        self.assertEqual(
            len(self.violations("apps/desktop", '[dependencies]\nmedia = { package = "gstreamer", version = "0.25" }\n')), 1
        )
        self.assertEqual(
            len(
                self.violations(
                    "apps/desktop",
                    "[dependencies]\nmedia.workspace = true\n",
                    '[workspace.dependencies]\nmedia = { package = "gstreamer", version = "0.25" }\n',
                )
            ),
            1,
        )

    def test_unrelated_names_are_allowed(self) -> None:
        manifest = '[dependencies]\nframelet-media-gstreamer = { path = "x" }\nglob = "1"\nslint = "1"\n'
        self.assertEqual(self.violations("apps/desktop", manifest), [])


if __name__ == "__main__":
    unittest.main()
