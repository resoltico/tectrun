# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Tectrun build tooling for the pinned CPython release."""

import sys
from pathlib import Path

_ROOT = Path(__file__).resolve().parents[1]
_PIN = (_ROOT / ".python-version").read_text(encoding="ascii").strip()
_RUNNING = ".".join(map(str, sys.version_info[:3]))

if sys.implementation.name != "cpython" or sys.version_info.releaselevel != "final" or _RUNNING != _PIN:
    sys.exit(
        f"Tectrun requires CPython {_PIN} to build and verify bundles (running {sys.version.split()[0]})."
    )
