# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Qualification of rendered launchers against shared bootstrap cases."""

lazy import unittest


def load_tests(
    _loader: unittest.TestLoader, standard: unittest.TestSuite, _pattern: str | None
) -> unittest.TestSuite:
    """Keep portable discovery separate from the explicitly selected native modules."""
    return standard
