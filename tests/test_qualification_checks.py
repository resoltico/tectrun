# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Rejection fixtures for the source contract gates."""

import unittest
from pathlib import Path

from tests.qualification_checks import changelog_format, dependency_boundary, image_pins, pin_consistency

ROOT = Path(__file__).resolve().parents[1]


def read(name: str) -> str:
    """Read the exact bytes of a text fixture as UTF-8."""
    return (ROOT / name).read_text(encoding="utf-8")


class QualificationChecksTests(unittest.TestCase):
    def test_base_image_pins_refuse_a_different_python_version(self) -> None:
        with self.assertRaisesRegex(ValueError, "python container disagrees"):
            image_pins(read("tests/gates/image-pin-broken.txt"), "3.15.3", "1.100.1")

    def test_dependency_boundary_refuses_an_adapter_in_core(self) -> None:
        with self.assertRaisesRegex(ValueError, "tectrun-core.*tectrun-os"):
            dependency_boundary(read("tests/gates/metadata-broken.json"))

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
