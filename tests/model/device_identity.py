# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Check recovery of an ext4 image reattached to a different NBD device."""

import argparse
import tempfile
from pathlib import Path

from tests.engine_qualification import _python_version
from tests.model.driver import releases, rules
from tests.model.durability import _mounted, _require_unused_device, _run
from tests.model.faults import (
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
from tests.product_observation import observe_product_paths


class Arguments(argparse.Namespace):
    """Two exclusive devices in the disposable Linux VM."""

    original: Path
    reattached: Path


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

    refusals = []
    case = next(case for case in cases() if case["name"] == "update")
    model = rules()
    with tempfile.TemporaryDirectory(prefix="tectrun-device-identity-") as directory:
        root = Path(directory)
        mount = root / "mount"
        mount.mkdir()
        images = releases(root, fault_engine())
        for row in (1, commit_row(case, model)):
            image = root / f"cut-{row}.img"
            _run("truncate", "-s", "64M", image)
            _run("mkfs.ext4", "-Fq", "-E", "lazy_itable_init=0,lazy_journal_init=0", image)
            phase = "after"
            with _mounted(args.original, image, mount, crash=True):
                world = Observation(mount / "state", images, model)
                initial = initial_state(world, case)
                _run("sync", "-f", mount)
                requested = operation(case)
                abort_at(world, requested, row, phase)
                original = world.install.stat()

            with _mounted(args.reattached, image, mount, crash=False):
                observed = world.install.stat()
                require_equal("inode of same installation", observed.st_ino, original.st_ino)
                require_equal("device number changed", observed.st_dev != original.st_dev, expected=True)
                release = images[requested.release]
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
                if result.returncode == 1 and b"Changed(" in result.stderr:
                    require_equal("read-only recovery refusal", observe_product_paths(world.base), before)
                    refusals.append(row)
                    print(
                        f"Row {row}: recovery refused after st_dev changed from "
                        f"{original.st_dev} to {observed.st_dev}. inode={observed.st_ino}. "
                        f"Diagnostic: {result.stderr.decode(errors='replace').strip()}",
                        flush=True,
                    )
                else:
                    require_equal("exit at missing archive after recovery", result.returncode, 1)
                    recover_and_compare(world, case, initial, requested, (row, phase))

            with _mounted(args.original, image, mount, crash=False):
                recover_and_compare(world, case, initial, requested, (row, phase))
            print(f"Row {row}: recovery and model comparison passed on the original device.", flush=True)

    if refusals:
        msg = f"Same-image recovery after device renumbering remains unqualified at journal rows {refusals}."
        raise AssertionError(msg)


if __name__ == "__main__":
    main()
