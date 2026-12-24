# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Verify that a qualification lane runs the declared test IDs."""

import ast
import inspect
import textwrap
import unittest
lazy from collections.abc import Iterator


def cases(suite: unittest.TestSuite) -> Iterator[unittest.TestCase]:
    """Iterate the concrete tests in a nested unittest suite."""
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from cases(item)
        else:
            yield item


def check_ids(suite: unittest.TestSuite, expected: list[str]) -> None:
    """Refuse empty, changed, or duplicate inventories before running tests."""
    actual = [test.id() for test in cases(suite)]
    if not expected or len(expected) != len(set(expected)):
        message = "A qualification inventory must contain distinct test IDs."
        raise ValueError(message)
    if len(actual) != len(set(actual)):
        message = "Qualification discovered duplicate test IDs."
        raise ValueError(message)
    missing = set(expected) - set(actual)
    added = set(actual) - set(expected)
    if missing or added:
        message = f"Qualification test IDs differ. Missing {sorted(missing)!r}. Extra {sorted(added)!r}."
        raise ValueError(message)


def check_no_test_returns(source: str) -> None:
    """Reject explicit early returns in an inventory test body."""
    roots = ast.parse(textwrap.dedent(source)).body
    for root in roots:
        if not isinstance(root, (ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        pending: list[ast.AST] = list(root.body)
        while pending:
            statement = pending.pop()
            if isinstance(statement, ast.Return):
                message = f"Test {root.name} contains an early return."
                raise TypeError(message)
            if not isinstance(statement, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                pending.extend(ast.iter_child_nodes(statement))


def check_test_bodies(suite: unittest.TestSuite) -> None:
    """Apply the early-return check to the concrete methods before running them."""
    for test in cases(suite):
        name = test.id().rsplit(".", 1)[-1]
        check_no_test_returns(inspect.getsource(getattr(test, name)))


def check_result(result: unittest.TestResult, expected: int) -> bool:
    """Require every declared test to pass without skips or expected failures."""
    return (
        expected > 0
        and result.wasSuccessful()
        and result.testsRun == expected
        and not result.skipped
        and not result.expectedFailures
    )
