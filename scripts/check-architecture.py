"""Guard first-party Rust safety and the core's inward-only dependency boundary."""

from pathlib import Path
import re
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
FIRST_PARTY_CRATES = (ROOT / "apps", ROOT / "crates", ROOT / "poc")
FORBIDDEN_CORE_REFERENCES = (
    "slint::",
    "cpal::",
    "pipewire::",
    "gstreamer::",
    "ffmpeg::",
    "serde",
    "toml::",
)
# Serialization dependencies are confined to the settings adapter (ADR-0023).
SERIALIZATION_DEPENDENCIES = frozenset({"serde", "serde_core", "serde_derive", "toml"})
SERIALIZATION_ADAPTER = ROOT / "crates/settings/Cargo.toml"
# The media backend is confined to two adapter crates: one encodes, the other
# reads screens and cameras (ADR-0018, ADR-0031, ADR-0038). The isolated evaluation is outside the production workspace. The list names known
# packages: extend it when a new codec, muxer, or backend crate appears.
MEDIA_BACKEND_DEPENDENCY = re.compile(
    r"^(gstreamer|gst-plugin|glib|gobject-sys|gio|ffmpeg|rsmpeg|rusty_ffmpeg|libav"
    r"|x264|openh264|fdk-aac|vpx|libvpx|opus|audiopus|rav1e|svt-av1|webm|mp4)([-_].+)?$"
)
MEDIA_BACKEND_ADAPTERS = (
    "crates/capture-gstreamer/Cargo.toml",
    "crates/media-gstreamer/Cargo.toml",
)
MEDIA_BACKEND_EVALUATION = "poc/media-gstreamer/Cargo.toml"
# Windows and portal calls for screen selection stay in the capture adapter, so
# no other crate asks the system for pictures (ADR-0038).
SCREEN_SELECTION_DEPENDENCIES = frozenset({"ashpd", "winsafe"})
SCREEN_SELECTION_ADAPTER = "crates/capture-gstreamer/Cargo.toml"


def fail(message: str) -> None:
    print(message, file=sys.stderr)
    raise SystemExit(1)


def crate_roots_for(manifest_path: Path) -> list[Path]:
    """Return conventional and explicitly configured Rust compilation roots."""
    package = tomllib.loads(manifest_path.read_text(encoding="utf-8")).get("package", {})
    package_dir = manifest_path.parent
    targets: set[Path] = set()

    # Cargo build scripts are independent Rust compilation units.
    build_setting = package.get("build", "build.rs")
    if build_setting is not False:
        build_script = package_dir / build_setting
        if build_script.is_file():
            targets.add(build_script)

    lib = package.get("lib")
    if lib:
        targets.add(package_dir / lib.get("path", "src/lib.rs"))
    else:
        targets.add(package_dir / "src/lib.rs")

    # Cargo's automatic targets remain enabled alongside explicit targets.
    targets.add(package_dir / "src/main.rs")
    targets.update((package_dir / "src/bin").rglob("*.rs"))

    for target_name in ("bin", "example", "test", "bench"):
        for target in package.get(target_name, []):
            if "path" in target:
                targets.add(package_dir / target["path"])

    for directory in ("tests", "examples", "benches"):
        targets.update((package_dir / directory).rglob("*.rs"))

    return sorted(path for path in targets if path.is_file())


def check_first_party_crates() -> None:
    checked_manifests = 0
    checked_roots = 0
    for root in FIRST_PARTY_CRATES:
        if not root.exists():
            continue
        for manifest_path in root.rglob("Cargo.toml"):
            if "target" in manifest_path.parts:
                continue
            crate_roots = crate_roots_for(manifest_path)
            if not crate_roots:
                continue
            for source in crate_roots:
                text = source.read_text(encoding="utf-8")
                expected = (
                    "#![deny(unsafe_code)]"
                    if source in {
                        ROOT / "apps/desktop/src/main.rs",
                        ROOT / "apps/desktop/tests/visual_regression.rs",
                    }
                    else "#![forbid(unsafe_code)]"
                )
                if expected not in text:
                    fail(
                        f"{source.relative_to(ROOT)} must declare "
                        f"{expected} at crate root"
                    )
                if "#![allow(unsafe_code)]" in text or "#[allow(unsafe_code)]" in text:
                    fail(f"{source.relative_to(ROOT)} must not allow unsafe Rust")
                checked_roots += 1
            checked_manifests += 1
    print(
        "First-party Rust safety declarations verified "
        f"({checked_roots} compilation roots in {checked_manifests} manifests)."
    )


