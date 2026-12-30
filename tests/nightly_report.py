# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Summarize allocation and execution from GitHub Actions' recorded evidence."""

import argparse
import json
import shutil
import subprocess
from datetime import datetime
from typing import TYPE_CHECKING, TypedDict, cast

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Mapping


class Job(TypedDict):
    """Fields read from a completed GitHub Actions job."""

    id: int
    name: str
    html_url: str
    run_attempt: int
    status: str
    conclusion: str
    runner_name: str | None
    steps: list[object]
    created_at: str
    started_at: str | None
    completed_at: str


class JobPage(TypedDict):
    """The job list in one GitHub API response page."""

    jobs: list[Job]


def _seconds(start: str, end: str) -> int:
    return int((datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds())


def describe(job: Job, annotations: Callable[[int], Iterable[Mapping[str, str]]]) -> tuple[str, str, str]:
    """Describe the conclusion, queue time and execution time using the recorded runner."""
    conclusion = job["conclusion"]
    started = job["started_at"]
    runner = job["runner_name"]
    if runner in (None, "") and not job["steps"] and conclusion == "cancelled":
        if any(
            "The job was not acquired by Runner of type hosted" in row["message"]
            for row in annotations(job["id"])
        ):
            conclusion = "hosted runner acquisition cancelled"
        else:
            conclusion = "cancelled before recorded execution"
        return conclusion, str(_seconds(job["created_at"], job["completed_at"])), "—"
    if started is None or runner in (None, ""):
        return conclusion, "—", "—"
    return conclusion, str(_seconds(job["created_at"], started)), str(_seconds(started, job["completed_at"]))


def _api(path: str) -> bytes:
    gh = shutil.which("gh")
    if gh is None:
        message = "GitHub CLI is unavailable."
        raise FileNotFoundError(message)
    return subprocess.check_output((gh, "api", "--paginate", "--slurp", path), timeout=30)


def main() -> None:
    """Print a Markdown summary for the current scheduled run."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repository")
    parser.add_argument("run_id", type=int)
    args = parser.parse_args()
    base = f"repos/{args.repository}"
    pages = cast(
        "list[JobPage]",
        json.loads(_api(f"{base}/actions/runs/{args.run_id}/jobs?filter=all&per_page=100")),
    )
    jobs = [
        job
        for page in pages
        for job in page["jobs"]
        if job["status"] == "completed"
        and job["conclusion"] != "skipped"
        and job["name"] != "Nightly qualification"
    ]
    if not jobs:
        message = "GitHub returned no completed nightly jobs."
        raise ValueError(message)

    def annotations(job_id: int) -> Iterable[Mapping[str, str]]:
        pages = cast(
            "list[list[dict[str, str]]]",
            json.loads(_api(f"{base}/check-runs/{job_id}/annotations?per_page=100")),
        )
        return (entry for page in pages for entry in page)

    print("### Nightly qualification jobs\n")
    print("| Job | Attempt | Conclusion | Queue (s) | Execution (s) |")
    print("| --- | ---: | --- | ---: | ---: |")
    for job in sorted(jobs, key=lambda row: (row["name"], row["id"])):
        outcome, queue, execution = describe(job, annotations)
        label = job["name"].replace("|", "&#124;")
        print(f"| [{label}]({job['html_url']}) | {job['run_attempt']} | {outcome} | {queue} | {execution} |")


if __name__ == "__main__":
    main()
