# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Negative controls for centralized source policy."""

import tempfile
import unittest
from pathlib import Path

from tests.policy import check_policy, is_python_source


class PolicyTests(unittest.TestCase):
    def test_inline_bypasses_and_nested_config_are_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            module = root / "legitimate.py"
            module.write_text('quoted = "# noqa is data, not a directive"\n', encoding="utf-8")
            check_policy([module], root)
            for comment in ("noqa: F841", "ruff: noqa", "fmt: off", "isort: skip", "nosec"):
                module.write_text(f"x = 1  # {comment}\n", encoding="utf-8")
                with self.subTest(comment=comment), self.assertRaisesRegex(ValueError, "root pyproject.toml"):
                    check_policy([module], root)
            for name in (".ruff.toml", "ruff.toml", "pyproject.toml"):
                config = root / "nested" / name
                config.parent.mkdir(exist_ok=True)
                config.touch()
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "root pyproject.toml"):
                    check_policy([config], root)
            for name, directive in (
                ("fixture.sh", "# shellcheck disable=SC1112"),
                ("fixture.ps1", "[Diagnostics.CodeAnalysis.SuppressMessage('PSAvoidUsingWriteHost','')]"),
                ("bootstrap.sh.in", "# shellcheck disable=SC2086"),
            ):
                script = root / name
                script.write_text(directive + "\n", encoding="utf-8")
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "central analyzer settings"):
                    check_policy([script], root)

    def test_pyw_is_in_the_same_policy_scope(self) -> None:
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            script = root / "entry.pyw"
            self.assertTrue(is_python_source(script))
            script.write_text("undefined_value  # noqa: F821\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "root pyproject.toml"):
                check_policy([script], root)
