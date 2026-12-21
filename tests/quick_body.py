# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Extract the complete POSIX Quick Install body for ShellCheck."""

import argparse
import sys
from pathlib import Path


def extract_body(script: bytes) -> bytes:
    """Require one opening line, one final delimiter and a nonempty body."""
    lines = script.splitlines(keepends=True)
    opening = b"fi <<'TECTRUN_QUICK_INSTALL'\n"
    closing = b"TECTRUN_QUICK_INSTALL\n"
    if lines.count(opening) != 1 or lines.count(closing) != 1 or lines[-1] != closing:
        message = "Expected exactly one complete POSIX Quick Install body."
        raise ValueError(message)
    body = b"".join(lines[lines.index(opening) + 1 : -1])
    if not body.strip():
        message = "The POSIX Quick Install body is empty."
        raise ValueError(message)
    return body


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", type=Path)
    try:
        sys.stdout.buffer.write(extract_body(parser.parse_args().artifact.read_bytes()))
    except (OSError, ValueError) as error:
        sys.exit(str(error))
