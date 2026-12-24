# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""A gate control that distinguishes PATH rollback divergence from infrastructure failure."""

import os
import sys
from pathlib import Path

from tests.model.driver import releases, rules
from tests.model.faults import cases, commit_row, crash_and_compare
from tests.model.observation import Observation, registry_for_disposable_user
from tests.tectrun_fixture import workspace


def main() -> int:
    """Return 1 only when the expected mutation changes observed PATH state."""
    model_rules = rules()
    if not model_rules["path_enabled"]:
        sys.stderr.write("The PATH mutation control needs a disposable registry or Unix startup files.\n")
        return 2
    try:
        binary = Path(os.environ["TECTRUN_TEST_MUTANT_ENGINE"]).resolve(strict=True)
        with workspace() as root, registry_for_disposable_user():
            fixture = releases(root, binary)
            world = Observation(root / "path-rollback", fixture, model_rules)
            case = next(candidate for candidate in cases() if candidate["name"] == "install")
            # The final edit is PATH. A durable intent precedes applying it.
            crash_and_compare(world, case, commit_row(case, model_rules) - 1, "before")
    except AssertionError as error:
        if str(error).startswith(("user startup bytes:", "unexpanded user Path and kind:")):
            sys.stderr.write(f"PATH rollback differs from the reference model. {error}\n")
            return 1
        sys.stderr.write(f"Unexpected mutation-control failure: {error}\n")
        return 2
    except (OSError, KeyError, ValueError, TypeError) as error:
        sys.stderr.write(f"Could not run the mutation control: {error}\n")
        return 2
    sys.stdout.write("No PATH rollback divergence.\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
