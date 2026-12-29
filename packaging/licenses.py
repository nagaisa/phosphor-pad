#!/usr/bin/env python3
"""Prints the licences of the Rust libraries that end up in Phosphor's programs. Needs cargo."""
import json
import os
import subprocess

TARGET = "x86_64-unknown-linux-gnu"
NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def used(meta):
    """Every package reached from ours without going through dev- or build-dependencies."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo, seen = list(meta["workspace_members"]), set()
    while todo:
        i = todo.pop()
        if i not in seen:
            seen.add(i)
            todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((p for p in meta["packages"] if p["id"] in seen and p["source"]), key=lambda p: (p["name"], p["version"]))


def texts(package):
    """Its licence files, also those of code bundled inside it."""
    for folder, dirs, files in os.walk(os.path.dirname(package["manifest_path"])):
        dirs.sort()
        for f in sorted(files):
            if f.upper().startswith(NAMES) and not f.endswith((".rs", ".py", ".go", ".h", ".c")):
                with open(os.path.join(folder, f), encoding="utf-8", errors="replace") as fh:
                    text = fh.read().strip()
                if text:
                    yield text


def main():
    meta = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET]))
    packages = used(meta)
    print("Phosphor's programs contain these Rust libraries. Their source is on https://crates.io.\n")
    shared = {}
    for p in packages:
        print(f"  {p['name']} {p['version']}  ({p['license'] or 'see below'})")
        found = list(texts(p))
        if not found:
            if "MIT" not in (p["license"] or ""):
                raise SystemExit(f"{p['name']}: no licence text found, and it isn't MIT ({p['license']})")
            found = [f"Copyright (c) {', '.join(p['authors']) or 'the ' + p['name'] + ' authors'}\n\n{MIT}"]
        for t in found:
            who = shared.setdefault(" ".join(t.split()), (t, []))[1]
            if p["name"] not in who:
                who.append(p["name"])
    print("\nThey also contain the Rust standard library, copyright The Rust Project Developers, under MIT or Apache-2.0.")
    for t, who in shared.values():
        print(f"\n{'=' * 100}\n{', '.join(who)}\n{'-' * 100}\n{t}")


main()
