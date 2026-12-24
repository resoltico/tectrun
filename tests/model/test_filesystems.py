# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Linux special-filesystem tests on explicitly supplied disposable mounts."""

import errno
import os
import sys
import tempfile
import unittest
from pathlib import Path

from tests.model.driver import engine_args, environment, releases, rules, step
from tests.model.observation import Observation, require_equal
from tests.model.reference import NEWER, OLDER, Operation, State
from tests.product_observation import observe_product_paths
from tests.tectrun_fixture import prepare, require, workspace

_MIB = 1024 * 1024


def _mount(variable: str, *, read_only: bool) -> tuple[Path, int]:
    if sys.platform != "linux":
        msg = "Special-filesystem model tests require disposable Linux mounts."
        raise RuntimeError(msg)
    root = Path(os.environ[variable]).resolve(strict=True)
    if root == root.parent or (not read_only and not root.is_mount()):
        msg = f"{variable} must be a dedicated mount other than the system root."
        raise ValueError(msg)
    stats = os.statvfs(root)
    if bool(stats.f_flag & os.ST_RDONLY) != read_only:
        msg = f"{variable} must be mounted {'read-only' if read_only else 'read-write'}."
        raise ValueError(msg)
    return root, stats.f_blocks * stats.f_frsize


def _fill_volume(sink: Path, capacity: int) -> None:
    data = b"x" * _MIB
    with sink.open("wb", buffering=0) as writer:
        for _ in range(capacity // len(data) + 2):
            try:
                writer.write(data)
            except OSError as error:
                if error.errno != errno.ENOSPC:
                    raise
                return
    msg = "The disposable, capacity-bounded disk did not produce ENOSPC."
    raise AssertionError(msg)


class FilesystemTests(unittest.TestCase):
    """Use kernel filesystem failures and check the external settled state."""

    def test_full_filesystem_preserves_active_installation(self) -> None:
        volume, capacity = _mount("TECTRUN_TEST_FULL_FS_ROOT", read_only=False)
        if capacity > 128 * _MIB:
            msg = "TECTRUN_TEST_FULL_FS_ROOT must be a disposable filesystem of at most 128 MiB."
            raise ValueError(msg)
        model_rules = rules()
        with (
            workspace() as fixtures,
            tempfile.TemporaryDirectory(dir=volume, prefix="tectrun-full-") as data,
        ):
            images = releases(fixtures)
            world = Observation(Path(data) / "state", images, model_rules)
            old = step(world, State(), Operation("install", OLDER))
            filler = Path(data) / "fill"
            try:
                _fill_volume(filler, capacity)
                update = images[NEWER]
                args = engine_args(Operation("update", NEWER), model_rules)
                result = update.run(world.install, world.home, *args, env=environment(world, update))
                require(result, 1)
                self.assertIn(b"No space left on device", result.stderr)
                world.assert_matches(old)
            finally:
                filler.unlink(missing_ok=True)

    def test_readonly_filesystem_refuses_without_mutation(self) -> None:
        volume, _ = _mount("TECTRUN_TEST_READONLY_FS_ROOT", read_only=True)
        if any(volume.iterdir()):
            msg = "TECTRUN_TEST_READONLY_FS_ROOT must be empty."
            raise ValueError(msg)
        with workspace() as fixtures:
            release = prepare(fixtures / "image", OLDER)
            before = observe_product_paths(volume)
            result = release.run(volume / "bin", fixtures / "home", "--no-modify-path")
            require(result, 1)
            self.assertIn(b"Read-only file system", result.stderr)
            require_equal("read-only volume inventory", observe_product_paths(volume), before)
