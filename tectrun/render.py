# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Render and stage a complete release bundle."""

import codecs
import hashlib
import json
import re
import subprocess
from pathlib import Path
from shutil import which

from .profile import SCHEMA_VERSION, VERSION_PATTERN, Profile, load, release_version, revision

ROOT = Path(__file__).resolve().parents[1]
SOURCES = (".python-version", "VERSION", "tectrun", "posix", "powershell")
ORDERS = {
    "install.sh": (
        "posix",
        (
            "prologue.sh",
            "settings",
            "options.sh",
            "receipt.sh",
            "recovery.sh",
            "download.sh",
            "acquisition.sh",
            "path.sh",
            "activation.sh",
            "entry.sh",
        ),
    ),
    "quick-install.sh": ("posix", ("quick-prologue.sh", "settings", "download.sh", "quick.sh")),
    "install.ps1": (
        "powershell",
        (
            "prologue.ps1",
            "settings",
            "download.ps1",
            "options.ps1",
            "path.ps1",
            "receipt.ps1",
            "recovery.ps1",
            "acquisition.ps1",
            "activation.ps1",
            "entry.ps1",
        ),
    ),
    "quick-install.ps1": ("powershell", ("quick-prologue.ps1", "settings", "download.ps1", "quick.ps1")),
}
SETTINGS_START = "# BEGIN GENERATED SETTINGS"
SETTINGS_END = "# END GENERATED SETTINGS"


def tectrun_version() -> str:
    """Read Tectrun’s own release version."""
    value = (ROOT / "VERSION").read_text(encoding="ascii")
    if not value.endswith("\n") or re.fullmatch(VERSION_PATTERN, value[:-1]) is None:
        msg = "VERSION must contain one stable X.Y.Z version"
        raise ValueError(msg)
    return value[:-1]


def source_revision() -> str:
    """Identify the clean committed renderer and template inputs."""
    executable = which("git")
    if executable is None:
        msg = "Git is required to identify the Tectrun checkout"
        raise FileNotFoundError(msg)

    def git(*args: str) -> str:
        return subprocess.check_output((executable, "-C", str(ROOT), *args), text=True).strip()

    head = revision(git("rev-parse", "HEAD"))
    if git("status", "--porcelain", "--untracked-files=all", "--", *SOURCES):
        msg = "commit Tectrun renderer, version and template inputs before building"
        raise ValueError(msg)
    return head


def sh_literal(value: str) -> str:
    """Emit a single POSIX shell literal expression."""
    if not value.isascii():
        # POSIX printf decodes these UTF-8 bytes without exposing shell syntax.
        octets = "".join(f"\\{byte:03o}" for byte in value.encode("utf-8"))
        return f"$(printf '{octets}')"
    return "'" + value.replace("'", "'\"'\"'") + "'"


def _ps_literal(text: str) -> str:
    parts = re.split("([‘’‚‛])", text)
    if len(parts) == 1:
        return "'" + text.replace("'", "''") + "'"
    return (
        "("
        + " + ".join(
            f"[string][char]0x{ord(part):04x}" if index % 2 else "'" + part.replace("'", "''") + "'"
            for index, part in enumerate(parts)
        )
        + ")"
    )


def _posix_settings(profile: Profile, version: str, *, quick: bool) -> str:
    product, release = profile.product, profile.release
    values = {
        "repo_url": "https://github.com/" + release.repository,
        "env_prefix": product.environment_prefix,
    }
    if quick:
        values["installer_manifest"] = release.installer_manifest
        return "\n".join(f"{key}={sh_literal(value)}" for key, value in values.items())
    values.update(
        product_id=product.id,
        product_name=product.name,
        command_name=product.command,
        checksum_name=release.checksum_manifest,
        release_version=version,
    )
    lines = [f"{key}={sh_literal(value)}" for key, value in values.items()]
    lines.extend(
        ["asset='' archive_root='' archive_exe='' legal_files=''", "select_target() {", '    case "$1" in']
    )
    for target in profile.targets:
        if target.os == "windows":
            continue
        lines.append(f"        {target.os}:{target.arch})")
        for key, value in (
            ("asset", target.asset),
            ("archive_root", target.archive_root),
            ("archive_exe", target.executable),
            ("legal_files", " ".join(target.legal_files)),
        ):
            lines.append(f"            {key}={sh_literal(value)}")
        lines.append("            ;;")
    return "\n".join([*lines, "        *) return 1 ;;", "    esac", "}"])


