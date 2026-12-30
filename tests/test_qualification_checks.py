# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Rejection fixtures for the source contract gates."""

import shutil
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

from tests.model.durability import _require_unused_device
from tests.policy import check_policy
from tests.qualification_checks import changelog_format, dependency_boundary, image_pins, pin_consistency

ROOT = Path(__file__).resolve().parents[1]


def read(name: str) -> str:
    """Read the exact bytes of a text fixture as UTF-8."""
    return (ROOT / name).read_text(encoding="utf-8")


class QualificationChecksTests(unittest.TestCase):
    def test_source_policy_rejects_inline_lint_bypasses(self) -> None:
        controls = [
            ("fixture.py", "value = 1  # noqa: F841\n"),
            ("fixture.sh", "# shellcheck disable=SC2086\n"),
            ("fixture.ps1", "[Diagnostics.CodeAnalysis.SuppressMessage('PSAvoidUsingWriteHost','')]\n"),
            ("fixture.rs", "#[allow(clippy::unwrap_used)]\n"),
            ("fixture.rs", read("tests/gates/lint-bypass.rs.txt")),
        ]
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            for name, directive in controls:
                source = root / name
                source.write_text(directive, encoding="utf-8")
                with (
                    self.subTest(name=name, directive=directive),
                    self.assertRaisesRegex(ValueError, "configure lint exceptions|central analyzer settings"),
                ):
                    check_policy([source], root)

    def test_base_image_pins_refuse_a_different_python_version(self) -> None:
        with self.assertRaisesRegex(ValueError, "python container disagrees"):
            image_pins(read("tests/gates/image-pin-broken.txt"), "3.15.3", "1.100.1")

        source = read(".github/qualification/Dockerfile")
        image_pins(source + "\nfrom --platform=linux/arm64 PYTHON\n", "3.15.3", "1.100.1")
        for extra in (
            "from alpine:latest",
            " FROM --platform=linux/arm64 busybox AS extra",
            "# comment \\\nFROM busybox",
        ):
            with self.subTest(extra=extra), self.assertRaisesRegex(ValueError, "pinned by digest"):
                image_pins(f"{source}\n{extra}\n", "3.15.3", "1.100.1")
        stale = source.replace("python:3.15.3-slim-trixie", "python:3.15.2-slim-trixie")
        with self.assertRaisesRegex(ValueError, "python-debian container disagrees"):
            image_pins(stale, "3.15.3", "1.100.1")

    def test_dependency_boundary_refuses_an_adapter_in_core(self) -> None:
        with self.assertRaisesRegex(ValueError, "tectrun-core.*tectrun-os"):
            dependency_boundary(read("tests/gates/metadata-broken.json"))

    def test_dependency_boundary_refuses_forbidden_crate_edges(self) -> None:
        cargo = shutil.which("cargo")
        if cargo is None:
            self.fail("Cargo is required for qualification.")
        # Cargo loads the dependency edge from a manifest, as in production.
        # The fixture has no external resolution or source compilation.
        fixture_packages = [
            "tectrun",
            "tectrun-core",
            "tectrun-engine",
            "tectrun-lifecycle",
            "tectrun-os",
            "tectrun-plan",
            "tectrun-publisher",
            "tectrun-record",
            "tectrun-terminal",
        ]
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root / "Cargo.toml").write_text(
            f'[workspace]\nresolver = "3"\nmembers = {fixture_packages!r}\n', encoding="utf-8"
        )
        for name in fixture_packages:
            source = root / name / "src"
            source.mkdir(parents=True)
            (source / "lib.rs").touch()
            (source.parent / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion = "0.0.0"\nedition = "2024"\n', encoding="utf-8"
            )
        command = (cargo, "metadata", "--offline", "--format-version", "1", "--no-deps")
        for owner, application in (("tectrun", "tectrun-publisher"), ("tectrun-engine", "tectrun-lifecycle")):
            with (root / owner / "Cargo.toml").open("a", encoding="utf-8") as manifest:
                manifest.write("[dependencies]\n")
                for dependency in ("tectrun-core", application, "tectrun-terminal"):
                    manifest.write(f'{dependency} = {{ path = "../{dependency}" }}\n')
        dependency_boundary(subprocess.check_output(command, cwd=root, text=True))
        for owner, dependency, declaration in (
            ("tectrun-lifecycle", "tectrun-engine", "\n[dependencies]\n"),
            ("tectrun-terminal", "tectrun-os", "\n[dependencies]\n"),
            ("tectrun", "tectrun-os", ""),
            ("tectrun-engine", "tectrun-os", ""),
            ("tectrun-engine", "tectrun-plan", "\n[build-dependencies]\n"),
            ("tectrun-engine", "tectrun-record", "\n[dev-dependencies]\n"),
        ):
            manifest = root / owner / "Cargo.toml"
            original = manifest.read_text(encoding="utf-8")
            with self.subTest(owner=owner, dependency=dependency):
                manifest.write_text(
                    original + declaration + f'{dependency} = {{ path = "../{dependency}" }}\n',
                    encoding="utf-8",
                )
                metadata = subprocess.check_output(command, cwd=root, text=True)
                with self.assertRaisesRegex(ValueError, f"{owner}.*{dependency}"):
                    dependency_boundary(metadata)
                manifest.write_text(original, encoding="utf-8")

    def test_nbd_preflight_refuses_aliases_and_distinct_misnamed_devices(self) -> None:
        device = MagicMock(spec=Path)
        device.name = "nbd1"
        device.__str__.return_value = "/dev/nbd1"
        device_numbers = SimpleNamespace(major=lambda _: 43, minor=lambda value: value)
        with (
            patch("tests.model.durability.os", device_numbers),
            patch.object(Path, "exists", return_value=False),
            patch.object(
                Path,
                "read_text",
                autospec=True,
                side_effect=lambda path, **_: "43:32\n" if path.name == "dev" else "0\n",
            ),
        ):
            device.lstat.return_value = SimpleNamespace(st_mode=stat.S_IFBLK, st_rdev=32)
            _require_unused_device(device)
            for minor in (0, 448):
                with self.subTest(minor=minor):
                    device.lstat.return_value = SimpleNamespace(st_mode=stat.S_IFBLK, st_rdev=minor)
                    with self.assertRaisesRegex(ValueError, f"device number 43:{minor}; sysfs reports 43:32"):
                        _require_unused_device(device)

    def test_changelog_refuses_out_of_order_headings(self) -> None:
        with self.assertRaisesRegex(ValueError, "Unexpected Unreleased heading"):
            changelog_format(read("tests/gates/changelog-broken.md"))
        changelog_format(read("CHANGELOG.md"))

    def test_pin_consistency_refuses_a_mismatched_rust_pin(self) -> None:
        with self.assertRaisesRegex(ValueError, "Rust version disagrees"):
            pin_consistency(
                python_pin=read(".python-version"),
                pyproject=read("pyproject.toml"),
                requirements=read("tests/requirements-dev.txt"),
                toolchain=read("tests/gates/pin-broken.toml"),
                cargo=read("Cargo.toml"),
            )