def dependency_names(manifest: dict) -> set[str]:
    """Collect direct dependencies, including target-specific dependency tables."""
    names: set[str] = set()
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        names.update(manifest.get(section, {}))
    for target in manifest.get("target", {}).values():
        if isinstance(target, dict):
            names.update(dependency_names(target))
    return names


def check_contract_tests_feature() -> None:
    """The core's contract fakes may only be enabled for tests (ADR-0021).

    A crate may enable ``framelet-core``'s ``contract-tests`` feature in
    ``[dev-dependencies]`` only, never in ``[dependencies]`` or
    ``[build-dependencies]``, so fakes cannot reach a production build.
    """
    for root in FIRST_PARTY_CRATES:
        if not root.exists():
            continue
        for manifest_path in root.rglob("Cargo.toml"):
            if "target" in manifest_path.parts:
                continue
            manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
            tables = [manifest, *manifest.get("target", {}).values()]
            for table in tables:
                for section in ("dependencies", "build-dependencies"):
                    spec = table.get(section, {}).get("framelet-core")
                    if isinstance(spec, dict) and "contract-tests" in spec.get("features", []):
                        fail(
                            f"{manifest_path.relative_to(ROOT)} enables framelet-core "
                            f"'contract-tests' in [{section}]; use [dev-dependencies]"
                        )
    print("Contract-test fakes are confined to dev-dependencies.")


def check_core_boundary() -> None:
    manifest_path = ROOT / "crates/core/Cargo.toml"
    manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    unexpected = dependency_names(manifest) - {"framelet-capture-api"}
    if unexpected:
        fail(f"framelet-core has forbidden direct dependencies: {sorted(unexpected)}")

    for source in (ROOT / "crates/core/src").rglob("*.rs"):
        text = source.read_text(encoding="utf-8")
        found = [name for name in FORBIDDEN_CORE_REFERENCES if name in text]
        if found:
            fail(f"{source.relative_to(ROOT)} references adapter/runtime APIs: {found}")
    print("Core inward-only dependency boundary verified.")


def check_serialization_confined() -> None:
    """Only the settings adapter may depend on serde or toml (ADR-0023).

    Core settings types therefore cannot derive serde, and no other crate can
    grow a second persistence format without a reviewed change here.
    """
    for root in FIRST_PARTY_CRATES:
        if not root.exists():
            continue
        for manifest_path in root.rglob("Cargo.toml"):
            if "target" in manifest_path.parts or manifest_path == SERIALIZATION_ADAPTER:
                continue
            manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
            found = sorted(dependency_names(manifest) & SERIALIZATION_DEPENDENCIES)
            if found:
                fail(
                    f"{manifest_path.relative_to(ROOT)} depends on {found}; "
                    "serialization belongs to crates/settings (ADR-0023)"
                )
    print("Serialization dependencies are confined to crates/settings.")


DESKTOP_SOURCES = ROOT / "apps/desktop/src"
DESKTOP_COMPOSITION_ROOT = DESKTOP_SOURCES / "main.rs"
CONCRETE_ADAPTER_REFERENCES = (
    "framelet_capture_audio",
    "framelet_capture_gstreamer",
    "framelet_folder_dialog",
    "framelet_media_gstreamer",
    "framelet_media_wav",
    "framelet_settings",
    "framelet_storage",
)


