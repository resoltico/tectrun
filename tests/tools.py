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


def _fetch(url: str, expected: str, target: Path) -> None:
    if not url.startswith("https://"):
        msg = f"non-HTTPS tool download: {url}"
        raise ValueError(msg)
    context = ssl.create_default_context()
    with urlopen(url, timeout=60, context=context) as response, target.open("wb") as stream:
        if not response.url.startswith("https://"):
            msg = f"non-HTTPS tool download: {url}"
            raise ValueError(msg)
        shutil.copyfileobj(response, stream)
    with target.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
            msg = f"tool checksum mismatch: {url}"
            raise ValueError(msg)


def _install_windows(pins: dict, destination: Path, archive: Path, arch: str, engine: str | None) -> None:
    for name in ("Pester", "PSScriptAnalyzer"):
        version = pins[name]["version"]
        url = f"https://cdn.powershellgallery.com/packages/{name.lower()}.{version}.nupkg"
        _fetch(url, pins[name]["sha256"], archive)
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
        _fetch(url, pin["checksums"][arch], archive)
        with zipfile.ZipFile(archive) as source:
            source.extractall(destination / "powershell" / version)


def install(destination: Path, *, engine: str | None = None) -> None:
    """Fetch and install the pinned qualification tools for the current host."""
    pins = json.loads(Path(__file__).with_name("toolchains.json").read_text(encoding="utf-8"))
    kernel = platform.system().lower()
    if engine is not None and (kernel != "windows" or engine not in {"desktop", *pins["powershell"]}):
        msg = f"Unsupported Windows test engine for {kernel}: {engine}"
        raise ValueError(msg)
    arch = {"arm64": "aarch64", "aarch64": "aarch64", "amd64": "x86_64", "x86_64": "x86_64"}[
        platform.machine().lower()
    ]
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
            _fetch(url, pins["shellcheck"]["checksums"][platform_key], archive)
            with tarfile.open(archive, "r:xz") as source:
                member = source.getmember(f"{folder}/shellcheck")
                if not member.isfile():
                    msg = "pinned ShellCheck member is not regular"
                    raise ValueError(msg)
                with source.extractfile(member) as binary, (destination / "shellcheck").open("xb") as target:
                    shutil.copyfileobj(binary, target)
            version = pins["shfmt"]["version"]
            go_arch = {"x86_64": "amd64", "aarch64": "arm64"}[arch]
            asset = f"shfmt_v{version}_{kernel}_{go_arch}"
            url = f"https://github.com/mvdan/sh/releases/download/v{version}/{asset}"
            _fetch(url, pins["shfmt"]["checksums"][platform_key], destination / "shfmt")
            for name in ("shellcheck", "shfmt"):
                (destination / name).chmod(0o755)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("destination", type=Path)
    parser.add_argument(
        "--engine", metavar="LANE", help="select one Windows test lane (desktop, lts, or sts)"
    )
    args = parser.parse_args()
    args.destination.mkdir()
    install(args.destination, engine=args.engine)
