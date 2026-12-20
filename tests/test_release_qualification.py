# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Check which changelog sections can qualify a tagged release."""

import unittest

from tests.release_qualification import validate_release_notes


class ReleaseNotesTests(unittest.TestCase):
    def test_accepts_real_notes_after_a_fenced_example(self) -> None:
        validate_release_notes(
            "```markdown\n## [0.1.0] - 2026-12-19\n- Example.\n```\n"
            "## [0.1.0] - 2026-12-20\n\n### Changes\n\n- Actual release note.\n",
            "0.1.0",
        )

    def test_rejects_note_sections_without_a_real_bullet(self) -> None:
        for changelog in (
            "## [0.1.0] - 2026-12-20\n### Changes\n",
            "## [0.1.0] - 2026-12-20\n```\n- Example only.\n```\n",
            "## [0.1.0] - 2026-12-20\n-   \n",
        ):
            with (
                self.subTest(changelog=changelog),
                self.assertRaisesRegex(ValueError, "at least one note bullet"),
            ):
                validate_release_notes(changelog, "0.1.0")

    def test_rejects_missing_duplicate_and_invalidly_dated_release_sections(self) -> None:
        section = "## [0.1.0] - 2026-12-20\n- A release note.\n"
        for changelog, expected in (
            (f"~~~markdown\n{section}~~~\n", "exactly one"),
            (section * 2, "exactly one"),
            (section.replace("12-20", "02-30"), "Invalid CHANGELOG.md date"),
        ):
            with self.subTest(changelog=changelog), self.assertRaisesRegex(ValueError, expected):
                validate_release_notes(changelog, "0.1.0")
