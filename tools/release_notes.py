#!/usr/bin/env python3
"""Finish a hand-written release note file.

The repository ships release notes as `docs/release-notes/<tag>.md` and the
publish job refuses to run without one: `gh release create --generate-notes`
only lists merged pull requests, and almost every commit here lands on `main`
directly, so generated notes come out nearly empty.

This script does the two mechanical parts that must not depend on memory:

1. Reject a note file that is empty, lacks the `## v<version>` heading, carries
   fewer than two sections, or still looks like generated output (a bare commit list).
2. Append the `**完整变更**` compare link against the previous release tag,
   unless the file already has a `compare/` link.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

GENERATED_LINE = re.compile(r"^\* .+ by @\S+ in https://github\.com/\S+/pull/\d+\s*$", re.MULTILINE)


def fail(message: str, code: int) -> None:
    print(f"release_notes: {message}", file=sys.stderr)
    raise SystemExit(code)


def version_of(tag: str) -> str:
    return tag[1:] if tag.startswith("v") else tag


def validate(text: str, tag: str) -> None:
    version = version_of(tag)
    if len(text.strip()) < 80:
        fail(f"{tag}: note file is too short to describe a release", 2)
    if not re.search(rf"^#{{1,2}} v{re.escape(version)}\s*$", text, re.MULTILINE):
        fail(f"{tag}: note file has no `## v{version}` heading", 2)
    if len(re.findall(r"^#{2,3} ", text, re.MULTILINE)) < 2:
        fail(f"{tag}: note file needs at least two sections", 2)
    first_section = re.search(r"^#{2,3} ", text, re.MULTILINE)
    head = text[: first_section.start()] if first_section else text
    if not re.search(r"^> ", head, re.MULTILINE):
        fail(f"{tag}: note file needs a leading summary as a blockquote", 2)
    if GENERATED_LINE.search(text):
        fail(f"{tag}: note file contains a generated commit list", 2)


def previous_tag(tag: str) -> str | None:
    """The tag this release follows, or None when this is the first one.

    A fresh fork or a rehearsal copy has no earlier tags at all; that is not a
    reason to refuse the publish, only a reason to skip the compare link.
    """
    result = subprocess.run(
        ["git", "describe", "--tags", "--abbrev=0", "--match", "v*", f"{tag}^"],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        return None
    return result.stdout.strip() or None


def finish(tag: str, notes: Path, out: Path, repo: str, base: str | None = None) -> None:
    if not notes.is_file():
        fail(f"{tag}: {notes} does not exist", 2)
    text = notes.read_text(encoding="utf-8")
    validate(text, tag)
    if "compare/" not in text:
        previous = base or previous_tag(tag)
        if previous:
            text = f"{text.rstrip()}\n\n**完整变更**：https://github.com/{repo}/compare/{previous}...{tag}\n"
        else:
            print(f"release_notes: {tag}: no earlier tag to compare against", file=sys.stderr)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(text, encoding="utf-8")
    print(f"release_notes: {tag} -> {out}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    finish_parser = commands.add_parser("finish", help="validate a note file and append the compare link")
    finish_parser.add_argument("--tag", required=True)
    finish_parser.add_argument("--notes-file", required=True, type=Path)
    finish_parser.add_argument("--out", required=True, type=Path)
    finish_parser.add_argument("--repo", required=True)
    args = parser.parse_args()
    if args.command == "finish":
        finish(args.tag, args.notes_file, args.out, args.repo)


if __name__ == "__main__":
    main()
