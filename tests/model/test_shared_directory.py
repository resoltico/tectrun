# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Concurrent products in a shared directory keep separate state and user files."""

import json
import subprocess
import unittest
from contextlib import ExitStack
lazy from pathlib import Path

from tests.model.driver import rules
from tests.model.observation import (
    POSIX_BASE,
    REGISTRY_BASE,
    _expandable_registry_path,
    _get_registry_path,
    _set_registry_path,
    registry_for_disposable_user,
    require_equal,
)
from tests.model.reference import OLDER
from tests.tectrun_fixture import prepare, require, timeout, wait_marker, workspace
lazy from tests.tectrun_fixture import Release


def _request_path_edits(release: Release, home: Path, **overrides: str) -> dict[str, str]:
    return release.environment(home, **{f"{release.prefix}_NO_MODIFY_PATH": "0", **overrides})


def _require_user_path(profile: Path, registry_path: tuple[str, int] | None) -> None:
    if registry_path is None:
        require_equal("shared startup bytes", profile.read_bytes(), POSIX_BASE)
    else:
        require_equal("shared unexpanded user Path and kind", _get_registry_path(), registry_path)


class SharedDirectoryTests(unittest.TestCase):
    """Independent product locks allow both installers to reach their probes."""

    def test_two_products_share_one_directory(self) -> None:
        model_rules = rules()
        if not model_rules["path_enabled"]:
            message = "Shared-directory PATH qualification requires a disposable Windows registry."
            raise RuntimeError(message)
        with workspace() as root, registry_for_disposable_user():
            alpha = prepare(root / "alpha", OLDER, command="fixture-alpha", probe_mode="blocked")
            beta = prepare(root / "beta", OLDER, command="fixture-beta", probe_mode="blocked")
            shared = root / "bin"
            shared.mkdir()
            foreign = shared / "already-here"
            foreign.write_bytes(b"outside either product\n")
            home = root / "home"
            home.mkdir()
            profile = home / ".profile"
            registry_path = None
            if model_rules["registry"]:
                registry_path = _expandable_registry_path(REGISTRY_BASE)
                _set_registry_path(registry_path)
            else:
                profile.write_bytes(POSIX_BASE)
            pair = (alpha, beta)
            self._install_pair(root, home, shared, pair)
            for release in pair:
                require_equal(release.command, (shared / release.exe).read_bytes(), release.payload)
                record = json.loads((release.record(shared) / "record.json").read_bytes())
                require_equal("shared directory PATH ownership", record["path_edits"], [])
            _require_user_path(profile, registry_path)
            require(
                alpha.run(shared, home, "--uninstall", installed=True, env=_request_path_edits(alpha, home))
            )
            require_equal("second product remains executable", (shared / beta.exe).read_bytes(), beta.payload)
            require(
                beta.run(shared, home, "--uninstall", installed=True, env=_request_path_edits(beta, home))
            )
            _require_user_path(profile, registry_path)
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

    def _install_pair(self, root: Path, home: Path, shared: Path, pair: tuple[Release, Release]) -> None:
        permits = root / "release-both-probes"
        markers = (root / "alpha-ready", root / "beta-ready")
        with ExitStack() as processes:
            children: list[subprocess.Popen[bytes]] = []
            try:
                for release, marker in zip(pair, markers, strict=True):
                    children.append(
                        processes.enter_context(
                            subprocess.Popen(
                                release.invocation(shared),
                                stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE,
                                env=_request_path_edits(
                                    release,
                                    home,
                                    TECTRUN_TEST_PROBE_MARKER=str(marker),
                                    TECTRUN_TEST_PROBE_RELEASE=str(permits),
                                ),
                            )
                        )
                    )
                for child, marker in zip(children, markers, strict=True):
                    wait_marker(marker, child)
                permits.touch()
                for child in children:
                    stdout, stderr = child.communicate(timeout=timeout(45))
                    require(subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr))
                    self.assertIn(
                        b"PATH was left unchanged because other files share this directory.", stderr
                    )
            finally:
                permits.touch()
                for child in children:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(5))
