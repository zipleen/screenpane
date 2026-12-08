# SPDX-License-Identifier: AGPL-3.0-or-later
"""Prints the license texts of the Rust crates that are linked into the app (for tools/package.sh)."""
import json
import pathlib
import re
import subprocess

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", "aarch64-unknown-linux-gnu"]))
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

# Normal dependencies only: build scripts and tests are not in the app.
todo = [i for i, p in packages.items() if p["name"] == "screenpane"]
seen = set()
while todo:
    i = todo.pop()
    if i in seen:
        continue
    seen.add(i)
    todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]

for p in sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"])):
    print("=" * 80)
    print(f"{p['name']} {p['version']}: {p['license'] or 'see the text'}\n{p['repository'] or ''}\n")
    root = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in root.iterdir() if re.match(r"(?i)(licen[sc]e|copying|copyright|notice|unlicense)", f.name)]
    files += (root / "fonts").glob("*.txt")  # egui's fonts
    for f in sorted(f for f in files if f.is_file()):
        print(f"--- {f.name}\n{f.read_text(errors='replace').strip()}\n")
