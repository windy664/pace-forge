"""Tests for the release preflight checks."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_preflight


GOOD = """# 变更记录

## [Unreleased]

### 新增

## [0.1.17] - 2026-12-12

### 修复

- **[仅修复]** 修好了。

[Unreleased]: https://github.com/o/r/compare/v0.1.17...HEAD
[0.1.17]: https://github.com/o/r/compare/v0.1.16...v0.1.17
[0.1.16]: https://github.com/o/r/releases/tag/v0.1.16
"""


class NotesConsistencyTest(unittest.TestCase):
    def test_issue_numbers_must_reach_the_notes(self) -> None:
        changelog = GOOD.replace("修好了。", "修好了（#111）。")
        errors = release_preflight.check_notes_cover_changelog(changelog, "0.1.17", "说明里没提这个号")
        self.assertTrue(any("#111" in e for e in errors), errors)

    def test_covered_issue_numbers_pass(self) -> None:
        changelog = GOOD.replace("修好了。", "修好了（#111）。")
        self.assertEqual(
            release_preflight.check_notes_cover_changelog(changelog, "0.1.17", "修好了（#111）"),
            [],
        )

    def test_missing_section_is_not_a_consistency_error(self) -> None:
        # 小节缺席由 check_changelog 报，这里不重复报同一个问题。
        self.assertEqual(
            release_preflight.check_notes_cover_changelog(GOOD, "9.9.9", "任意说明"),
            [],
        )


class ChangelogTest(unittest.TestCase):
    def test_good_changelog_passes(self) -> None:
        self.assertEqual(release_preflight.check_changelog(GOOD, "0.1.17"), [])

    def test_unreleased_leftovers_are_reported(self) -> None:
        text = GOOD.replace("### 新增\n\n## [0.1.17]", "### 新增\n\n- 忘了挪的条目\n\n## [0.1.17]")
        errors = release_preflight.check_changelog(text, "0.1.17")
        self.assertTrue(any("Unreleased" in e for e in errors), errors)

    def test_newest_section_must_match_version(self) -> None:
        text = GOOD.replace("[0.1.17] - 2026-12-12", "[0.1.16] - 2026-12-12")
        errors = release_preflight.check_changelog(text, "0.1.17")
        self.assertTrue(any("最新的已发布小节" in e for e in errors), errors)

    def test_missing_date_is_reported(self) -> None:
        text = GOOD.replace("[0.1.17] - 2026-12-12", "[0.1.17]")
        errors = release_preflight.check_changelog(text, "0.1.17")
        self.assertTrue(any("发布日期" in e for e in errors), errors)

    def test_missing_link_rows_are_reported(self) -> None:
        text = GOOD.replace("[0.1.17]: ", "[0.1.99]: ")
        errors = release_preflight.check_changelog(text, "0.1.17")
        self.assertTrue(any("链接表" in e for e in errors), errors)

    def test_stale_unreleased_link_is_reported(self) -> None:
        text = GOOD.replace("compare/v0.1.17...HEAD", "compare/v0.1.11...HEAD")
        errors = release_preflight.check_changelog(text, "0.1.17")
        self.assertTrue(any("[Unreleased]" in e for e in errors), errors)


if __name__ == "__main__":
    unittest.main()