def _powershell_settings(profile: Profile, version: str, *, quick: bool) -> str:
    product, release = profile.product, profile.release
    values = {
        "Repository": "https://github.com/" + release.repository,
        "Environment": product.environment_prefix,
    }
    if quick:
        values["InstallerManifest"] = release.installer_manifest
    else:
        values.update(
            Id=product.id,
            Name=product.name,
            Command=product.command,
            WindowsFolder=product.windows_folder,
            Checksums=release.checksum_manifest,
            ReleaseVersion=version,
        )
    lines = ["$Product = @{"]
    lines.extend(f"    {key} = {_ps_literal(value)}" for key, value in values.items())
    if not quick:
        lines.append("    Targets = @{")
        for target in profile.targets:
            if target.os != "windows":
                continue
            legal = ", ".join(map(_ps_literal, target.legal_files))
            lines.extend(
                [
                    f"        {target.arch} = @{{",
                    f"            Asset = {_ps_literal(target.asset)}",
                    f"            ArchiveRoot = {_ps_literal(target.archive_root)}",
                    f"            Executable = {_ps_literal(target.executable)}",
                    f"            LegalFiles = @({legal})",
                    "        }",
                ]
            )
        lines.append("    }")
    return "\n".join([*lines, "}"])


def script(name: str, product: Profile, version: str, product_revision: str, tectrun_revision: str) -> bytes:
    """Assemble one artifact and validate its authored fragment boundaries."""
    directory, order = ORDERS[name]
    if order.count("settings") != 1 or len(order) != len(set(order)):
        msg = f"invalid fragment order for {name}"
        raise ValueError(msg)
    windows = directory == "powershell"
    expected_prologue = ("quick-" if name.startswith("quick-") else "") + (
        "prologue.ps1" if windows else "prologue.sh"
    )
    expected_entry = name.replace("quick-install", "quick").replace("install", "entry")
    if order[0] != expected_prologue or order[1] != "settings" or order[-1] != expected_entry:
        msg = f"invalid prologue, settings or entry position for {name}"
        raise ValueError(msg)
    parts = []
    settings = _powershell_settings if windows else _posix_settings
    for fragment in order:
        if fragment == "settings":
            identity = (
                f"# Tectrun {tectrun_version()} ({tectrun_revision})\n"
                f"# Profile build v{version} ({product_revision})\n"
            )
            parts.append(
                identity
                + SETTINGS_START
                + "\n"
                + settings(product, version, quick=name.startswith("quick-"))
                + "\n"
                + SETTINGS_END
            )
        else:
            raw = (ROOT / directory / fragment).read_bytes()
            if b"\r" in raw or raw.startswith(codecs.BOM_UTF8) or not raw.endswith(b"\n"):
                msg = f"fragment must be UTF-8 LF with final newline: {fragment}"
                raise ValueError(msg)
            part = raw.decode("utf-8")
            lines = part.splitlines()
            if not windows:
                shebangs = [line for line in lines if line.startswith("#!")]
                expected = ["#!/bin/sh"] if fragment == expected_prologue else []
                if shebangs != expected or (expected and lines[0] != expected[0]):
                    msg = f"invalid POSIX prologue in {fragment}"
                    raise ValueError(msg)
            if SETTINGS_START in lines or SETTINGS_END in lines:
                msg = f"unexpected generated settings boundary in {fragment}"
                raise ValueError(msg)
            parts.append(part.rstrip("\n"))
    if name.startswith("quick-"):
        opening, closing = ("& {", "}") if windows else ("(", ")")
        parts = [parts[0], opening, *parts[1:], closing]
    body = "\n\n".join(parts) + "\n"
    return (codecs.BOM_UTF8 if windows else b"") + body.encode("utf-8")


def bundle(profile: Path, tag: str, product_revision: str, tectrun_revision: str) -> dict[str, bytes]:
    """Render the four scripts and their provenance and digest manifest."""
    version = release_version(tag)
    revision(product_revision)
    revision(tectrun_revision)
    product, raw = load(profile, version)
    files = {name: script(name, product, version, product_revision, tectrun_revision) for name in ORDERS}
    metadata = {
        "format": "tectrun-bundle-1",
        "profile_schema_version": SCHEMA_VERSION,
        "product_id": product.product.id,
        "product_tag": tag,
        "product_source_revision": product_revision,
        "tectrun_version": tectrun_version(),
        "tectrun_source_revision": tectrun_revision,
        "profile_sha256": hashlib.sha256(raw).hexdigest(),
        "artifacts": {name: hashlib.sha256(body).hexdigest() for name, body in files.items()},
    }
    files["bundle.json"] = (json.dumps(metadata, indent=2, sort_keys=True) + "\n").encode("utf-8")
    return files


def verify(output: Path, files: dict[str, bytes]) -> None:
    """Verify exact artifact names and bytes without writing to the destination."""
    disk = {path.name for path in output.iterdir()}
    if disk != files.keys():
        msg = "bundle inventory differs from the reviewed inputs"
        raise ValueError(msg)
    for name, expected in files.items():
        path = output / name
        if not path.is_file() or path.is_symlink() or path.read_bytes() != expected:
            msg = f"bundle differs from the reviewed inputs: {name}"
            raise ValueError(msg)
