# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Verify that nightly report timing and attribution need their own evidence."""

import unittest

from tests.nightly_report import Job, describe

_JOB: Job = {
    "id": 42,
    "name": "Fixture native runner",
    "html_url": "https://example.com/job/42",
    "run_attempt": 1,
    "status": "completed",
    "conclusion": "cancelled",
    "runner_name": "",
    "steps": [],
    "created_at": "2026-12-29T11:30:43Z",
    "started_at": "2026-12-29T11:30:43Z",
    "completed_at": "2026-12-29T11:33:43Z",
}


class NightlyReportTests(unittest.TestCase):
    def test_capacity_conclusion_requires_the_hosted_acquisition_annotation(self) -> None:
        insufficient = [{"message": "Due to capacity constraints, queue times may be longer."}]
        self.assertEqual(
            describe(_JOB, lambda _: insufficient), ("cancelled before recorded execution", "180", "—")
        )
        acquisition = [
            {"message": "The job was not acquired by Runner of type hosted even after multiple attempts"}
        ]
        self.assertEqual(
            describe(_JOB, lambda _: acquisition), ("hosted runner acquisition cancelled", "180", "—")
        )

    def test_started_jobs_report_separate_queue_and_execution_times(self) -> None:
        executed: Job = {
            **_JOB,
            "conclusion": "failure",
            "runner_name": "Native fixture",
            "started_at": "2026-12-29T11:31:43Z",
            "steps": [{}],
        }
        self.assertEqual(
            describe(executed, lambda _: self.fail("An assigned runner cannot have an allocation refusal.")),
            ("failure", "60", "120"),
        )
