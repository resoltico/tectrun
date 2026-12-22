# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Fetch the CI tools at their pinned upstream bytes."""

import argparse
import hashlib
import json
import platform
import shutil
import ssl
import tarfile
import tempfile
import zipfile
from pathlib import Path
from urllib.request import urlopen
lazy from typing import Any


def fetch_verified_tool(url: str, expected: str, target: Path) -> None:
    """Fetch exact pinned bytes over HTTPS before replacing a target."""
    if not url.startswith("https://"):
        msg = f"non-HTTPS tool download: {url}"
        raise ValueError(msg)
    context = ssl.create_default_context()
    with tempfile.TemporaryDirectory(dir=target.parent, prefix="tectrun-tool-") as directory:
        candidate = Path(directory) / "download"
        with urlopen(url, timeout=60, context=context) as response, candidate.open("xb") as stream:
            if not response.url.startswith("https://"):
                msg = f"non-HTTPS tool download: {url}"
                raise ValueError(msg)
            shutil.copyfileobj(response, stream)
        with candidate.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
                msg = f"tool checksum mismatch: {url}"
                raise ValueError(msg)
        candidate.replace(target)


def _install_windows(
    pins: dict[str, Any], destination: Path, archive: Path, arch: str, engine: str | None
) -> None:
    for name in ("Pester", "PSScriptAnalyzer"):
        version = pins[name]["version"]
        url = f"https://cdn.powershellgallery.com/packages/{name.lower()}.{version}.nupkg"
        fetch_verified_tool(url, pins[name]["sha256"], archive)
        with zipfile.ZipFile(archive) as source:
            source.extractall(destination / "modules" / name / version)
    if engine == "desktop":
        return
    runtimes = pins["powershell"]
    selected = runtimes.values() if engine is None else (runtimes[engine],)
    win_arch = {"aarch64": "arm64", "x86_64": "x64"}[arch]
    for pin in selected:
        version = pin["version"]
        asset = f"PowerShell-{version}-win-{win_arch}.zip"
        url = f"https://github.com/PowerShell/PowerShell/releases/download/v{version}/{asset}"
        fetch_verified_tool(url, pin["checksums"][arch], archive)
        with zipfile.ZipFile(archive) as source:
            source.extractall(destination / "powershell" / version)


def _extract_binary(archive: Path, member_name: str, target: Path) -> None:
    with tarfile.open(archive, "r:*") as source:
        member = source.getmember(member_name)
        if not member.isfile() or (binary := source.extractfile(member)) is None:
            msg = f"Pinned tool member is not a regular file: {member_name}"
            raise ValueError(msg)
        with binary, target.open("xb") as stream:
            shutil.copyfileobj(binary, stream)
    target.chmod(0o755)


def install(
    destination: Path,
    *,
    engine: str | None = None,
    actionlint: bool = False,
    windows_arch: str | None = None,
) -> None:
    """Fetch and install the pinned qualification tools for the current host."""
    pins = json.loads(Path(__file__).with_name("toolchains.json").read_text(encoding="utf-8"))
    kernel = platform.system().lower()
    if engine is not None and (kernel != "windows" or engine not in {"desktop", *pins["powershell"]}):
        msg = f"Unsupported Windows test engine for {kernel}: {engine}"
        raise ValueError(msg)
    if windows_arch is not None and (kernel != "windows" or windows_arch not in {"aarch64", "x86_64"}):
        msg = f"Unsupported Windows tool architecture for {kernel}: {windows_arch}"
        raise ValueError(msg)
    arch = (
        windows_arch
        or {"arm64": "aarch64", "aarch64": "aarch64", "amd64": "x86_64", "x86_64": "x86_64"}[
            platform.machine().lower()
        ]
    )
    with tempfile.TemporaryDirectory() as work:
        archive = Path(work) / "download"
        if kernel == "windows":
            _install_windows(pins, destination, archive, arch, engine)
        else:
            platform_key = f"{kernel}-{arch}"
            version = pins["shellcheck"]["version"]
            folder = f"shellcheck-v{version}"
            asset = f"{folder}.{kernel}.{arch}.tar.xz"
            url = f"https://github.com/koalaman/shellcheck/releases/download/v{version}/{asset}"
            fetch_verified_tool(url, pins["shellcheck"]["checksums"][platform_key], archive)
            _extract_binary(archive, f"{folder}/shellcheck", destination / "shellcheck")
            version = pins["shfmt"]["version"]
            go_arch = {"x86_64": "amd64", "aarch64": "arm64"}[arch]
            asset = f"shfmt_v{version}_{kernel}_{go_arch}"
            url = f"https://github.com/mvdan/sh/releases/download/v{version}/{asset}"
            fetch_verified_tool(url, pins["shfmt"]["checksums"][platform_key], destination / "shfmt")
            (destination / "shfmt").chmod(0o755)
            if actionlint:
                version = pins["actionlint"]["version"]
                asset = f"actionlint_{version}_{kernel}_{go_arch}.tar.gz"
                url = f"https://github.com/rhysd/actionlint/releases/download/v{version}/{asset}"
                fetch_verified_tool(url, pins["actionlint"]["checksums"][platform_key], archive)
                _extract_binary(archive, "actionlint", destination / "actionlint")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("destination", type=Path)
    parser.add_argument(
        "--engine", metavar="LANE", help="select one Windows test lane (desktop, lts, or sts)"
    )
    parser.add_argument(
        "--windows-arch",
        choices=("aarch64", "x86_64"),
        help="select a Windows PowerShell binary architecture",
    )
    parser.add_argument("--actionlint", action="store_true", help="also install the workflow linter")
    args = parser.parse_args()
    args.destination.mkdir()
    install(args.destination, engine=args.engine, actionlint=args.actionlint, windows_arch=args.windows_arch)
