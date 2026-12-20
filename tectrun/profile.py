# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Validate the public TOML profile and resolve release-specific names."""

import re
import tomllib
import unicodedata
from dataclasses import dataclass
lazy from pathlib import Path

VERSION_PATTERN = r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}"
TAG_PATTERN = "v" + VERSION_PATTERN
SCHEMA_VERSION = 1
MAX_PROFILE_BYTES = 65536
MAX_NAME_LENGTH = 120
MAX_TEMPLATE_LENGTH = 160
MAX_LEGAL_FILES = 16
PLATFORMS = frozenset(
    (system, arch) for system in ("macos", "linux", "windows") for arch in ("x86_64", "aarch64")
)
DOS_DEVICE = re.compile(r"(?:CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³])", re.IGNORECASE)


@dataclass(frozen=True)
class Target:
    """A resolved executable archive for one platform."""

    os: str
    arch: str
    asset: str
    archive_root: str
    executable: str
    legal_files: tuple[str, ...]


@dataclass(frozen=True)
class Product:
    """Product identity and install names shared by all targets."""

    id: str
    name: str
    command: str
    environment_prefix: str
    windows_folder: str


@dataclass(frozen=True)
class Release:
    """Public release repository and checksum filenames."""

    repository: str
    checksum_manifest: str
    installer_manifest: str


@dataclass(frozen=True)
class Profile:
    """Validated inputs for rendering the complete release bundle."""

    product: Product
    release: Release
    targets: tuple[Target, ...]


def release_version(tag: str) -> str:
    """Validate a stable GitHub tag and return its version without the prefix."""
    if re.fullmatch(TAG_PATTERN, tag) is None:
        msg = "release tag must be a stable vX.Y.Z tag (up to nine digits per component)"
        raise ValueError(msg)
    return tag[1:]


def revision(value: str) -> str:
    """Validate a full lowercase Git object ID."""
    if re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", value) is None:
        msg = "source revision must be a full lowercase Git object ID"
        raise ValueError(msg)
    return value


def _fields(
    table: object,
    required: tuple[str, ...],
    optional: tuple[str, ...],
    location: str,
) -> dict[str, object]:
    if type(table) is not dict:
        msg = f"{location} must be a table"
        raise ValueError(msg)
    missing, unknown = set(required) - table.keys(), table.keys() - {*required, *optional}
    if missing or unknown:
        msg = f"{location}: missing {sorted(missing)}, unknown {sorted(unknown)}"
        raise ValueError(msg)
    return table


def _token(value: object, pattern: str, field: str) -> str:
    if type(value) is not str or re.fullmatch(pattern, value) is None:
        msg = f"{field} has an invalid value"
        raise ValueError(msg)
    return value


def _display(value: object, field: str) -> str:
    if (
        type(value) is not str
        or not 1 <= len(value) <= MAX_NAME_LENGTH
        or value != value.strip()
        or any(unicodedata.category(char).startswith("C") or char in "\u2028\u2029" for char in value)
    ):
        msg = f"{field} must be bounded display text without control characters"
        raise ValueError(msg)
    return unicodedata.normalize("NFC", value)


def _windows_component(value: str, field: str) -> str:
    if value.endswith((".", " ")) or DOS_DEVICE.fullmatch(value.split(".", maxsplit=1)[0].rstrip()):
        msg = f"{field} is reserved on Windows"
        raise ValueError(msg)
    return value


