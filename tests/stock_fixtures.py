# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Publish local smoke-test fixtures for stock Linux containers."""

import argparse
import shutil
from pathlib import Path

from tests.tectrun_fixture import prepare, workspace


class Arguments(argparse.Namespace):
    """Output settings for smoke-test fixtures."""

    output: Path


def main() -> None:
    """Publish a matching and incompatible archive for each stock Linux host."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    arguments = Arguments()
    parser.parse_args(namespace=arguments)
    with workspace() as fixtures:
        for libc in ("gnu", "musl"):
            release = prepare(fixtures / libc, libc=libc)
            destination = arguments.output / libc
            mirror = destination / "mirror"
            mirror.mkdir(parents=True)
            for artifact in (release.archive, release.engine, release.bundle / "install.sh"):
                shutil.copy2(artifact, mirror)
            shutil.copyfile(release.plan_file, destination / "release.plan")


if __name__ == "__main__":
    main()
