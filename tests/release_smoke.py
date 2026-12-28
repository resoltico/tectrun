# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exercise the published publisher's online engine acquisition and a real launcher."""

import argparse
import os
import shutil
from pathlib import Path

from tests.release_build import TARGETS, asset_name
from tests.release_qualification import stable_version
from tests.tectrun_fixture import host_platform, prepare, require, run_argv, workspace


def smoke(version: str, assets: Path, *, local: bool = False) -> None:
    """Install a synthetic product with verified binaries and the selected engine source."""
    version = stable_version(version)
    system, arch = host_platform()
    target = next(item for item in TARGETS if (item["system"], item["arch"]) == (system, arch))
    with workspace() as root:
        tools = root / "tools"
        tools.mkdir()
        for kind, name in (("engine", "tectrun-engine"), ("builder", "tectrun")):
            path = tools / name
            shutil.copyfile(assets / asset_name(kind, version, target), path)
            path.chmod(0o755)
        os.environ["TECTRUN_TEST_BIN_DIR"] = str(tools)
        fixture = root / "fixture"
        standins = {
            (item["system"], item["arch"]): assets / asset_name("engine", version, item) for item in TARGETS
        }
        release = prepare(fixture, standins=standins)
        online = root / "online-bundle"
        args = [
            "--profile",
            fixture / "tectrun.toml",
            "--tag",
            f"v{release.version}",
            "--product-revision",
            "aa" * 20,
            "--archives",
            release.archives,
            "--output",
            online,
        ]
        if local:
            args.extend(["--engines", assets])
        # The public smoke consumes the newly published engines by exact tag.
        require(run_argv([tools / "tectrun", "build", *args]))
        require(run_argv([tools / "tectrun", "verify", *args]))
        shutil.copyfile(release.archive, online / release.asset)
        home = root / "user"
        install = root / "installed"
        env = release.environment(home, **{f"{release.prefix}_DOWNLOAD_BASE": str(online)})
        require(
            run_argv(
                ["/bin/sh", online / "install.sh", "--install-dir", install, "--no-modify-path"], env=env
            )
        )
        result = run_argv([install / release.exe, "--version"], env=env)
        require(result)
        expected = f"{release.command} {release.version}\n".encode("ascii")
        if result.stdout != expected:
            msg = f"The installed executable reported {result.stdout!r}; expected {expected!r}."
            raise AssertionError(msg)
        require(release.run(install, home, "--uninstall", "--no-modify-path", installed=True))


def main() -> None:
    """Run the candidate or public bootstrap check."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("assets", type=Path)
    parser.add_argument(
        "--local", action="store_true", help="Use the candidate engine assets before publication."
    )
    args = parser.parse_args()
    smoke(args.version, args.assets, local=args.local)


if __name__ == "__main__":
    main()
