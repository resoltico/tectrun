# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Publish a complete directory without replacing an independent writer's output."""

import ctypes
import errno
import os
import sys
import tempfile
from pathlib import Path


def rename_exclusive(stage: Path, output: Path) -> None:
    """Rename a sibling directory atomically and fail if its destination exists."""
    if sys.platform == "win32":
        stage.rename(output)
        return
    if sys.platform == "darwin":
        symbol, flags = "renameatx_np", 0x04  # RENAME_EXCL
    elif sys.platform == "linux":
        symbol, flags = "renameat2", 0x01  # RENAME_NOREPLACE
    else:
        message = f"Atomic no-replace directory publication is unavailable on {sys.platform}."
        raise OSError(message)

    libc = ctypes.CDLL(None, use_errno=True)
    try:
        rename = getattr(libc, symbol)
    except AttributeError as error:
        message = f"Atomic no-replace directory publication requires {symbol}."
        raise OSError(message) from error
    rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    rename.restype = ctypes.c_int
    directory = os.open(output.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        if rename(directory, os.fsencode(stage.name), directory, os.fsencode(output.name), flags) != 0:
            code = ctypes.get_errno()
            detail = os.strerror(code)
            if sys.platform == "linux" and code in (errno.EINVAL, errno.EOPNOTSUPP, errno.ENOSYS):
                detail = (
                    "Atomic no-replace directory publication (renameat2 with RENAME_NOREPLACE) "
                    f"was rejected: {detail}. Try an output directory on a native Linux filesystem "
                    "such as ext4"
                )
            raise OSError(code, detail, str(output))
    finally:
        os.close(directory)


def publish(output: Path, files: dict[str, bytes]) -> None:
    """Stage private files and expose them together under a previously unused name."""
    output = output.absolute()
    if os.path.lexists(output):
        message = f"Output already exists: {output}"
        raise FileExistsError(message)
    # A same-path rename can succeed without publishing anything. Keep the
    # temporary name outside the requested basename's staging namespace.
    prefix = ".stage-" if output.name.casefold().startswith(".tectrun-") else ".tectrun-"
    with tempfile.TemporaryDirectory(prefix=prefix, dir=output.parent) as stage_dir:
        stage = Path(stage_dir)
        for name, body in files.items():
            (stage / name).write_bytes(body)
        rename_exclusive(stage, output)
