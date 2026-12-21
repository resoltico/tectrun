# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Observe the filesystem state of isolated product fixtures."""

import stat
from pathlib import Path

# NTFS can expose its internal directory bit in addition to the Win32
# directory attribute. The observer already records the directory type.
NTFS_DIRECTORY_INDEX = 0x10000000

type ProductSnapshot = dict[Path, tuple[int, int, bytes | Path | None]]


def seed_product_roots(home: Path) -> tuple[Path, Path]:
    """Create separate configuration and data roots in the disposable account."""
    config = home / "sample-config"
    data = home / "sample-data"
    config.mkdir(mode=0o700)
    data.mkdir(mode=0o700)
    record = data / "record.txt"
    record.write_bytes(b"synthetic app data\n")
    record.chmod(0o600)
    return config, data


def observe_product_paths(*roots: Path) -> ProductSnapshot:
    """Record present paths, types, permissions or attributes and regular file bytes."""
    snapshot: ProductSnapshot = {}
    pending = list(roots)
    while pending:
        path = pending.pop()
        try:
            metadata = path.lstat()
        except FileNotFoundError:
            continue
        mode = metadata.st_mode
        attributes = getattr(metadata, "st_file_attributes", 0)
        content = None
        if stat.S_ISLNK(mode):
            content = path.readlink()
        elif not attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            if stat.S_ISDIR(mode):
                if attributes & stat.FILE_ATTRIBUTE_DIRECTORY:
                    attributes &= ~NTFS_DIRECTORY_INDEX
                pending.extend(path.iterdir())
            elif stat.S_ISREG(mode):
                content = path.read_bytes()
        snapshot[path] = mode, attributes, content
    return snapshot
