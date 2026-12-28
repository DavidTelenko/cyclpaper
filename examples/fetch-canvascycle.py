#!/usr/bin/env python3
"""Download and convert the deduplicated union of Canvas Cycle and Worlds demo scenes.

- `worlds` scenes each contain a 24h timeline of palettes sharing one base image, so every
  worlds scene becomes a scheduled multi-variant pack (`pack.json` + shared `scene.png` +
  `variants/t_HH_MM/manifest.json`).
- `canvascycle` scenes not already covered by a `worlds` 24h timeline pack are converted
  as mono-layer scenes.
- Already-downloaded source files under `examples/canvascycle/source/` (gitignored) are reused.
"""

from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import urllib.request
from dataclasses import dataclass
from pathlib import Path

WORLDS_BASE = "https://www.effectgames.com/demos/worlds"
CC_BASE = "https://www.effectgames.com/demos/canvascycle"


@dataclass(frozen=True)
class WorldEntry:
    name: str
    month: str
    scpt: str
    dir_name: str
    title: str
    remaps: tuple[str, ...]


@dataclass(frozen=True)
class CanvasCycleEntry:
    name: str
    dir_name: str
    title: str


def slug(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "_", text.lower()).strip("_")


def strip_js_comments(src: str) -> str:
    src = re.sub(r"/\*.*?\*/", "", src, flags=re.S)
    return re.sub(r"//.*", "", src)


def fetch_text(url: str) -> str:
    with urllib.request.urlopen(url) as resp:
        return resp.read().decode("utf-8")


def download_if_missing(url: str, dest: Path) -> None:
    if dest.is_file():
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    with urllib.request.urlopen(url) as resp, dest.open("wb") as out:
        shutil.copyfileobj(resp, out)


def build_plan(worlds_js: str, cc_js: str) -> tuple[list[WorldEntry], list[CanvasCycleEntry]]:
    worlds: list[WorldEntry] = []
    for blk in re.findall(r"\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}", strip_js_comments(worlds_js)):
        name = re.search(r"name:\s*'([^']+)'", blk)
        month = re.search(r"month:\s*'([^']+)'", blk)
        scpt = re.search(r"scpt:\s*'([^']+)'", blk)
        title = re.search(r"title:\s*'([^']+)'", blk)
        if not (name and month and scpt and title):
            continue

        remaps: list[str] = []
        rm = re.search(r"remap:\s*\{([^}]*)\}", blk, flags=re.S)
        if rm:
            for idx, r, g, b in re.findall(
                r"(\d+)\s*:\s*\[\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\]", rm.group(1)
            ):
                remaps.append(f"{idx}={r},{g},{b}")

        parts = [p.strip() for p in title.group(1).split(" - ")]
        if len(parts) >= 3:
            lower_month = parts[0].lower()
            prefix = (
                "early_"
                if lower_month.startswith("early ")
                else ("late_" if lower_month.startswith("late ") else "")
            )
            loc_slug = slug(parts[1])
            weather_slug = slug(parts[2])
            dir_name = f"{loc_slug}_{prefix}{weather_slug}"
            clean_title = (
                f"{parts[1]} ({parts[0]}) - {parts[2]}"
                if prefix
                else f"{parts[1]} - {parts[2]}"
            )
        else:
            dir_name = slug(title.group(1))
            clean_title = title.group(1)

        worlds.append(
            WorldEntry(
                name=name.group(1),
                month=month.group(1),
                scpt=scpt.group(1),
                dir_name=dir_name,
                title=clean_title,
                remaps=tuple(remaps),
            )
        )

    covered_cc: set[str] = set()
    for entry in worlds:
        covered_cc.add(entry.name)
        if entry.name == "V20JOE":
            covered_cc.add("V20")
        if entry.name == "V05AM":
            covered_cc.add("V05HAUNT")
        if re.fullmatch(r"V\d+", entry.name):
            for suffix in ("AM", "PM", "AURA"):
                covered_cc.add(entry.name + suffix)

    cc_entries: list[CanvasCycleEntry] = []
    for blk in re.findall(r"\{[^{}]*\}", strip_js_comments(cc_js)):
        name = re.search(r"name:\s*'([^']+)'", blk)
        title = re.search(r"title:\s*'([^']+)'", blk)
        if not (name and title):
            continue
        n = name.group(1)
        if n in covered_cc:
            continue
        t = title.group(1)
        base_loc = slug(t.split(" - ")[0])
        if any(w.dir_name.startswith(base_loc + "_") for w in worlds) and " - " in t:
            dir_name = slug(t)
        else:
            dir_name = base_loc
        cc_entries.append(CanvasCycleEntry(name=n, dir_name=dir_name, title=t))

    return worlds, cc_entries


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Fetch scene lists and print the conversion plan without downloading or converting.",
    )
    args = parser.parse_args(argv)

    repo_root = Path(__file__).resolve().parent.parent
    out_root = repo_root / "examples" / "canvascycle"
    source_dir = out_root / "source"

    worlds_js = fetch_text(f"{WORLDS_BASE}/scenes.js")
    cc_js = fetch_text(f"{CC_BASE}/scenes.js")
    worlds, cc_entries = build_plan(worlds_js, cc_js)

    if args.dry_run:
        for w in worlds:
            print(f"WORLD\t{w.name}\t{w.month}\t{w.scpt}\t{w.dir_name}\t{w.title}\t{';'.join(w.remaps)}")
        for c in cc_entries:
            print(f"CC\t{c.name}\t{c.dir_name}\t{c.title}")
        return 0

    subprocess.run(
        ["cargo", "build", "--release", "-p", "cycl", "--quiet"],
        cwd=repo_root,
        check=True,
    )
    cycl_bin = repo_root / "target" / "release" / "cycl"

    source_dir.mkdir(parents=True, exist_ok=True)
    for child in out_root.iterdir():
        if child.is_dir() and child.name != "source":
            shutil.rmtree(child)

    for w in worlds:
        src_file = source_dir / f"{w.name}-{w.month}-{w.scpt}.js"
        download_if_missing(f"{WORLDS_BASE}/cache/{w.name}-{w.month}-{w.scpt}.js", src_file)
        cmd = [
            str(cycl_bin),
            "--quiet",
            "transform",
            str(src_file),
            "--from",
            "worlds",
            "--out",
            str(out_root / w.dir_name),
            "--pack",
            w.dir_name,
            "--title",
            w.title,
            "--overwrite",
        ]
        for remap in w.remaps:
            cmd.extend(["--remap", remap])
        subprocess.run(cmd, check=True)
        print(f"worlds: {w.name} ({w.month}/{w.scpt}) -> pack {w.dir_name}")

    for c in cc_entries:
        src_file = source_dir / f"{c.name}.LBM.json"
        download_if_missing(f"{CC_BASE}/images/{c.name}.LBM.json", src_file)
        subprocess.run(
            [
                str(cycl_bin),
                "--quiet",
                "transform",
                str(src_file),
                "--from",
                "canvascycle",
                "--out",
                str(out_root / c.dir_name),
                "--title",
                c.title,
                "--overwrite",
            ],
            check=True,
        )
        print(f"canvascycle: {c.name} -> scene {c.dir_name}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
