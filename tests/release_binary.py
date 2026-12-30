# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Check the executable machine independently of build artifact names."""

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

_HEADER_SIZE = 64
_ELF_MACHINE = {"aarch64": 183, "x86_64": 62}
_MACH_MACHINE = {"aarch64": 0x0100000C, "x86_64": 0x01000007}
_PE_MACHINE = {"aarch64": 0xAA64, "x86_64": 0x8664}


def verify(path: Path, system: str, arch: str) -> None:
    """Reject a wrong or unrecognized machine identifier in a native asset."""
    with path.open("rb") as file:
        header = file.read(_HEADER_SIZE)
        valid = False
        if system == "linux" and header.startswith(b"\x7fELF\x02\x01"):
            valid = int.from_bytes(header[18:20], "little") == _ELF_MACHINE[arch]
        if system == "macos" and header.startswith(b"\xcf\xfa\xed\xfe"):
            valid = int.from_bytes(header[4:8], "little") == _MACH_MACHINE[arch]
        if system == "windows" and header.startswith(b"MZ") and len(header) == _HEADER_SIZE:
            file.seek(int.from_bytes(header[60:64], "little"))
            pe = file.read(6)
            valid = pe.startswith(b"PE\x00\x00") and int.from_bytes(pe[4:6], "little") == _PE_MACHINE[arch]
    if not valid:
        msg = f"The candidate binary has the wrong machine for {system}/{arch}: {path.name}."
        raise ValueError(msg)
