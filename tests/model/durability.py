# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Replay the lifecycle model after power-loss cuts on a dedicated Linux test VM."""

import argparse
import ctypes
import errno
import os
import re
import signal
import stat
import subprocess
import tempfile
import time
from contextlib import contextmanager, suppress
from pathlib import Path
from typing import TYPE_CHECKING

from tests.engine_qualification import _python_version
from tests.model.driver import releases, rules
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
from tests.tectrun_fixture import require, run_argv, timeout

if TYPE_CHECKING:
    from collections.abc import Generator


class Arguments(argparse.Namespace):
    """The exclusive block device supplied by the qualification VM."""

    device: Path


def _run(*arguments: str | Path) -> None:
    require(run_argv(arguments, seconds=30))


def _device_state(device: Path) -> Path:
    # Only the disposable qualification device is eligible. mkfs takes a
    # private regular file, so it can never format the supplied device.
    if not re.fullmatch(r"/dev/nbd[0-9]+", str(device)):
        msg = f"An allocated /dev/nbdN block device is required, received {device}."
        raise ValueError(msg)
    node = device.lstat()
    if not stat.S_ISBLK(node.st_mode):
        msg = f"An allocated NBD block device is required, received {device}."
        raise ValueError(msg)
    state = Path("/sys/block") / device.name
    expected = (state / "dev").read_text(encoding="ascii").strip()
    actual = f"{os.major(node.st_rdev)}:{os.minor(node.st_rdev)}"
    if actual != expected:
        msg = f"The qualification device {device} has device number {actual}; sysfs reports {expected}."
        raise ValueError(msg)
    return state


def _attached(state: Path) -> bool:
    return (state / "pid").exists() or (state / "size").read_text(encoding="ascii").strip() != "0"


def _require_unused_device(device: Path) -> None:
    if _attached(_device_state(device)):
        msg = f"The qualification device is already attached: {device}."
        raise ValueError(msg)


def _detach(device: Path) -> None:
    _run("nbd-client", "-d", device)
    # This harness owns the attachment. Disconnect starts kernel teardown,
    # which can outlast the client command after the backing process is killed.
    deadline = time.monotonic() + timeout(10)
    while _attached(_device_state(device)):
        if time.monotonic() >= deadline:
            msg = f"The qualification device did not become idle after disconnect: {device}."
            raise TimeoutError(msg)
        time.sleep(0.02)


def _attach(device: Path, socket: Path, server: subprocess.Popen[bytes]) -> None:
    # A netlink disconnect can return before the kernel releases the previous
    # configuration. Only retry setup on a device that still verifies as idle.
    deadline = time.monotonic() + timeout(3)
    while True:
        _require_unused_device(device)
        result = run_argv(("nbd-client", "-unix", socket, device), seconds=30)
        if (
            result.returncode == 0
            or b"Failed to setup device, check dmesg" not in result.stderr
            or server.poll() is not None
            or time.monotonic() >= deadline
        ):
            require(result)
            return
        detail = result.stderr.decode(errors="replace").strip()
        print(f"NBD setup refused for idle {device}: {detail}", flush=True)
        time.sleep(0.1)


def _wait_for_server(server: subprocess.Popen[bytes], ready: Path, log: Path) -> None:
    # nbdkit writes its PID file after it can accept connections. The Unix
    # socket's pathname can exist before listen() starts accepting clients.
    deadline = time.monotonic() + timeout(10)
    while server.poll() is None and time.monotonic() < deadline:
        try:
            if ready.read_text(encoding="ascii").strip() == str(server.pid):
                return
        except FileNotFoundError:
            pass
        time.sleep(0.02)
    msg = f"nbdkit did not become ready to accept connections.\n{log.read_text(errors='replace')}"
    raise RuntimeError(msg)


