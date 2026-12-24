#!/usr/bin/env python3
"""Lists Rust code that looks unused. Report only: always exits 0.

The compiler does not warn about `pub` items nobody uses. This finds:
  - `pub` items whose name appears once in the workspace, or only again in tests
  - source files no `mod` includes
  - Bevy plugins never added

It matches names, not meaning, so check each result by hand. Libraries under crates/network
may keep public items without a user.

Usage: python scripts/ci/unused_items.py [path prefix]
"""
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SKIP = ("target/", "programs/")  # the program's entry points are called by Anchor
ITEM = re.compile(
    r"^[ \t]*pub(?:\([a-z]+\))? (?:async |unsafe |const )*(fn|struct|enum|trait|type|const|static) ([A-Za-z_]\w*)",
    re.M,
)
TESTS = re.compile(r"#\[cfg\(test\)\]\s*mod \w+ \{.*?\n\}", re.S)
COMMENT = re.compile(r"//[^\n]*")
WORD = re.compile(r"\w+")


def sources():
    listed = subprocess.run(
        ["git", "ls-files", "-co", "--exclude-standard", "*.rs"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split("\n")
    for name in listed:
        path = ROOT / name
        if name and not name.startswith(SKIP) and path.is_file():
            yield name, path.read_text(encoding="utf-8", errors="replace")


def blank(match):
    return re.sub(r"[^\n]", " ", match.group())


def main():
    prefix = sys.argv[1] if len(sys.argv) > 1 else ""
    code, everywhere, items = Counter(), Counter(), []
    texts = dict(sources())
    for name, text in texts.items():
        text = COMMENT.sub(blank, text)
        everywhere.update(WORD.findall(text))
        if not re.search(r"(^|/)(tests|benches|examples)/", name):
            live = TESTS.sub(blank, text)
            code.update(WORD.findall(live))
            for m in ITEM.finditer(live):
                items.append((name, live.count("\n", 0, m.start()) + 1, m[1], m[2]))

    def report(title, lines):
        print(f"\n{title}: {len(lines)}")
        for line in lines:
            print(f"  {line}")

    unused, tests_only = [], []
    for name, line, kind, item in items:
        if name.startswith(prefix) and code[item] == 1 and item != "main":
            entry = f"{name}:{line} {kind} {item}"
            (tests_only if everywhere[item] > 1 else unused).append(entry)
    report("Public items with no other mention", unused)
    report("Public items only tests mention", tests_only)

    orphans = []
    for name in texts:
        path = Path(name)
        parts = path.parts
        if "src" not in parts or path.stem in ("main", "lib", "build", "mod") or "bin" in parts:
            continue
        if not name.startswith(prefix):
            continue
        owners = [path.parent / "mod.rs", path.parent / "lib.rs", path.parent / "main.rs",
                  path.parent.with_suffix(".rs")]
        owned = any(
            re.search(rf"\bmod {path.stem}\b", texts.get(o.as_posix(), "")) for o in owners
        ) or any(path.name in t and "#[path" in t for t in texts.values())
        if not owned:
            orphans.append(name)
    report("Files no module includes", orphans)

    plugins = {m for n, t in texts.items() if n.startswith(prefix)
               for m in re.findall(r"impl Plugin for (\w+)", t)}
    # Its definition and its `impl` are two mentions.
    report("Plugins never added", sorted(p for p in plugins if code[p] <= 2))


if __name__ == "__main__":
    main()
