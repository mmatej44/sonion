#!/usr/bin/env python3
"""Prints the terms of everything that ends up inside the program.

    packaging/licenses.py x86_64-pc-windows-gnu >licenses.txt

Takes the texts from the packages themselves, and prints the ones that say the same only once.
"""

import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAMES = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense)", re.IGNORECASE)
# Where the authors leave the choice, the shortest one will do.
PREFERRED = ["mit", "isc", "zlib", "bsd", "0bsd", "apache"]


def packages(target):
    """The packages that are compiled into the program, without those that only help to build it."""
    command = ["cargo", "metadata", "--locked", "--format-version=1", f"--filter-platform={target}"]
    data = json.loads(subprocess.check_output(command, cwd=ROOT))
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    known = {package["id"]: package for package in data["packages"]}
    found, waiting = set(), [data["resolve"]["root"]]
    while waiting:
        this = waiting.pop()
        if this in found:
            continue
        found.add(this)
        for dependency in nodes[this]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                waiting.append(dependency["pkg"])
    found.remove(data["resolve"]["root"])
    return sorted((known[this] for this in found), key=lambda package: package["name"])


def texts(package):
    folder = Path(package["manifest_path"]).parent
    files = sorted(file for file in folder.iterdir() if file.is_file() and NAMES.search(file.name))
    terms = package["license"] or ""
    if len(files) > 1 and re.search(r" OR |/", terms) and " AND " not in terms:
        for name in PREFERRED:
            chosen = [file for file in files if name in file.name.lower()]
            if chosen:
                files = chosen
                break
    return [file.read_text(encoding="utf-8", errors="replace").strip() for file in files]


def main():
    target = sys.argv[1]
    users, wording, silent = defaultdict(list), {}, []
    for package in packages(target):
        name = f"{package['name']} {package['version']}"
        found = texts(package)
        for text in found:
            key = re.sub(r"\W+", " ", text).lower()
            users[key].append(name)
            wording.setdefault(key, text)
        if not found:
            silent.append(f"{name}: {package['license']}, {package['repository'] or 'no address'}")

    line = "=" * 80
    print("The terms of sonion, and of the work of many others that is in it.\n")
    for title, file in [
        ("sonion", "LICENSE"),
        ("Manrope and Space Grotesk, the typefaces", "assets/fonts/LICENSE.txt"),
        ("Lucide, the icons", "assets/icons/LICENSE"),
    ]:
        print(f"{line}\n{title}\n{line}\n\n{(ROOT / file).read_text(encoding='utf-8').strip()}\n")
    for key, names in sorted(users.items(), key=lambda item: item[1][0]):
        print(f"{line}\n{', '.join(names)}\n{line}\n\n{wording[key]}\n")
    if silent:
        print(f"{line}\nThese name their terms, but come without the text\n{line}\n")
        print("\n".join(silent))


main()
