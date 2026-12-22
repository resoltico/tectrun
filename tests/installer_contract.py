# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Independent input cases for the two native installer adapters."""

import codecs


def manifest_cases(name: str, digest: str) -> tuple[tuple[str, bytes, bool], ...]:
    """Exercise exact matching and the same byte grammar on each platform."""
    line = f"{digest}  {name}".encode("ascii")
    return (
        ("LF", line + b"\n", True),
        ("CRLF", line + b"\r\n", True),
        ("no terminator", line, True),
        ("binary marker and uppercase", f"{digest.upper()} *{name}\r\n".encode("ascii"), True),
        ("other basename", b"unrelated\n" + line + b"\n", True),
        ("wrong basename suffix", line + b".other\n", False),
        ("duplicate", line + b"\n" + line + b"\n", False),
        ("invalid matching entry", line + b"\n" + b"x  " + name.encode("ascii") + b"\n", False),
        ("UTF-8 BOM", codecs.BOM_UTF8 + line + b"\n", False),
        ("UTF-16LE BOM", codecs.BOM_UTF16_LE + (line + b"\r\n").decode("ascii").encode("utf-16-le"), False),
        ("lone interior CR", b"unrelated\rcomment\n" + line + b"\n", False),
        ("lone final CR", line + b"\r", False),
        ("NUL", b"comment\x00\n" + line + b"\n", False),
    )


def version_cases(version: str) -> tuple[tuple[str, bytes, bool, bool], ...]:
    """State the exact expected acceptance for POSIX and Windows."""
    line = f"sample {version}".encode("ascii")
    return (
        ("LF", line + b"\n", True, True),
        ("CRLF", line + b"\r\n", False, True),
        ("BOM", codecs.BOM_UTF8 + line + b"\n", False, False),
        ("UTF-16", (line + b"\n").decode("ascii").encode("utf-16"), False, False),
        ("lone CR", line + b"\r", False, False),
        ("NUL", line + b"\x00\n", False, False),
        ("trailing bytes", line + b"\nmore\n", False, False),
    )


# Independent observable states for native cleanup and recovery cases.
# Each value gives the expected success status and the final installation state.
OPERATION_OUTCOMES = {
    "completed install": (True, "active"),
    "completed uninstall": (True, "removed"),
    "install cleanup failed": (False, "active"),
    "uninstall cleanup failed": (False, "removed"),
    "refused or restored": (False, "previous"),
    "activation unconfirmed": (False, "unknown"),
}


# Symbols are mapped to native syntax by each harness. A missing action means install.
ADMISSION_CASES = (
    ("default install", (), {"DOWNLOAD_BASE": "local"}, True),
    ("install with matching environment version", (), {"DOWNLOAD_BASE": "local", "VERSION": "1.2.3"}, True),
    ("stale environment version", (), {"DOWNLOAD_BASE": "local", "VERSION": "1.2.4"}, False),
    (
        "explicit version overrides stale environment",
        ("version",),
        {"DOWNLOAD_BASE": "local", "VERSION": "1.2.4"},
        True,
    ),
    (
        "explicit removal ignores stale version",
        ("uninstall",),
        {"DOWNLOAD_BASE": "local", "VERSION": "1.2.4"},
        True,
    ),
    ("ambient removal", (), {"UNINSTALL": "1", "VERSION": "1.2.4"}, False),
    ("ambient removal with explicit removal", ("uninstall",), {"UNINSTALL": "1"}, False),
    ("explicit version during removal", ("uninstall", "version"), {}, False),
    ("public without version during removal", ("uninstall", "public"), {}, False),
    ("explicit replacement during removal", ("uninstall", "replace"), {}, False),
    ("public with version", ("public", "version"), {}, True),
    ("public version from environment", ("public",), {"VERSION": "1.2.3"}, False),
    ("public mirror", ("public", "version"), {"DOWNLOAD_BASE": "local"}, False),
    ("public removal", ("public", "uninstall", "version"), {}, False),
)
