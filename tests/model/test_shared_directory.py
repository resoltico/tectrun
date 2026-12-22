# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Concurrent products in a shared directory keep separate state and user files."""

import json
import subprocess
import unittest
from contextlib import ExitStack

from tests.model.observation import POSIX_BASE, require_equal
from tests.model.reference import OLDER
from tests.tectrun_fixture import prepare, require, timeout, wait_marker, workspace


class SharedDirectoryTests(unittest.TestCase):
    """Independent product locks allow both installers to reach their probes."""

    def test_two_products_share_one_directory(self) -> None:
        with workspace() as root:
            alpha = prepare(root / "alpha", OLDER, command="fixture-alpha", probe_mode="blocked")
            beta = prepare(root / "beta", OLDER, command="fixture-beta", probe_mode="blocked")
            shared = root / "bin"
            shared.mkdir()
            foreign = shared / "already-here"
            foreign.write_bytes(b"outside either product\n")
            home = root / "home"
            home.mkdir()
            profile = home / ".profile"
            profile.write_bytes(POSIX_BASE)
            permits = root / "release-both-probes"
            markers = (root / "alpha-ready", root / "beta-ready")
            pair = (alpha, beta)
            with ExitStack() as processes:
                children = tuple(
                    processes.enter_context(
                        subprocess.Popen(
                            release.invocation(shared),
                            stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE,
                            env=release.environment(
                                home,
                                TECTRUN_TEST_PROBE_MARKER=str(marker),
                                TECTRUN_TEST_PROBE_RELEASE=str(permits),
                            ),
                        )
                    )
                    for release, marker in zip(pair, markers, strict=True)
                )
                try:
                    for child, marker in zip(children, markers, strict=True):
                        wait_marker(marker, child)
                finally:
                    permits.touch()
                for child in children:
                    stdout, stderr = child.communicate(timeout=timeout(45))
                    require(subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr))
            for release in pair:
                require_equal(release.command, (shared / release.exe).read_bytes(), release.payload)
                record = json.loads((release.record(shared) / "record.json").read_bytes())
                require_equal("shared directory PATH ownership", record["path_edits"], [])
            require_equal("shared startup bytes", profile.read_bytes(), POSIX_BASE)
            require(alpha.run(shared, home, "--uninstall", installed=True))
            require_equal("second product remains executable", (shared / beta.exe).read_bytes(), beta.payload)
            require(beta.run(shared, home, "--uninstall", installed=True))
            require_equal(
                "final shared inventory",
                {file.name for file in shared.iterdir()},
                {
                    foreign.name,
                    f".{alpha.command}-install.lock",
                    f".{beta.command}-install.lock",
                },
            )
            require_equal("unowned file bytes", foreign.read_bytes(), b"outside either product\n")
