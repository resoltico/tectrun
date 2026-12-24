# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Reject incomplete lanes and count changes even when unittest reports success."""

import unittest
from pathlib import Path

from tests.inventory import check_ids, check_no_test_returns, check_result


class InventoryTests(unittest.TestCase):
    def test_inventory_rejects_an_early_return(self) -> None:
        controls = Path(__file__).with_name("gates")
        with self.assertRaisesRegex(TypeError, "early return"):
            check_no_test_returns((controls / "early-return.py.txt").read_text(encoding="utf-8"))

    def test_inventory_rejects_missing_extra_and_duplicate_cases(self) -> None:
        first = unittest.FunctionTestCase(lambda: None)
        second = unittest.FunctionTestCase(str)
        standard = unittest.TestSuite([first])
        check_ids(standard, [first.id()])

        with self.assertRaisesRegex(ValueError, "Missing"):
            check_ids(standard, [first.id(), second.id()])
        with self.assertRaisesRegex(ValueError, "Extra"):
            check_ids(unittest.TestSuite([first, second]), [first.id()])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            check_ids(unittest.TestSuite([first, first]), [first.id()])

    def test_result_rejects_empty_and_skipped_runs(self) -> None:
        result = unittest.TestResult()
        self.assertFalse(check_result(result, 0))
        case = unittest.FunctionTestCase(lambda: None)
        case.run(result)
        self.assertTrue(check_result(result, 1))
        result.addSkip(case, "negative control")
        self.assertFalse(check_result(result, 1))
