# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Bind the tagged release version and notes to the checked-out source."""

import argparse
import os
import re
import shutil
import subprocess
from datetime import date
from pathlib import Path
lazy from collections.abc import Iterator

_COMPONENT = r"(?:0|[1-9][0-9]{0,8})"
_VERSION = re.compile(rf"{_COMPONENT}\.{_COMPONENT}\.{_COMPONENT}")
_FENCE = re.compile(r" {0,3}(`{3,}|~{3,})(.*)")
_HEADING = re.compile(r"^##[ \t]+(.+)$")


def stable_version(value: str) -> str:
    """Accept only the release version used as a path or command operand."""
    if not _VERSION.fullmatch(value):
        msg = "Expected a stable version in X.Y.Z form."
        raise ValueError(msg)
    return value


def _unfenced_lines(markdown: str) -> Iterator[tuple[int, str]]:
    fence = ""
    for number, line in enumerate(markdown.splitlines()):
        match = _FENCE.fullmatch(line)
        if fence:
            if match and match[1].startswith(fence) and not match[2].strip():
                fence = ""
        elif match and (match[1].startswith("~") or "`" not in match[2]):
            fence = match[1]
        else:
            yield number, line


def release_notes(changelog: str, version: str) -> str:
    """Extract the dated release's exact prose, with headings and fenced examples intact."""
    heading = f"[{stable_version(version)}]"
    headings = [
        (line_no, match[1])
        for line_no, line in _unfenced_lines(changelog)
        if (match := _HEADING.fullmatch(line))
    ]
    sections = [index for index, (_, title) in enumerate(headings) if title.startswith(heading)]
    if len(sections) != 1:
        msg = f"Expected exactly one CHANGELOG.md section for {version}."
        raise ValueError(msg)
    index = sections[0]
    start, title = headings[index]
    lines = changelog.splitlines(keepends=True)
    end = headings[index + 1][0] if index + 1 < len(headings) else len(lines)
    notes = "".join(lines[start + 1 : end]).strip()
    stamp = re.fullmatch(re.escape(heading) + r" - ([0-9]{4}-[0-9]{2}-[0-9]{2})", title)
    if stamp is None or not any(re.match(r"^-[ \t]+\S", line) for _, line in _unfenced_lines(notes)):
        msg = f"Expected a dated CHANGELOG.md section with at least one note bullet for {version}."
        raise ValueError(msg)
    try:
        date.fromisoformat(stamp[1])
    except ValueError as error:
        msg = f"Invalid CHANGELOG.md date for {version}: {stamp[1]}."
        raise ValueError(msg) from error
    return notes + "\n"


def validate_release_notes(changelog: str, version: str) -> None:
    """Refuse invalid tagged notes before any release action runs."""
    release_notes(changelog, version)


def _file_at_head(filename: str) -> str:
    git = shutil.which("git")
    if git is None:
        msg = "Git is required to read tagged source."
        raise FileNotFoundError(msg)
    result = subprocess.run([git, "show", f"HEAD:{filename}"], capture_output=True, check=False)
    if result.returncode:
        msg = f"The tagged commit must contain {filename}."
        raise ValueError(msg)
    return result.stdout.decode("utf-8")


def check_tagged_notes(output: Path) -> None:
    """Validate the tag and write only the dated notes to the job's output file."""
    tag = os.environ["GITHUB_REF_NAME"]
    expected = stable_version(_file_at_head("VERSION").removesuffix("\n"))
    if tag != f"v{expected}":
        msg = f"Tag {tag} does not match VERSION ({expected})."
        raise ValueError(msg)
    notes = release_notes(_file_at_head("CHANGELOG.md"), expected)
    output.write_text(notes, encoding="utf-8", newline="\n")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8", newline="\n") as github_output:
        print(f"version={expected}", file=github_output)


def main() -> None:
    """Run the tagged-source check in a release workflow."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    check_tagged_notes(parser.parse_args().output)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error
