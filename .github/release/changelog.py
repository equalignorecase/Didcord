#!/usr/bin/env python3
"""Generate bounded Markdown release notes from Conventional Commits since the previous v* tag."""
import re
import subprocess
import sys

CONVENTIONAL = re.compile(
    r"^(?P<kind>[a-z]+)(?:\((?P<scope>[^)]+)\))?(?P<bang>!)?:\s*(?P<desc>.+)$"
)
MAX_COMMITS = 50


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], text=True).strip()


def previous_tag(target_sha: str, current_tag: str) -> str | None:
    tags = git("tag", "--merged", target_sha, "--sort=-v:refname", "--list", "v*").splitlines()
    for tag in tags:
        tag = tag.strip()
        if tag and tag != current_tag:
            return tag
    return None


def format_sections(subjects: list[str]) -> str:
    features: list[str] = []
    fixes: list[str] = []
    other: list[str] = []
    seen: set[str] = set()

    for raw in subjects:
        subject = raw.strip()
        if not subject or subject.lower().startswith("chore(release): bump version"):
            continue
        if subject in seen:
            continue
        seen.add(subject)

        match = CONVENTIONAL.match(subject)
        if match:
            kind = match.group("kind")
            scope = match.group("scope")
            desc = match.group("desc").strip()
            line = f"- **{scope}:** {desc}" if scope else f"- {desc}"
            if kind == "feat":
                features.append(line)
            elif kind == "fix":
                fixes.append(line)
            elif kind not in {"chore", "ci", "style", "test"}:
                other.append(line)
        else:
            other.append(f"- {subject}")

    blocks: list[str] = []
    if features:
        blocks.append("### Features\n" + "\n".join(features))
    if fixes:
        blocks.append("### Bug Fixes\n" + "\n".join(fixes))
    if other:
        blocks.append("### Other\n" + "\n".join(other))
    return "\n\n".join(blocks)


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: changelog.py <target_sha> <current_tag>", file=sys.stderr)
        return 2
    target_sha, current_tag = sys.argv[1], sys.argv[2]
    prev = previous_tag(target_sha, current_tag)
    rev_range = f"{prev}..{target_sha}" if prev else target_sha
    raw = git("log", "--no-merges", f"--max-count={MAX_COMMITS}", "--format=%s", rev_range)
    subjects = [line for line in raw.splitlines() if line.strip()]
    notes = format_sections(subjects)
    if notes:
        print(notes)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
