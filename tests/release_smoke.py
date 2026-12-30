# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exercise the published publisher's online engine acquisition and a real launcher."""

import argparse
import os
import shutil
from pathlib import Path
from unittest.mock import patch

from tests.release_build import TARGETS, asset_name
from tests.release_qualification import stable_version
from tests.tectrun_fixture import host_platform, prepare, require, run_argv, workspace


def _launcher(system: str, bundle: Path) -> list[str | Path]:
    if system != "windows":
        return ["/bin/sh", bundle / "install.sh"]
    shell = shutil.which("pwsh")
    if shell is None:
        msg = "The native Windows release smoke requires PowerShell."
        raise FileNotFoundError(msg)
    return [shell, "-NoProfile", "-NonInteractive", "-File", bundle / "install.ps1"]


def smoke(version: str, assets: Path, *, local: bool = False, expected_target: str | None = None) -> None:
    """Install a synthetic product with verified binaries and the selected engine source."""
    version = stable_version(version)
    system, arch = host_platform()
    target = next(item for item in TARGETS if (item["system"], item["arch"]) == (system, arch))
    if expected_target is not None and target["triple"] != expected_target:
        msg = f"The native runner is {target['triple']}, expected {expected_target}."
        raise ValueError(msg)
    with workspace() as root:
        tools = root / "tools"
        tools.mkdir()
        for kind, name in (("engine", "tectrun-engine"), ("builder", "tectrun")):
            path = tools / (name + (".exe" if system == "windows" else ""))
            shutil.copyfile(assets / asset_name(kind, version, target), path)
            path.chmod(0o755)
        fixture = root / "fixture"
        standins = {
            (item["system"], item["arch"]): assets / asset_name("engine", version, item) for item in TARGETS
        }
        with patch.dict(os.environ, {"TECTRUN_TEST_BIN_DIR": str(tools)}):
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
        publisher = tools / ("tectrun.exe" if system == "windows" else "tectrun")
        require(run_argv([publisher, "build", *args]))
        require(run_argv([publisher, "verify", *args]))
        shutil.copyfile(release.archive, online / release.asset)
        home = root / "user"
        install = root / "installed"
        env = release.environment(home, **{f"{release.prefix}_DOWNLOAD_BASE": str(online)})
        require(run_argv([*_launcher(system, online), "--install-dir", install, "--no-modify-path"], env=env))
        result = run_argv([install / release.exe, "--version"], env=env, input_bytes=b"")
        require(result)
        expected = f"{release.command} {release.version}\n".encode("ascii")
        if result.stdout.replace(b"\r\n", b"\n") != expected:
            msg = f"The installed executable reported {result.stdout!r}; expected {expected!r}."
            raise AssertionError(msg)
        data_file = home / "application data"
        data_file.write_bytes(b"fixture application data")
        shutil.rmtree(online)
        shutil.rmtree(release.archives)
        status = release.run(install, home, "status", installed=True)
        require(status)
        if f"\u2068v{release.version}\u2069 is verified".encode() not in status.stdout:
            msg = f"Status did not report the expected verified product: {status.stdout!r}."
            raise AssertionError(msg)
        require(release.run(install, home, "--uninstall", "--no-modify-path", installed=True))
        if (install / release.exe).exists() or data_file.read_bytes() != b"fixture application data":
            msg = "Offline removal did not remove the executable or preserve application data."
            raise AssertionError(msg)


def main() -> None:
    """Run the candidate or public bootstrap check."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("assets", type=Path)
    parser.add_argument(
        "--local", action="store_true", help="Use the candidate engine assets before publication."
    )
    parser.add_argument("--target", help="Require this native Rust target on the current runner.")
    args = parser.parse_args()
    smoke(args.version, args.assets, local=args.local, expected_target=args.target)


if __name__ == "__main__":
    main()
