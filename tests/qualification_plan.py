# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Choose qualification lanes from the exact event and tested Git objects."""

import argparse
import json
import re
import shutil
import subprocess
from collections.abc import Mapping
from pathlib import Path

# Only regular prose. VERSION, AGENTS.md, examples and workflow inputs require
# full qualification regardless of their file extension.
_PROSE = frozenset(
    {b"CHANGELOG.md", b"CONFIG.md", b"QUALIFICATION.md", b"README.md", b"RELEASE.md", b"SECURITY.md"}
)
_OBJECT_ID = re.compile(r"[0-9a-f]{40}")
_FILE_DIFF = re.compile(rb":(?:000000|100644) (?:000000|100644) [0-9a-f]+ [0-9a-f]+ [ADM]")


def _git(repo: Path, *args: str) -> bytes:
    git = shutil.which("git")
    if git is None:
        message = "Git is unavailable."
        raise FileNotFoundError(message)
    return subprocess.run((git, *args), cwd=repo, check=True, capture_output=True, timeout=30).stdout


def _get(data: object, key: str) -> object:
    return data.get(key) if isinstance(data, Mapping) else None


def _commit(value: object) -> str:
    if isinstance(value, str) and _OBJECT_ID.fullmatch(value) and value != "0" * 40:
        return value
    message = "Missing or invalid event commit."
    raise ValueError(message)


def _changes_are_prose(repo: Path, base: str, head: str) -> bool:
    # Disable renames to see both paths as a delete and an add. Raw modes also
    # require every changed entry to be a regular, non-executable file.
    changes = _git(repo, "diff", "--raw", "-z", "--no-renames", "--ignore-submodules=none", base, head, "--")
    fields = changes.split(b"\0")
    if not changes or fields[-1] != b"":
        return False
    return all(
        _FILE_DIFF.fullmatch(metadata) and path in _PROSE
        for metadata, path in zip(fields[0:-1:2], fields[1::2], strict=True)
    )


def docs_only(repo: Path, event: str, ref: str, tested_sha: str, payload: object) -> bool:
    """Return true only when complete event evidence establishes prose-only changes."""
    expected_ref = "refs/pull/" if event == "pull_request" else "refs/heads/"
    if event not in {"pull_request", "merge_group", "push"} or not ref.startswith(expected_ref):
        return False
    try:
        tested = _commit(tested_sha)
        if _git(repo, "rev-parse", "HEAD").strip().decode("ascii") != tested:
            return False
        if event == "pull_request":
            pr = _get(payload, "pull_request")
            base = _commit(_get(_get(pr, "base"), "sha"))
            head = _commit(_get(_get(pr, "head"), "sha"))
            parents = _git(repo, "show", "-s", "--format=%P", tested).split()
            common = _commit(_git(repo, "merge-base", "--all", base, head).strip().decode("ascii"))
            if parents != [base.encode(), head.encode()] or not _changes_are_prose(repo, common, head):
                return False
        else:
            if event == "merge_group":
                group = _get(payload, "merge_group")
                base = _commit(_get(group, "base_sha"))
                head = _commit(_get(group, "head_sha"))
                event_ref = _get(group, "head_ref")
            else:
                base = _commit(_get(payload, "before"))
                head = _commit(_get(payload, "after"))
                event_ref = _get(payload, "ref")
            if tested != head or ref != event_ref:
                return False
            _git(repo, "merge-base", "--is-ancestor", base, head)
        return _changes_are_prose(repo, base, tested)
    except OSError, ValueError, subprocess.SubprocessError:
        return False


def main() -> None:
    """Print the qualification plan for the workflow."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("event")
    parser.add_argument("ref")
    parser.add_argument("sha")
    parser.add_argument("payload", type=Path)
    args = parser.parse_args()
    try:
        payload = json.loads(args.payload.read_bytes())
    except OSError, ValueError:
        payload = None
    print("docs" if docs_only(Path.cwd(), args.event, args.ref, args.sha, payload) else "full")


if __name__ == "__main__":
    main()