def package_names(manifest: dict, workspace: dict) -> set[str]:
    """Direct dependencies by package name, so that a rename hides nothing."""
    names: set[str] = set()
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        for key, spec in manifest.get(section, {}).items():
            if isinstance(spec, dict) and spec.get("workspace"):
                spec = workspace.get(key, {})
            names.add(spec.get("package", key) if isinstance(spec, dict) else key)
    for target in manifest.get("target", {}).values():
        if isinstance(target, dict):
            names |= package_names(target, workspace)
    return names


def media_backend_violations(root: Path) -> list[str]:
    """First-party crates other than its adapters that name the backend."""
    workspace_manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    workspace = workspace_manifest.get("workspace", {}).get("dependencies", {})
    violations = []
    for folder in FIRST_PARTY_CRATES:
        for manifest_path in sorted((root / folder.name).rglob("Cargo.toml")):
            relative = manifest_path.relative_to(root)
            if "target" in relative.parts or relative.as_posix() in (
                *MEDIA_BACKEND_ADAPTERS,
                MEDIA_BACKEND_EVALUATION,
            ):
                continue
            manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
            found = sorted(
                name for name in package_names(manifest, workspace) if MEDIA_BACKEND_DEPENDENCY.match(name)
            )
            if found:
                violations.append(f"{relative.as_posix()} depends on {found}")
    return violations


def screen_selection_violations(root: Path) -> list[str]:
    """First-party crates other than the capture adapter that select screens."""
    workspace_manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    workspace = workspace_manifest.get("workspace", {}).get("dependencies", {})
    violations = []
    for folder in FIRST_PARTY_CRATES:
        for manifest_path in sorted((root / folder.name).rglob("Cargo.toml")):
            relative = manifest_path.relative_to(root)
            if "target" in relative.parts or relative.as_posix() == SCREEN_SELECTION_ADAPTER:
                continue
            manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
            found = sorted(package_names(manifest, workspace) & SCREEN_SELECTION_DEPENDENCIES)
            if found:
                violations.append(f"{relative.as_posix()} depends on {found}")
    return violations


def check_screen_selection_confined() -> None:
    violations = screen_selection_violations(ROOT)
    if violations:
        fail("; ".join(violations) + f"; it belongs to {SCREEN_SELECTION_ADAPTER} (ADR-0038)")
    print("Screen selection dependencies are confined to the capture adapter.")


def check_media_backend_confined() -> None:
    violations = media_backend_violations(ROOT)
    if violations:
        fail(
            "; ".join(violations)
            + f"; the media backend belongs to {' and '.join(MEDIA_BACKEND_ADAPTERS)} (ADR-0031, ADR-0038)"
        )
    print("Media backend dependencies are confined to the media and capture adapters.")


def check_desktop_modules() -> None:
    """Desktop modules forbid unsafe code; only main.rs names adapters.

    ``main.rs`` is a Slint entry point with ``deny(unsafe_code)`` (ADR-0019);
    every other module in the desktop crate must declare
    ``#![forbid(unsafe_code)]`` and must not reference concrete adapter
    crates, so the composition root stays the only place adapters are built.
    """
    for source in sorted(DESKTOP_SOURCES.rglob("*.rs")):
        if source == DESKTOP_COMPOSITION_ROOT:
            continue
        text = source.read_text(encoding="utf-8")
        relative = source.relative_to(ROOT)
        if "#![forbid(unsafe_code)]" not in text:
            fail(f"{relative} must declare #![forbid(unsafe_code)]")
        found = [name for name in CONCRETE_ADAPTER_REFERENCES if name in text]
        if found:
            fail(f"{relative} references concrete adapters {found}; only main.rs composes them")
    print("Desktop modules forbid unsafe code and leave adapter construction to main.rs.")


if __name__ == "__main__":
    check_first_party_crates()
    check_core_boundary()
    check_contract_tests_feature()
    check_serialization_confined()
    check_media_backend_confined()
    check_screen_selection_confined()
    check_desktop_modules()
