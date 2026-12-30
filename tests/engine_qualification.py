# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Run an inventoried Tectrun engine qualification lane."""

import argparse
import platform
import sys
import tomllib
import unittest
from pathlib import Path

from tests.inventory import check_ids, check_result, check_test_bodies

ROOT = Path(__file__).resolve().parents[1]
_LANES = {
    "portable": (
        "tests.test_inventory",
        "tests.test_nightly_report",
        "tests.test_policy",
        "tests.test_qualification_checks",
        "tests.test_qualification_plan",
        "tests.test_tools",
    ),
    "boot-sh": ("tests.bootstrap.test_sh",),
    "boot-sh-noexec": ("tests.bootstrap.test_sh_noexec",),
    "boot-powershell": ("tests.bootstrap.test_powershell",),
    "windows-standard": ("tests.e2e.test_windows_standard.StandardUserTests",),
    "e2e": (),
    "model": ("tests.model.test_lifecycle",),
    "model-nightly": ("tests.model.test_lifecycle.LifecycleModelTests.test_seeded_lifecycles",),
    "model-filesystems": ("tests.model.test_filesystems",),
}


class LaneArguments(argparse.Namespace):
    """Parsed qualification arguments."""

    lane: str


def _python_version() -> None:
    pinned = (ROOT / ".python-version").read_text(encoding="ascii").strip()
    if platform.python_implementation() != "CPython" or platform.python_version() != pinned:
        message = f"Use the qualification interpreter CPython {pinned}."
        raise RuntimeError(message)


def _expected(lane: str) -> list[str]:
    inventory = tomllib.loads((ROOT / "tests" / "inventory.toml").read_text(encoding="utf-8"))
    expected: list[str] = []
    if sys.platform == "win32":
        sections = ("all", "windows")
    elif sys.platform == "linux":
        sections = ("all", "unix", "linux")
    else:
        sections = ("all", "unix")
    for section in sections:
        ids = inventory[lane].get(section, [])
        if not isinstance(ids, list):
            message = f"Malformed qualification inventory for {lane}.{section}."
            raise TypeError(message)
        for item in ids:
            if not isinstance(item, str):
                message = f"Qualification test IDs for {lane}.{section} must be strings."
                raise TypeError(message)
            expected.append(item)
    return expected


def _e2e_modules() -> list[str]:
    module = "tests.e2e.test_engine"
    if sys.platform == "win32":
        return [f"{module}.Portable", f"{module}.Windows"]
    return [
        f"{module}.Portable",
        f"{module}.Unix",
        *([f"{module}.Linux"] if sys.platform == "linux" else []),
    ]


def main(argv: list[str] | None = None) -> int:
    """Run the requested lane and verify its inventory and completion."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lane", required=True, choices=_LANES)
    arguments = LaneArguments()
    parser.parse_args(argv, namespace=arguments)
    lane = arguments.lane
    _python_version()
    loader = unittest.TestLoader()
    modules = _e2e_modules() if lane == "e2e" else list(_LANES[lane])
    if lane == "portable" and sys.platform != "win32":
        modules.extend(
            ("tests.test_release_build", "tests.test_release_publish", "tests.test_release_qualification")
        )
    if lane == "model" and sys.platform != "win32":
        modules.append("tests.model.test_handoff")
    if lane == "model":
        modules.append("tests.model.test_shared_directory")
    suite = loader.loadTestsFromNames(modules)
    expected = _expected(lane)
    check_ids(suite, expected)
    check_test_bodies(suite)
    outcome = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if check_result(outcome, len(expected)) else 1


if __name__ == "__main__":
    raise SystemExit(main())
