# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""The shared launcher cases for the sh lane."""

from . import driver


class BootstrapTests(driver.BootstrapTests):
    """Run only the sh entries in the case table."""

    lane: driver.Lane = "sh"


driver.register_cases(BootstrapTests)
