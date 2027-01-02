#!/usr/bin/env python3
"""Adds the Rust crates built into the app to the built UI's third-party-licenses.json, which the
app shows under Settings > About > Open source licenses."""

import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "ui/apps/web/dist/third-party-licenses.json"
SPDX = ROOT / "ui/third-party-licenses/spdx/v3.28.0"
# One list serves every system Zerux ships for.
TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"]
NOTICE = re.compile(r"^(third-party-)?(licen[cs]e|copying|copyright|notice|unlicense)", re.I)


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def notice(package):
    folder = Path(package["manifest_path"]).parent
    files = sorted(file for file in folder.iterdir() if file.is_file() and NOTICE.match(file.name))
    if files:
        return "\n\n".join(file.read_text(errors="replace").strip() for file in files)
    # The crate ships no license file: its authors, and the text of the licenses it names.
    names = [name for name in re.split(r"\s+(?:OR|AND|WITH)\s+|[/()\s]+", package["license"] or "") if name]
    texts = []
    for name in names:
        template = SPDX / f"{name}.json"
        if template.exists():
            texts.append(json.loads(template.read_text())["licenseText"].strip())
    authors = ", ".join(package["authors"])
    head = f"{package['name']} {package['version']}\n" + (f"Copyright (c) {authors}\n" if authors else "") + f"License: {package['license']}"
    return "\n\n".join([head, *texts])


built = set()
for target in TARGETS:
    tree = cargo("tree", "-p", "zerux-app", "-e", "normal", "--target", target, "--prefix", "none", "-f", "{p}")
    built |= {tuple(line.split()[:2]) for line in tree.splitlines() if line}
manifest = json.loads(MANIFEST.read_text())
manifest["entries"] = [entry for entry in manifest["entries"] if entry["bundles"] != ["rust"]]
for package in json.loads(cargo("metadata", "--format-version", "1", "--locked"))["packages"]:
    # A package of this repository is Zerux itself, unless it is a copy of someone else's.
    own = package["source"] is None and package["name"] != "tinyasr"
    if own or (package["name"], f"v{package['version']}") not in built:
        continue
    url = package["repository"] or f"https://crates.io/crates/{package['name']}"
    manifest["entries"].append({
        "bundles": ["rust"],
        "kind": "package",
        "license": package["license"] or "See notice",
        "name": package["name"],
        "noticeText": notice(package),
        "sourceUrl": url if url.startswith("http") else None,
        "version": package["version"],
    })
MANIFEST.write_text(json.dumps(manifest))
print(f"licenses: {len(manifest['entries'])} entries")
