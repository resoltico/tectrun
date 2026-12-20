# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Validate tagged release notes and recover qualified test bundles."""

import argparse
import json
import os
import re
import shutil
import subprocess
from datetime import date
from pathlib import Path
from typing import TYPE_CHECKING

from tectrun.profile import release_version
from tectrun.render import tectrun_version

if TYPE_CHECKING:
    from collections.abc import Iterator

_FENCE = re.compile(r" {0,3}(`{3,}|~{3,})(.*)")


def _unfenced_lines(markdown: str) -> Iterator[str]:
    fence = ""
    for line in markdown.splitlines():
        match = _FENCE.fullmatch(line)
        if fence:
            if match and match[1].startswith(fence) and not match[2].strip():
                fence = ""
        elif match and (match[1].startswith("~") or "`" not in match[2]):
            fence = match[1]
        else:
            yield line


def validate_release_notes(changelog: str, version: str) -> None:
    """Require one dated release section with at least one note bullet outside code fences."""
    heading = f"[{version}]"
    visible = "\n".join(_unfenced_lines(changelog))
    sections = re.split(r"^##[ \t]+", visible, flags=re.MULTILINE)[1:]
    matches = [section for section in sections if section.startswith(heading)]
    if len(matches) != 1:
        message = f"Expected exactly one CHANGELOG.md section for {version}."
        raise ValueError(message)
    title, _, notes = matches[0].partition("\n")
    match = re.fullmatch(re.escape(heading) + r" - ([0-9]{4}-[0-9]{2}-[0-9]{2})", title)
    if match is None or not re.search(r"^-[ \t]+\S", notes, flags=re.MULTILINE):
        message = f"Expected a dated CHANGELOG.md section with at least one note bullet for {version}."
        raise ValueError(message)
    try:
        date.fromisoformat(match[1])
    except ValueError as error:
        message = f"Invalid CHANGELOG.md date for {version}: {match[1]}."
        raise ValueError(message) from error


def check_tagged_notes() -> None:
    """Match the selected tag to VERSION and read release notes from the tagged commit."""
    selected = release_version(os.environ["GITHUB_REF_NAME"])
    expected = tectrun_version()
    if selected != expected:
        message = f"Tag v{selected} does not match VERSION ({expected})."
        raise ValueError(message)
    git = shutil.which("git")
    if git is None:
        message = "Git is required to read the tagged changelog."
        raise FileNotFoundError(message)
    changelog = subprocess.run(
        [git, "show", "HEAD:CHANGELOG.md"], capture_output=True, encoding="utf-8", check=False
    )
    if changelog.returncode:
        message = "The tagged commit must contain CHANGELOG.md."
        raise ValueError(message)
    validate_release_notes(changelog.stdout, selected)
    print(f"Qualifying Tectrun v{expected} at {os.environ['GITHUB_SHA']}.")


def select_artifact() -> None:
    """Resolve an unexpired artifact from a successful qualification of this commit."""
    run_id = os.environ["QUALIFIED_RUN_ID"]
    if not re.fullmatch(r"[1-9][0-9]*", run_id):
        message = "The qualified run ID must be a positive decimal integer."
        raise ValueError(message)
    gh = shutil.which("gh")
    if gh is None:
        message = "GitHub CLI is required to look up qualification artifacts."
        raise FileNotFoundError(message)
    scope = f"repos/{os.environ['GITHUB_REPOSITORY']}/actions"
    run_path = f"runs/{run_id}"

    def api(path: str, *options: str) -> dict | list:
        return json.loads(subprocess.check_output([gh, "api", *options, f"{scope}/{path}"]))

    run = api(run_path)
    workflow = api("workflows/release-qualification.yml")
    if (
        str(run["id"]) != run_id
        or run["workflow_id"] != workflow["id"]
        or str((run.get("head_repository") or {}).get("id")) != os.environ["GITHUB_REPOSITORY_ID"]
        or run["head_sha"] != os.environ["GITHUB_SHA"]
        or run["event"] not in ("push", "workflow_dispatch")
        or run["status"] != "completed"
        or run["conclusion"] != "success"
    ):
        message = "Expected a successful release qualification run for this commit and repository."
        raise ValueError(message)

    attempt = run["run_attempt"]
    if type(attempt) is not int or attempt < 1:
        message = "The qualified run has no valid attempt number."
        raise ValueError(message)

    job_pages = api(f"{run_path}/attempts/{attempt}/jobs?per_page=100", "--paginate", "--slurp")
    gates = [
        job
        for page in job_pages
        for job in page["jobs"]
        if job["name"] == "qualification / Required qualification"
    ]
    if len(gates) != 1 or gates[0]["status"] != "completed" or gates[0]["conclusion"] != "success":
        message = "The selected attempt did not pass Required qualification."
        raise ValueError(message)

    name = f"qualification-bundles-{attempt}"
    artifacts = api(f"{run_path}/artifacts?name={name}")["artifacts"]
    if len(artifacts) != 1 or artifacts[0]["name"] != name or artifacts[0]["expired"] is not False:
        message = "The selected attempt must have one unexpired qualification bundle artifact."
        raise ValueError(message)
    artifact = artifacts[0]
    artifact_id = artifact["id"]
    if (
        type(artifact_id) is not int
        or artifact_id < 1
        or not re.fullmatch(r"sha256:[0-9a-f]{64}", artifact.get("digest") or "")
    ):
        message = "The qualification artifact has no valid ID or SHA-256 digest."
        raise ValueError(message)
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        print(f"artifact_id={artifact_id}", file=output)
    print(f"Reusing artifact {artifact_id} from run {run_id}, attempt {attempt}.")


def check_bundle_layout(directory: Path) -> None:
    """Require exactly the two fixture directories in a recovered artifact."""
    contents = list(directory.iterdir())
    if {item.name for item in contents} != {"fixture", "unix-fixture"} or any(
        item.is_symlink() or not item.is_dir() for item in contents
    ):
        message = "The artifact must contain exactly the Windows and Unix fixture directories."
        raise ValueError(message)


def main() -> None:
    """Run the selected release qualification check."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="check", required=True)
    commands.add_parser("notes")
    commands.add_parser("artifact")
    commands.add_parser("layout").add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.check == "notes":
        check_tagged_notes()
    elif args.check == "artifact":
        select_artifact()
    else:
        check_bundle_layout(args.directory)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error
