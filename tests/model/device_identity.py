# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Check recovery of an ext4 image reattached to a different NBD device."""

import argparse
import os
import shutil
import stat
import tempfile
from pathlib import Path

from tests.engine_qualification import _python_version
from tests.model.driver import releases, rules, step
from tests.model.durability import _mounted, _require_unused_device, _run
from tests.model.faults import (
    Case,
    abort_at,
    cases,
    commit_row,
    environment,
    fault_engine,
    initial_state,
    operation,
    recover_and_compare,
)
from tests.model.observation import Observation, require_equal
from tests.model.reference import Operation
from tests.product_observation import observe_product_paths
from tests.tectrun_fixture import require


class Arguments(argparse.Namespace):
    """Two exclusive devices in the disposable Linux VM."""

    original: Path
    reattached: Path


def _refuse_recovery(world: Observation, case: Case, changed: Path) -> None:
    release = world.releases[case["requested"]]
    empty = world.base / "empty"
    empty.mkdir(exist_ok=True)
    before = observe_product_paths(world.base)
    result = release.run(
        world.install,
        world.home,
        "--replace-unmanaged",
        "--no-modify-path",
        env=environment(world, release, **{f"{release.prefix}_DOWNLOAD_BASE": str(empty)}),
    )
    require(result, 1)
    if b"Changed(" not in result.stderr or os.fsencode(changed) not in result.stderr:
        msg = f"Expected an identity refusal at {changed}: {result.stderr!r}"
        raise AssertionError(msg)
    require_equal(
        "identity refusal preserved every observed path and byte", observe_product_paths(world.base), before
    )


def _negative_controls(
    world: Observation,
    case: Case,
    image: Path,
    device: Path,
    *,
    retired_executable: bool,
) -> None:
    # Preserve the clone's file handles and inode numbers while assigning
    # a different filesystem identity to the otherwise identical volume.
    mount = world.base.parent
    clone = image.with_name("different-volume.img")
    _run("cp", "--sparse=always", image, clone)
    with _mounted(device, clone, mount, crash=False):
        original_inode = world.install.stat().st_ino
        original_paths = observe_product_paths(world.base)
    # Older tune2fs requires a fresh check before changing a checksummed
    # filesystem UUID. Only the disposable negative-control clone is checked.
    _run("e2fsck", "-f", "-p", clone)
    _run("tune2fs", "-U", "random", clone)
    with _mounted(device, clone, mount, crash=False):
        require_equal(
            "distinct volume kept the installation inode", world.install.stat().st_ino, original_inode
        )
        require_equal(
            "distinct volume kept the observed installation",
            observe_product_paths(world.base),
            original_paths,
        )
        _refuse_recovery(world, case, world.install)
    clone.unlink()

    with _mounted(device, image, mount, crash=False):
        saved = world.install.with_name("original-bin")
        mode = stat.S_IMODE(world.install.stat().st_mode)
        original_inode = world.install.stat().st_ino
        world.install.rename(saved)
        world.install.mkdir()
        world.install.chmod(mode)
        for entry in saved.iterdir():
            entry.rename(world.install / entry.name)
        try:
            require_equal(
                "substituted directory has a different inode",
                world.install.stat().st_ino != original_inode,
                expected=True,
            )
            _refuse_recovery(world, case, world.install)
        finally:
            for entry in world.install.iterdir():
                entry.rename(saved / entry.name)
            world.install.rmdir()
            saved.rename(world.install)

        if retired_executable:
            release = world.releases[case["requested"]]
            retired = (
                world.install
                / f".{release.command}-transaction"
                / "work"
                / "retired"
                / "executable"
                / world.program.name
            )
            held = world.base / "original-executable"
            retired.rename(held)
            shutil.copy2(held, retired)
            try:
                require_equal(
                    "substituted executable has identical bytes", retired.read_bytes(), held.read_bytes()
                )
                require_equal(
                    "substituted executable has a different inode",
                    retired.stat().st_ino != held.stat().st_ino,
                    expected=True,
                )
                _refuse_recovery(world, case, retired)
            finally:
                retired.unlink()
                held.rename(retired)


def main() -> None:
    """Fail if the same image cannot recover after device renumbering."""
    _python_version()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("original", type=Path)
    parser.add_argument("reattached", type=Path)
    args = parser.parse_args(namespace=Arguments())
    for device in (args.original, args.reattached):
        _require_unused_device(device)
    if args.original.stat().st_rdev == args.reattached.stat().st_rdev:
        parser.error("Choose two distinct NBD devices.")

    model = rules()
    all_cases = {case["name"]: case for case in cases()}
    with tempfile.TemporaryDirectory(prefix="tectrun-device-identity-") as directory:
        root = Path(directory)
        mount = root / "mount"
        mount.mkdir()
        images = releases(root, fault_engine())
        for name in ("update", "uninstall"):
            case = all_cases[name]
            requested = operation(case)
            retired_row = 2
            commit = commit_row(case, model)
            # Update row 2 follows the first executable move. Uninstall row
            # 2 follows the startup PATH edit and exercises its journal seal.
            rows = (1, retired_row, commit) if name == "update" else (2, commit)
            for row in rows:
                image = root / f"{name}-{row}.img"
                _run("truncate", "-s", "64M", image)
                _run("mkfs.ext4", "-Fq", "-E", "lazy_itable_init=0,lazy_journal_init=0", image)
                with _mounted(args.original, image, mount, crash=True):
                    world = Observation(mount / "state", images, model)
                    initial = initial_state(world, case)
                    _run("sync", "-f", mount)
                    abort_at(world, requested, row, "after")
                    original = world.install.stat()

                if name == "update" and row in (retired_row, commit):
                    _negative_controls(
                        world,
                        case,
                        image,
                        args.reattached,
                        retired_executable=row == retired_row,
                    )

                with _mounted(args.reattached, image, mount, crash=False):
                    observed = world.install.stat()
                    require_equal("inode of same installation", observed.st_ino, original.st_ino)
                    require_equal("device number changed", observed.st_dev != original.st_dev, expected=True)
                    state = recover_and_compare(world, case, initial, requested, (row, "after"))
                    # Removing an installed product also exercises its startup file identity.
                    if state.record is not None:
                        step(world, state, Operation("uninstall", state.record))
                print(
                    f"{name} row {row}: recovered after device renumbering and verified uninstall.",
                    flush=True,
                )


if __name__ == "__main__":
    main()
