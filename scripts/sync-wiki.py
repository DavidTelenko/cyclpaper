#!/usr/bin/env python3
"""Generate GitHub Wiki pages from repository documentation.

Reads `README.md`, `CLI.md`, `TODO.md`, and `docs/`, rewrites relative links
to GitHub Wiki page links or repository blob URLs, and writes flat `.md` pages
plus `_Sidebar.md` into the target wiki directory.

Usage:
    ./scripts/sync-wiki.py --out <WIKI_DIR> [--repo owner/name] [--branch main]
    ./scripts/sync-wiki.py --push [--repo owner/name] [--branch main]
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

PAGES: list[tuple[str, str]] = [
    ("README.md", "Home.md"),
    ("docs/user/getting-started.md", "Getting-Started.md"),
    ("docs/user/linux.md", "Linux-Guide.md"),
    ("docs/user/windows.md", "Windows-Guide.md"),
    ("docs/user/authoring-scenes.md", "Authoring-Scenes.md"),
    ("CLI.md", "CLI-Reference.md"),
    ("docs/dev/architecture.md", "Architecture.md"),
    ("docs/dev/extending.md", "Extending.md"),
    ("TODO.md", "Roadmap.md"),
]

SIDEBAR = """### User Guides
- [[Home]]
- [[Getting Started|Getting-Started]]
- [[Linux Guide|Linux-Guide]]
- [[Windows Guide|Windows-Guide]]
- [[Authoring Scenes & Packs|Authoring-Scenes]]
- [[CLI Reference|CLI-Reference]]

### Developer Guides
- [[Architecture & Internals|Architecture]]
- [[Extending cyclpaper|Extending]]
- [[Roadmap & TODO|Roadmap]]
"""


def detect_repo_slug(repo_root: Path) -> str:
    env_repo = os.environ.get("GITHUB_REPOSITORY", "").strip()
    if env_repo:
        return env_repo
    try:
        url = subprocess.check_output(
            ["git", "remote", "get-url", "origin"],
            cwd=repo_root,
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except subprocess.CalledProcessError:
        return "DavidTelenko/cyclpaper"

    match = re.search(r"github\.com[:/]([^/]+/[^/.]+?)(?:\.git)?$", url)
    return match.group(1) if match else "DavidTelenko/cyclpaper"


def rewrite_links(text: str, blob_base: str) -> str:
    rules = [
        (r"\(docs/user/getting-started\.md(#[^)]*)?\)", r"(Getting-Started\1)"),
        (r"\(getting-started\.md(#[^)]*)?\)", r"(Getting-Started\1)"),
        (r"\(docs/user/linux\.md(#[^)]*)?\)", r"(Linux-Guide\1)"),
        (r"\(linux\.md(#[^)]*)?\)", r"(Linux-Guide\1)"),
        (r"\(docs/user/windows\.md(#[^)]*)?\)", r"(Windows-Guide\1)"),
        (r"\(windows\.md(#[^)]*)?\)", r"(Windows-Guide\1)"),
        (r"\(docs/user/authoring-scenes\.md(#[^)]*)?\)", r"(Authoring-Scenes\1)"),
        (r"\(authoring-scenes\.md(#[^)]*)?\)", r"(Authoring-Scenes\1)"),
        (r"\(docs/dev/architecture\.md(#[^)]*)?\)", r"(Architecture\1)"),
        (r"\(docs/dev/extending\.md(#[^)]*)?\)", r"(Extending\1)"),
        (r"\(\.\./\.\./CLI\.md(#[^)]*)?\)", r"(CLI-Reference\1)"),
        (r"\(CLI\.md(#[^)]*)?\)", r"(CLI-Reference\1)"),
        (r"\(\.\./\.\./TODO\.md(#[^)]*)?\)", r"(Roadmap\1)"),
        (r"\(TODO\.md(#[^)]*)?\)", r"(Roadmap\1)"),
        (r"\(README\.md(#[^)]*)?\)", r"(Home\1)"),
        # Relative links to repository source/schema/example files
        (r"\(\.\./\.\./([^)]+)\)", rf"({blob_base}/\1)"),
    ]
    for pattern, repl in rules:
        text = re.sub(pattern, repl, text)
    return text


def generate_wiki(repo_root: Path, out_dir: Path, repo_slug: str, branch: str) -> list[str]:
    blob_base = f"https://github.com/{repo_slug}/blob/{branch}"
    out_dir.mkdir(parents=True, exist_ok=True)

    # Remove stale generated markdown files without touching .git
    for existing in out_dir.glob("*.md"):
        existing.unlink()

    written: list[str] = []
    for src_rel, dest_name in PAGES:
        src_path = repo_root / src_rel
        content = src_path.read_text(encoding="utf-8")
        (out_dir / dest_name).write_text(rewrite_links(content, blob_base), encoding="utf-8")
        written.append(dest_name)

    (out_dir / "_Sidebar.md").write_text(SIDEBAR, encoding="utf-8")
    written.append("_Sidebar.md")
    return sorted(written)


def push_wiki(repo_root: Path, repo_slug: str, branch: str) -> None:
    wiki_url = f"https://github.com/{repo_slug}.wiki.git"
    with tempfile.TemporaryDirectory(prefix="cyclpaper-wiki-") as tmp:
        wiki_dir = Path(tmp) / "wiki"
        subprocess.run(["git", "clone", wiki_url, str(wiki_dir)], check=True)
        generate_wiki(repo_root, wiki_dir, repo_slug, branch)
        status = subprocess.check_output(
            ["git", "status", "--porcelain"], cwd=wiki_dir, text=True
        ).strip()
        if not status:
            print("Wiki is already up to date.")
            return
        sha = subprocess.check_output(
            ["git", "rev-parse", "--short", "HEAD"], cwd=repo_root, text=True
        ).strip()
        subprocess.run(["git", "add", "-A"], cwd=wiki_dir, check=True)
        subprocess.run(
            ["git", "commit", "-m", f"docs: sync wiki from {sha}"],
            cwd=wiki_dir,
            check=True,
        )
        subprocess.run(["git", "push"], cwd=wiki_dir, check=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--out", type=Path, help="Output directory for generated wiki pages.")
    mode.add_argument(
        "--push",
        action="store_true",
        help="Clone the GitHub Wiki repo, regenerate pages, commit, and push.",
    )
    parser.add_argument("--repo", help="GitHub repo slug (owner/name); auto-detected by default.")
    parser.add_argument("--branch", default="main", help="Branch for blob links [default: main].")
    args = parser.parse_args(argv)

    repo_root = Path(__file__).resolve().parent.parent
    repo_slug = args.repo or detect_repo_slug(repo_root)

    if args.push:
        push_wiki(repo_root, repo_slug, args.branch)
        return 0

    written = generate_wiki(repo_root, args.out, repo_slug, args.branch)
    print(f"Generated {len(written)} wiki pages in {args.out}: {', '.join(written)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
