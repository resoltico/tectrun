# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Exercise the qualification classifier with exact Git histories."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from typing import override

from tests.model.seeds import selected
from tests.qualification_plan import docs_only

_PUSH_REF = "refs/heads/main"
_PR_REF = "refs/pull/42/merge"


class NightlyPartitionTests(unittest.TestCase):
    def test_linux_consolidation_preserves_every_seed_and_its_architecture(self) -> None:
        def replay(lanes: int, shard: int) -> tuple[int, ...]:
            return selected(
                {
                    "TECTRUN_MODEL_NIGHTLY": "1",
                    "TECTRUN_MODEL_SHARDS": str(lanes),
                    "TECTRUN_MODEL_SHARD": str(shard),
                },
                lambda: self.fail("A fixed nightly shard requested a fresh seed."),
            )

        for arch_slot in (0, 1):
            previous = tuple(seed for pair in range(10) for seed in replay(20, pair * 2 + arch_slot))
            consolidated = replay(2, arch_slot)
            self.assertCountEqual(consolidated, previous)
            self.assertEqual(len(consolidated), 10_000)
            self.assertEqual(len(set(consolidated)), len(consolidated))
        self.assertEqual(set(replay(2, 0)).intersection(replay(2, 1)), set())
        self.assertEqual(set(replay(2, 0)).union(replay(2, 1)), set(range(20_000)))


class QualificationPlanTests(unittest.TestCase):
    @override
    def setUp(self) -> None:
        self.repo = Path(self.enterContext(tempfile.TemporaryDirectory()))
        git = shutil.which("git")
        if git is None:
            self.fail("Git is required for qualification.")
        self.git_executable = git
        self.git("init", "--initial-branch=main")
        self.git("config", "user.name", "Qualification Fixture")
        self.git("config", "user.email", "fixture@example.com")
        self.git("config", "commit.gpgsign", "false")
        (self.repo / "README.md").write_text("Project prose\n", encoding="utf-8")
        (self.repo / "runtime.rs").write_text("fn main() {}\n", encoding="utf-8")
        self.base = self.commit()

    def git(self, *args: str) -> str:
        return subprocess.check_output(
            (self.git_executable, *args), cwd=self.repo, stderr=subprocess.PIPE, text=True
        ).strip()

    def commit(self) -> str:
        self.git("add", "--all")
        self.git("commit", "--message=fixture")
        return self.git("rev-parse", "HEAD")

    def push(self, head: str, *, before: str | None = None, ref: str = _PUSH_REF) -> bool:
        payload = {"before": before or self.base, "after": head, "ref": ref}
        return docs_only(self.repo, "push", ref, head, payload)

    def test_exact_docs_push_and_merge_group_use_the_short_plan(self) -> None:
        (self.repo / "README.md").write_text("Revised prose\n", encoding="utf-8")
        head = self.commit()
        self.assertTrue(self.push(head))
        ref = "refs/heads/gh-readonly-queue/main/pr-42-deadbeef"
        payload = {"merge_group": {"base_sha": self.base, "head_sha": head, "head_ref": ref}}
        self.assertTrue(docs_only(self.repo, "merge_group", ref, head, payload))

    def test_incomplete_diff_and_release_contexts_use_the_full_plan(self) -> None:
        (self.repo / "README.md").write_text("Revised prose\n", encoding="utf-8")
        head = self.commit()
        self.assertFalse(self.push(head, before="f" * 40))
        self.assertFalse(self.push(head, before="0" * 40))
        self.assertFalse(self.push(head, ref="refs/tags/v1.2.3"))
        self.assertFalse(self.push(head, before=head))
        payload = {"before": self.base, "after": head, "ref": _PUSH_REF}
        self.assertFalse(docs_only(self.repo, "workflow_dispatch", _PUSH_REF, head, payload))
        self.assertFalse(docs_only(self.repo, "push", _PUSH_REF, self.base, payload))

    def test_rename_checks_both_paths_and_rejects_mixed_and_unknown_inputs(self) -> None:
        self.git("mv", "runtime.rs", "RELEASE.md")
        self.assertFalse(self.push(self.commit()))
        self.git("reset", "--hard", self.base)
        self.git("mv", "README.md", "notes.md")
        self.assertFalse(self.push(self.commit()))
        self.git("reset", "--hard", self.base)
        self.git("mv", "README.md", "RELEASE.md")
        self.assertTrue(self.push(self.commit()))
        (self.repo / "VERSION").write_text("1.2.3\n", encoding="utf-8")
        self.assertFalse(self.push(self.commit()))

    def test_pr_binds_the_exact_merge_and_detects_changes_from_its_tested_tree(self) -> None:
        self.git("switch", "--create", "prose")
        (self.repo / "README.md").write_text("Revised prose\n", encoding="utf-8")
        head = self.commit()
        self.git("switch", "main")
        self.git("merge", "--no-ff", "--no-commit", "prose")
        merged = self.commit()
        payload = {"pull_request": {"base": {"sha": self.base}, "head": {"sha": head}}}
        self.assertTrue(docs_only(self.repo, "pull_request", _PR_REF, merged, payload))
        self.git("reset", "--hard", self.base)
        self.git("merge", "--no-ff", "--no-commit", "prose")
        (self.repo / "runtime.rs").write_text("fn main() { panic!() }\n", encoding="utf-8")
        altered = self.commit()
        self.assertFalse(docs_only(self.repo, "pull_request", _PR_REF, altered, payload))
        self.assertFalse(docs_only(self.repo, "pull_request", _PR_REF, merged, payload))
