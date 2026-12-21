# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Machine contracts shared by the generator and standalone installers."""

VERSION_PATTERN = r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}"
TAG_PATTERN = "v" + VERSION_PATTERN

MANIFEST_DIGEST_LENGTH = 64
LATEST_REPLY_LIMIT = 4096
LATEST_SENTINEL = "#TECTRUN-END"
VERSION_PROBE_SECONDS = 20
VERSION_DIAGNOSTIC_LIMIT = 4096