@contextmanager
def _mounted(device: Path, image: Path, mount: Path, *, crash: bool) -> Generator[None]:
    _require_unused_device(device)
    sock = image.with_suffix(".sock")
    ready = image.with_suffix(".pid")
    log = image.with_suffix(".log")
    cache = ["--filter=cache"] if crash else []
    mode = ["cache=writeback"] if crash else []
    with (
        log.open("wb") as output,
        subprocess.Popen(
            ["/usr/bin/nbdkit", "-f", "-U", sock, "-P", ready, *cache, "file", image, *mode],
            stdin=subprocess.DEVNULL,
            stdout=output,
            stderr=output,
        ) as server,
    ):
        try:
            _wait_for_server(server, ready, log)
            try:
                _attach(device, sock, server)
            except AssertionError as error:
                with suppress(OSError):
                    error.add_note(log.read_text(errors="replace"))
                raise
            try:
                _run("mount", "-t", "ext4", "-o", "commit=600", device, mount)
                try:
                    yield
                finally:
                    if crash:
                        # Disconnect without allowing dismount to flush
                        # the emulated volatile cache.
                        server.kill()
                        status = server.wait(timeout=timeout(10))
                        _run("umount", "-l", mount)
                        require_equal("storage process exit", status, -signal.SIGKILL)
                    else:
                        _run("umount", mount)
            finally:
                _detach(device)
        finally:
            if server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=timeout(10))
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait(timeout=timeout(10))
            sock.unlink(missing_ok=True)
            ready.unlink(missing_ok=True)


def _rename_noreplace(source: Path, destination: Path) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    at_fdcwd, rename_noreplace = -100, 1
    if libc.renameat2(at_fdcwd, os.fsencode(source), at_fdcwd, os.fsencode(destination), rename_noreplace):
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))


def _directory_sync_control(device: Path, baseline: Path, image: Path, mount: Path) -> None:
    for sync_directories in (False, True):
        _run("cp", "--sparse=always", baseline, image)
        source = mount / "source"
        target = mount / "destination"
        occupied = target / "occupied"
        with _mounted(device, image, mount, crash=True):
            source.mkdir()
            target.mkdir()
            (source / "old").write_bytes(b"old")
            occupied.write_bytes(b"occupied")
            _run("sync", "-f", mount)
            try:
                _rename_noreplace(source / "old", occupied)
            except OSError as error:
                if error.errno != errno.EEXIST:
                    raise
            else:
                msg = "RENAME_NOREPLACE accepted an occupied destination."
                raise AssertionError(msg)
            _rename_noreplace(source / "old", target / "new")
            require_equal("visible rename", (target / "new").read_bytes(), b"old")
            if sync_directories:
                for path in (source, target):
                    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
                    try:
                        os.fsync(descriptor)
                    finally:
                        os.close(descriptor)
        with _mounted(device, image, mount, crash=False):
            visible = target / "new" if sync_directories else source / "old"
            missing = source / "old" if sync_directories else target / "new"
            require_equal(f"directory-sync control, sync={sync_directories}", visible.read_bytes(), b"old")
            require_equal("other name absent", missing.exists(), expected=False)
            require_equal("occupied name unchanged", occupied.read_bytes(), b"occupied")
        image.unlink()
    print("Directory sync control passed. Unsynced rename was lost and synced rename survived.", flush=True)


def main() -> None:
    """Check all independent lifecycle cuts through the real engine and ext4."""
    _python_version()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", type=Path)
    args = parser.parse_args(namespace=Arguments())
    _require_unused_device(args.device)
    model_rules = rules()
    completed = 0
    with tempfile.TemporaryDirectory(prefix="tectrun-nbd-") as directory:
        root = Path(directory)
        baseline = root / "baseline.img"
        image = root / "candidate.img"
        mount = root / "mnt"
        mount.mkdir()
        images = releases(root, fault_engine())
        _run("truncate", "-s", "64M", baseline)
        _run("mkfs.ext4", "-Fq", "-E", "lazy_itable_init=0,lazy_journal_init=0", baseline)
        _directory_sync_control(args.device, baseline, image, mount)
        for case in cases():
            final_row = commit_row(case, model_rules)
            for row in range(1, final_row + 1):
                for phase in ("before", "after"):
                    try:
                        _run("cp", "--sparse=always", baseline, image)
                        with _mounted(args.device, image, mount, crash=True):
                            world = Observation(mount / "state", images, model_rules)
                            initial = initial_state(world, case)
                            _run("sync", "-f", mount)
                            requested = operation(case)
                            abort_at(world, requested, row, phase)
                        # Reattach the same device so persisted file identities
                        # still identify the same filesystem and inodes.
                        with _mounted(args.device, image, mount, crash=False):
                            recover_and_compare(world, case, initial, requested, (row, phase))
                        image.unlink()
                        completed += 1
                    except Exception as error:
                        error.add_note(f"Storage crash case={case['name']}, TECTRUN_FAULT={row}:{phase}")
                        raise
            print(f"{case['name']}: {2 * final_row} cuts passed.", flush=True)
    if not completed:
        msg = "No lifecycle crash cuts ran."
        raise AssertionError(msg)
    print(f"Recovered from {completed} independent storage cuts.", flush=True)


if __name__ == "__main__":
    main()
