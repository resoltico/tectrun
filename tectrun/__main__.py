# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Command-line entry point for the standalone builder."""

import argparse
import subprocess
import sys
from pathlib import Path

from .publish import publish
from .render import bundle, source_revision, tectrun_version, verify


def _build_or_verify(args: argparse.Namespace) -> None:
    checkout = source_revision()
    files = bundle(args.profile, args.tag, args.product_revision, checkout)
    if source_revision() != checkout:
        msg = "the Tectrun checkout changed during rendering"
        raise ValueError(msg)
    (publish if args.action == "build" else verify)(args.output, files)


def main() -> int:
    """Parse and dispatch one builder command."""
    parser = argparse.ArgumentParser(prog="tectrun")
    parser.add_argument("--version", action="store_true", help="print the Tectrun version")
    commands = parser.add_subparsers(dest="action")
    for name in ("build", "verify"):
        command = commands.add_parser(name)
        command.add_argument("--profile", default=Path("tectrun.toml"), type=Path)
        command.add_argument("--tag", required=True, help="stable product release tag")
        command.add_argument("--product-revision", required=True, help="full product Git revision")
        command.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    try:
        if args.version:
            if args.action:
                parser.error("--version is a standalone option")
            print(tectrun_version())
        elif args.action:
            _build_or_verify(args)
        else:
            parser.error("choose build or verify")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"tectrun: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
