"""Tests for the release note finisher."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_notes


NOTE = """# v9.9.9

> 一句话说明这版对使用者的影响。

## 一、能被观察到的变化

订阅号列表现在按最近提交排序。

## 二、修复

- 长按菜单不再关闭整个页面。
"""


class FinishTest(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def write(self, text: str) -> Path:
        path = self.root / "note.md"
        path.write_text(text, encoding="utf-8")
        return path

    def test_appends_compare_link(self) -> None:
        out = self.root / "out.md"
        release_notes.finish("v9.9.9", self.write(NOTE), out, "o/r", base="v9.9.8")
        text = out.read_text(encoding="utf-8")
        self.assertIn("**完整变更**：https://github.com/o/r/compare/v9.9.8...v9.9.9", text)
        self.assertTrue(text.startswith("# v9.9.9"))

    def test_first_release_skips_the_compare_link(self) -> None:
        out = self.root / "out.md"
        release_notes.finish("v9.9.9", self.write(NOTE), out, "o/r")
        self.assertNotIn("**完整变更**", out.read_text(encoding="utf-8"))

    def test_keeps_existing_compare_link(self) -> None:
        note = NOTE + "\n**完整变更**：https://github.com/o/r/compare/v9.9.7...v9.9.9\n"
        out = self.root / "out.md"
        release_notes.finish("v9.9.9", self.write(note), out, "o/r", base="v9.9.8")
        self.assertEqual(out.read_text(encoding="utf-8").count("compare/"), 1)

    def test_rejects_generated_commit_list(self) -> None:
        note = NOTE + "\n* fix thing by @someone in https://github.com/o/r/pull/1\n"
        with self.assertRaises(SystemExit) as caught:
            release_notes.finish("v9.9.9", self.write(note), self.root / "out.md", "o/r", base="v9.9.8")
        self.assertEqual(caught.exception.code, 2)

    def test_rejects_missing_heading(self) -> None:
        with self.assertRaises(SystemExit):
            release_notes.finish("v9.9.9", self.write(NOTE.replace("# v9.9.9", "发版说明")), self.root / "out.md", "o/r", base="v9.9.8")

    def test_rejects_thin_note(self) -> None:
        with self.assertRaises(SystemExit):
            release_notes.finish("v9.9.9", self.write("## v9.9.9\n\n修好了。\n"), self.root / "out.md", "o/r", base="v9.9.8")


if __name__ == "__main__":
    unittest.main()
