# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Negative controls for centralized lint and mandatory suite completion."""

import tempfile
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path

from tests.policy import check_policy, is_python_source
from tests.qualify import parse_options, verify_result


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
                ("fixture.rs", "#[allow(clippy::unwrap_used)]"),
                ("fixture.rs", "#![cfg_attr(debug_assertions, expect(clippy::unwrap_used))]"),
                ("bootstrap.sh.in", "# shellcheck disable=SC2086"),
            ):
                script = root / name
                script.write_text(directive + "\n", encoding="utf-8")
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "central analyzer settings"):
                    check_policy([script], root)

    def test_success_without_required_results_is_rejected(self) -> None:
        result = unittest.TestResult()
        self.assertTrue(result.wasSuccessful())
        self.assertFalse(verify_result(result, 0))
        self.assertFalse(verify_result(result, 1))
        case = unittest.FunctionTestCase(lambda: None)
        case.run(result)
        self.assertTrue(verify_result(result, 1))
        result.addSkip(case, "negative control")
        self.assertFalse(verify_result(result, 1))

    def test_pyw_is_in_the_same_policy_scope(self) -> None:
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            script = root / "entry.pyw"
            self.assertTrue(is_python_source(script))
            script.write_text("undefined_value  # noqa: F821\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "root pyproject.toml"):
                check_policy([script], root)

    def test_windows_only_options_are_refused_before_lane_dispatch(self) -> None:
        for lane in ([], ["--install-ruff"], ["--posix", "/bin/sh"]):
            for flag in (
                ["--standard-user"],
                ["--disposable-registry"],
                ["--source", "a" * 40],
                ["--temp", "wherever"],
            ):
                diagnostic = StringIO()
                with (
                    self.subTest(lane=lane, flag=flag),
                    redirect_stderr(diagnostic),
                    self.assertRaises(SystemExit) as result,
                ):
                    parse_options([*lane, *flag])
                self.assertEqual(result.exception.code, 2)
                self.assertIn(f"{flag[0]} requires --windows", diagnostic.getvalue())

    def test_windows_requires_explicit_disposable_registry(self) -> None:
        diagnostic = StringIO()
        with redirect_stderr(diagnostic), self.assertRaises(SystemExit) as result:
            parse_options(["--windows", "powershell.exe", "--standard-user"])
        self.assertEqual(result.exception.code, 2)
        self.assertIn("--windows requires --disposable-registry", diagnostic.getvalue())
