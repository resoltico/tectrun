# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Verify crate boundaries, product pins, changelog structure and source policy."""

import argparse
import json
import re
import subprocess
import tomllib
from pathlib import Path

from tests.policy import check_policy

ROOT = Path(__file__).resolve().parents[1]
_LOCAL = {
    "tectrun": {"tectrun-core", "tectrun-publisher", "tectrun-terminal"},
    "tectrun-core": set(),
    "tectrun-engine": {"tectrun-core", "tectrun-lifecycle", "tectrun-terminal"},
    "tectrun-lifecycle": {"tectrun-core", "tectrun-os", "tectrun-plan", "tectrun-record"},
    "tectrun-os": {"tectrun-core", "tectrun-record"},
    "tectrun-plan": {"tectrun-core"},
    "tectrun-publisher": {"tectrun-core", "tectrun-os", "tectrun-plan"},
    "tectrun-record": {"tectrun-core"},
    "tectrun-terminal": {"tectrun-core"},
}
_DEV_ONLY = {"tectrun": {"tectrun-plan"}}
_CORE = {"icu_decimal", "icu_locale_core", "icu_plurals", "unicode-general-category", "unicode-normalization"}
_HEADINGS = ["Action required", "Changes", "Fixed", "Security", "Contributors"]
_BULLET = "- "
_BULLET_LIMIT = 200


def dependency_boundary(metadata: str) -> None:
    """Keep local crate edges directional and the core dependency set deliberate."""
    data = json.loads(metadata)
    if {package["name"] for package in data["packages"]} != set(_LOCAL):
        message = "Cargo workspace members differ from the declared boundary."
        raise ValueError(message)
    for package in data["packages"]:
        name = package["name"]
        dependencies = package["dependencies"]
        runtime = {dep["name"] for dep in dependencies if dep["kind"] is None}
        unexpected = {
            dep["name"]
            for dep in dependencies
            if dep["name"] in _LOCAL
            and dep["name"] not in _LOCAL[name]
            and not (dep["kind"] == "dev" and dep["name"] in _DEV_ONLY.get(name, ()))
        }
        if name == "tectrun-core":
            unexpected |= runtime - _CORE
        if unexpected:
            message = f"{name} has forbidden dependencies {sorted(unexpected)!r}."
            raise ValueError(message)
        if name in {"tectrun", "tectrun-engine"} and runtime != _LOCAL[name]:
            message = f"{name} runtime dependencies must be {sorted(_LOCAL[name])!r}."
            raise ValueError(message)


def pin_consistency(
    *, python_pin: str, pyproject: str, requirements: str, toolchain: str, cargo: str
) -> None:
    """Check tooling settings that must agree with the canonical pins."""
    config = tomllib.loads(pyproject)["tool"]
    minor = ".".join(python_pin.strip().split(".")[:2])
    if config["ty"]["environment"]["python-version"] != minor:
        message = "ty's Python version disagrees with .python-version."
        raise ValueError(message)
    versions = re.findall(r"^ruff==([^ \n]+)", requirements, flags=re.MULTILINE)
    if [f"=={version}" for version in versions] != [config["ruff"]["required-version"]]:
        message = "Ruff's required version disagrees with the hash-pinned requirements."
        raise ValueError(message)
    pinned = tomllib.loads(toolchain)["toolchain"]["channel"]
    if tomllib.loads(cargo)["workspace"]["package"]["rust-version"] != pinned:
        message = "The workspace Rust version disagrees with the toolchain pin."
        raise ValueError(message)


def image_pins(dockerfile: str, python_pin: str, rust_pin: str) -> None:
    """Require immutable base images and match toolchain image tags to their pins."""
    stages: dict[str, str] = {}
    instructions = re.sub(r"(?m)^[ \t]*#.*\n?", "", dockerfile)
    for line in re.sub(r"\\\n[ \t]*", " ", instructions).splitlines():
        if not re.match(r"[ \t]*FROM\s", line, flags=re.IGNORECASE):
            continue
        declaration = re.fullmatch(
            r"[ \t]*FROM\s+(?:--platform=\S+\s+)?(\S+)(?:\s+AS\s+([\w.-]+))?\s*",
            line,
            flags=re.IGNORECASE,
        )
        if declaration is None:
            message = f"Cannot check the Docker base image declaration {line!r}."
            raise ValueError(message)
        base, stage = declaration.groups()
        if (
            base != "scratch"
            and base.lower() not in stages
            and not re.fullmatch(r"[^$]+@sha256:[0-9a-f]{64}", base)
        ):
            message = f"The {stage or base} image must be pinned by digest."
            raise ValueError(message)
        if stage is not None:
            stages[stage.lower()] = base
    expected = {
        "python": f"python:{python_pin.strip()}-alpine@",
        "python-debian": f"python:{python_pin.strip()}-slim-trixie@",
        "rust": f"rust:{rust_pin}-alpine@",
    }
    for stage, version in expected.items():
        if not stages.get(stage, "").startswith(version):
            message = f"The {stage} container disagrees with the toolchain pin."
            raise ValueError(message)


def changelog_format(text: str) -> None:
    """Validate Unreleased while preserving dated, published sections."""
    headers = re.split(r"^## ", text, flags=re.MULTILINE)[1:]
    if not headers or headers[0].partition("\n")[0] != "[Unreleased]":
        message = "The changelog must begin with an Unreleased section."
        raise ValueError(message)
    heading_index = -1
    bullets = 0
    for line in headers[0].splitlines()[1:]:
        if not line:
            continue
        if line.startswith("### "):
            title = line[4:]
            if (
                title not in _HEADINGS
                or _HEADINGS.index(title) <= heading_index
                or (heading_index >= 0 and not bullets)
            ):
                message = f"Unexpected Unreleased heading {title!r}."
                raise ValueError(message)
            heading_index = _HEADINGS.index(title)
            bullets = 0
        elif (
            heading_index >= 0
            and line.startswith(_BULLET)
            and 0 < len(line.removeprefix(_BULLET)) <= _BULLET_LIMIT
        ):
            bullets += 1
        else:
            message = f"Invalid Unreleased line {line!r}."
            raise ValueError(message)
    if heading_index >= 0 and not bullets:
        message = "The final Unreleased heading has no changes."
        raise ValueError(message)


def _read(name: str) -> str:
    return (ROOT / name).read_text(encoding="utf-8")


def main() -> None:
    """Run the repository's static qualification checks."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--all", action="store_true", help="include crate and lint policy checks")
    arguments = parser.parse_args()
    pin_consistency(
        python_pin=_read(".python-version"),
        pyproject=_read("pyproject.toml"),
        requirements=_read("tests/requirements-dev.txt"),
        toolchain=_read("rust-toolchain.toml"),
        cargo=_read("Cargo.toml"),
    )
    channel = tomllib.loads(_read("rust-toolchain.toml"))["toolchain"]["channel"]
    if not isinstance(channel, str):
        message = "Rust toolchain channel must be a version string."
        raise TypeError(message)
    image_pins(_read(".github/qualification/Dockerfile"), _read(".python-version"), channel)
    changelog_format(_read("CHANGELOG.md"))
    if arguments.all:
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--no-deps"],
            cwd=ROOT,
            text=True,
        )
        dependency_boundary(metadata)
        tracked = subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT)
        paths = [ROOT / Path(filename.decode("utf-8")) for filename in tracked.split(b"\0") if filename]
        check_policy(paths, ROOT)


if __name__ == "__main__":
    main()