def _basename(value: object, field: str) -> str:
    return _windows_component(_token(value, r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,119}", field), field)


def _expanded(value: object, version: str, field: str) -> str:
    if type(value) is not str or len(value) > MAX_TEMPLATE_LENGTH:
        msg = f"{field} must be a bounded string"
        raise ValueError(msg)
    return _basename(value.replace("{version}", version), field)


def _product(raw: object, *, windows: bool) -> Product:
    product = _fields(raw, ("id", "name", "command", "environment_prefix"), ("windows_folder",), "product")
    identity = _token(product["id"], r"[a-z][a-z0-9-]{0,47}", "product.id")
    name = _display(product["name"], "product.name")
    command = _windows_component(
        _token(product["command"], r"[A-Za-z][A-Za-z0-9_-]{0,47}", "product.command"),
        "product.command",
    )
    prefix = _token(product["environment_prefix"], r"[A-Z][A-Z0-9_]{0,39}", "product.environment_prefix")
    folder = ""
    if windows:
        folder = _windows_component(
            _display(product.get("windows_folder"), "product.windows_folder"),
            "product.windows_folder",
        )
        if any(char in folder for char in '<>:"/\\|?*;%'):
            msg = "product.windows_folder must be a safe Windows directory component"
            raise ValueError(msg)
    elif "windows_folder" in product:
        msg = "product.windows_folder requires a Windows target"
        raise ValueError(msg)
    return Product(identity, name, command, prefix, folder)


def _release(raw: object) -> Release:
    release = _fields(raw, ("repository", "checksum_manifest"), ("installer_manifest",), "release")
    repository = _token(
        release["repository"],
        r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?/[A-Za-z0-9_][A-Za-z0-9_.-]{0,99}",
        "release.repository",
    )
    if "--" in repository.split("/")[0] or repository.lower().endswith((".git", ".")):
        msg = "release.repository must name a GitHub owner and repository"
        raise ValueError(msg)
    checksums = _basename(release["checksum_manifest"], "release.checksum_manifest")
    installers = _basename(release.get("installer_manifest", checksums), "release.installer_manifest")
    return Release(repository, checksums, installers)


def _target(raw: object, version: str) -> Target:
    row = _fields(raw, ("os", "arch", "asset", "executable"), ("archive_root", "legal_files"), "target")
    system, arch = row["os"], row["arch"]
    if type(system) is not str or type(arch) is not str or (system, arch) not in PLATFORMS:
        msg = f"unsupported target OS and architecture: {system!r}, {arch!r}"
        raise ValueError(msg)
    asset = _expanded(row["asset"], version, "target.asset")
    suffix = ".zip" if system == "windows" else ".tar.gz"
    if not asset.endswith(suffix):
        msg = f"target asset must be a {suffix} basename: {asset}"
        raise ValueError(msg)
    root = _expanded(row["archive_root"], version, "target.archive_root") if "archive_root" in row else ""
    exe = _basename(row["executable"], "target.executable")
    if system == "windows" and not exe.lower().endswith(".exe"):
        msg = "Windows target.executable must end in .exe"
        raise ValueError(msg)
    legal = row.get("legal_files", [])
    if type(legal) is not list or len(legal) > MAX_LEGAL_FILES:
        msg = f"target.legal_files must contain at most {MAX_LEGAL_FILES} basenames"
        raise ValueError(msg)
    members = tuple(_basename(item, "target.legal_files") for item in legal)
    if len({item.lower() for item in (exe, *members)}) != 1 + len(members):
        msg = "target executable and legal members must have distinct names"
        raise ValueError(msg)
    return Target(system, arch, asset, root, exe, members)


def _targets(raw: object, version: str, release: Release) -> tuple[Target, ...]:
    if type(raw) is not list or not 1 <= len(raw) <= len(PLATFORMS):
        msg = f"targets must contain 1 to {len(PLATFORMS)} tables"
        raise ValueError(msg)
    reserved = {"install.sh", "install.ps1", "quick-install.sh", "quick-install.ps1", "bundle.json"}
    manifests = {release.checksum_manifest, release.installer_manifest}
    lower_manifests = {name.lower() for name in manifests}
    if reserved & lower_manifests or len(manifests) != len(lower_manifests):
        msg = "release manifest names conflict"
        raise ValueError(msg)
    reserved.update(lower_manifests)

    targets = tuple(_target(row, version) for row in raw)
    seen = set()
    for target in targets:
        key = (target.os, target.arch)
        if key in seen:
            msg = f"duplicate target {target.os}/{target.arch}"
            raise ValueError(msg)
        seen.add(key)
        if target.asset.lower() in reserved:
            msg = f"target asset must be unique: {target.asset}"
            raise ValueError(msg)
        reserved.add(target.asset.lower())
    return targets


def load(path: Path, version: str) -> tuple[Profile, bytes]:
    """Parse bounded TOML 1.1 bytes and validate the product profile."""
    with path.open("rb") as stream:
        raw = stream.read(MAX_PROFILE_BYTES + 1)
    if len(raw) > MAX_PROFILE_BYTES:
        msg = f"profile exceeds {MAX_PROFILE_BYTES} bytes"
        raise ValueError(msg)
    try:
        table = tomllib.loads(raw.decode("utf-8"))
    except RecursionError as error:
        msg = "profile is nested too deeply"
        raise ValueError(msg) from error
    data = _fields(table, ("schema_version", "product", "release", "targets"), (), "profile")
    if type(data["schema_version"]) is not int or data["schema_version"] != SCHEMA_VERSION:
        msg = f"schema_version must equal the integer {SCHEMA_VERSION}"
        raise ValueError(msg)
    release = _release(data["release"])
    targets = _targets(data["targets"], version, release)
    product = _product(data["product"], windows=any(target.os == "windows" for target in targets))
    return Profile(product, release, targets), raw
