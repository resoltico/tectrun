# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Replay every journal cut with data lost from the LazyFS cache."""

import errno
import os
import select
import tempfile
from pathlib import Path

from tests.engine_qualification import _python_version
from tests.model.driver import releases, rules
from tests.model.durability import _rename_noreplace
from tests.model.faults import (
    abort_at,
    cases,
    commit_row,
    fault_engine,
    initial_state,
    operation,
    recover_and_compare,
)
from tests.model.observation import Observation, require_equal
from tests.tectrun_fixture import timeout


def _clear_cache() -> None:
    completed = os.open(os.environ["TECTRUN_LAZYFS_COMPLETED"], os.O_RDWR | os.O_NONBLOCK)
    try:
        faults = os.open(os.environ["TECTRUN_LAZYFS_FAULTS"], os.O_WRONLY | os.O_NONBLOCK)
        try:
            request = b"lazyfs::clear-cache\n"
            require_equal("cache-loss request bytes", os.write(faults, request), len(request))
        finally:
            os.close(faults)
        ready, _, _ = select.select([completed], [], [], timeout(15))
        if not ready:
            msg = "LazyFS did not acknowledge cache loss."
            raise TimeoutError(msg)
        reply = b"finished::clear-cache\n"
        require_equal("cache-loss acknowledgement", os.read(completed, len(reply)), reply)
    finally:
        os.close(completed)


def _sync_tree(root: Path) -> None:
    # The model's fixture observations assume pre-existing data is durable.
    for directory, _, filenames in os.walk(root, topdown=False):
        for path in [*(Path(directory) / filename for filename in filenames), Path(directory)]:
            descriptor = os.open(path, os.O_RDONLY)
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)


def _controls(mount: Path, backing: Path) -> None:
    source, occupied, vacant = (mount / name for name in ("source", "occupied", "vacant"))
    source.write_bytes(b"durable")
    occupied.write_bytes(b"disposable")
    try:
        _rename_noreplace(source, occupied)
    except OSError as error:
        if error.errno != errno.EEXIST:
            raise
    else:
        msg = "RENAME_NOREPLACE accepted an occupied destination."
        raise AssertionError(msg)
    require_equal("occupied path bytes", occupied.read_bytes(), b"disposable")
    require_equal("source bytes after refused rename", source.read_bytes(), b"durable")
    _rename_noreplace(source, vacant)
    with vacant.open("rb") as file:
        os.fsync(file.fileno())
    _clear_cache()
    require_equal("synced bytes after rename", (backing / vacant.name).read_bytes(), b"durable")
    require_equal("unsynced bytes after cache loss", (backing / occupied.name).read_bytes(), b"")
    require_equal("source absent", source.exists(), expected=False)
    print("Atomic no-replace and cache-loss controls passed.", flush=True)


def main() -> None:
    """Compare recovered state after each independent lifecycle cut."""
    _python_version()
    mount = Path(os.environ["TECTRUN_LAZYFS_MOUNT"])
    _controls(mount, Path(os.environ["TECTRUN_LAZYFS_BACKING"]))
    model = rules()
    completed = 0
    with tempfile.TemporaryDirectory(prefix="tectrun-lazyfs-inputs-") as directory:
        images = releases(Path(directory), fault_engine())
        for case in cases():
            final_row = commit_row(case, model)
            for row in range(1, final_row + 1):
                for phase in ("before", "after"):
                    try:
                        with tempfile.TemporaryDirectory(prefix="tectrun-lazyfs-", dir=mount) as root:
                            world = Observation(Path(root) / "state", images, model)
                            initial = initial_state(world, case)
                            _sync_tree(world.base)
                            requested = operation(case)
                            abort_at(world, requested, row, phase)
                            _clear_cache()
                            recover_and_compare(world, case, initial, requested, (row, phase))
                        completed += 1
                    except Exception as error:
                        error.add_note(f"LazyFS crash case={case['name']}, TECTRUN_FAULT={row}:{phase}")
                        raise
            print(f"{case['name']}: {2 * final_row} cuts passed.", flush=True)
    if not completed:
        msg = "No LazyFS lifecycle crash cuts ran."
        raise AssertionError(msg)
    print(f"Recovered from {completed} independent LazyFS cache-loss cuts.", flush=True)


if __name__ == "__main__":
    main()
