# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Machine contracts shared by the generator and standalone installers."""

import re

VERSION_PATTERN = r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}"
TAG_PATTERN = "v" + VERSION_PATTERN

# Windows recognizes these device stems before an optional extension.
WINDOWS_DEVICE_PATTERN = r"(?:CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³]) *(?:\.[^\r\n]*)?"


def is_windows_device(component: str) -> bool:
    """Identify a reserved DOS device name in a Windows path component."""
    return re.fullmatch(WINDOWS_DEVICE_PATTERN, component, re.IGNORECASE | re.ASCII) is not None


MANIFEST_DIGEST_LENGTH = 64
LATEST_REPLY_LIMIT = 4096
LATEST_SENTINEL = "#TECTRUN-END"
VERSION_PROBE_SECONDS = 20
VERSION_DIAGNOSTIC_LIMIT = 4096
