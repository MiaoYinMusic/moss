#!/usr/bin/env python3
"""Regenerate THIRD_PARTY_NOTICES.md from the locked, locally cached macOS build."""

import argparse
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-apple-darwin"
VENDOR = ROOT / "crates/time-stretch/vendor"


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--offline", *args, "--locked"], cwd=ROOT, text=True
    )


def build_crates():
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
    # Metadata unifies features from dev-dependencies, including GPUI test support.
    # Ask Cargo which packages are actually built, including build scripts and macros.
    tree = cargo("tree", "-p", "moss", "--target", TARGET, "--edges", "normal,build",
                 "--prefix", "none", "--format", "{p}")
    keys = {tuple(line.split()[:2]) for line in tree.splitlines()}
    crates = []
    for package in metadata["packages"]:
        key = (package["name"], "v" + package["version"])
        if key not in keys:
            continue
        keys.remove(key)
        if package["id"] not in metadata["workspace_members"]:
            crates.append(package)
    if keys or not crates:
        raise SystemExit(f"Check cargo tree against cargo metadata. Unmatched packages: {sorted(keys)}")
    return sorted(crates, key=lambda p: (p["name"], p["version"]))


def read(path):
    text = path.read_text(encoding="utf-8-sig")
    if not text.strip():
        raise SystemExit(f"Check the empty notice in {path}")
    return "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")


def source(package):
    return Path(package["manifest_path"]).parent


def licence_files(package):
    root = source(package)
    files = {f for f in root.iterdir() if f.is_file() and f.name.lower().startswith(
        ("license", "licence", "copying", "copyright", "unlicense", "notice", "authors", "patents")
    )}
    if package["name"] in ("iroh", "iroh-relay"):
        files.add(root / "LICENSE-BSD3")
    if package["license_file"]:
        files.add(root / package["license_file"])
    # Include data shipped in the crate, but exclude test fixtures such as fonts.
    files.update((root / "src").rglob("LICENSE*"))
    return sorted(files)


def standard_texts(crates):
    roots = {p["name"]: source(p) for p in crates}
    zlib = read(roots["zune-core"] / "LICENSE-ZLIB")
    return {
        "MIT": read(roots["vst3"] / "LICENSE-MIT"),
        "Apache-2.0": read(roots["cpal"] / "LICENSE"),
        "Zlib": zlib[zlib.index("This software"):],
    }


# AccessKit's source headers refer to LICENSE.chromium, omitted from the crates.
CHROMIUM = """Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * Neither the name of Google Inc. nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""


def fallback(package, standard):
    # Some workspace subcrates omit the upstream project's licence files.
    # Preserve their source notices and distinguish authors from copyright holders.
    headers = set()
    for path in (source(package) / "src").rglob("*.rs"):
        with path.open(encoding="utf-8") as file:
            for line in file:
                if match := re.match(r"\s*(?://|\*) (Copyright .+)", line):
                    headers.add(match[1].rstrip())
    if headers:
        yield "Source notices", "\n".join(sorted(headers))
    if any("Chromium Authors" in line for line in headers):
        yield "Chromium BSD", CHROMIUM
    for name in re.split(r" OR |\s*/\s*", package["license"] or ""):
        if name not in standard:
            raise SystemExit(f"Find the missing {name} licence for {package['name']} before release.")
        yield name, standard[name]


def rust_notices(crates, standard):
    texts = {}
    rows = []
    for package in crates:
        files = licence_files(package)
        notices = [(f.name, read(f)) for f in files]
        # iroh ships the extra Tailscale notice but omits its own MIT/Apache texts.
        standard_needed = not files or package["name"] in ("iroh", "iroh-relay")
        if standard_needed:
            notices.extend(fallback(package, standard))
        links = []
        for label, text in notices:
            number = texts.setdefault(text, len(texts) + 1)
            links.append(f"[{label}](#text-{number})")
        if standard_needed:
            links.insert(0, "Standard texts")
            authors = [author.split("<")[0].strip() for author in package["authors"]]
            if authors:
                links.append("Authors — " + ", ".join(authors))
        name = package["name"]
        version = package["version"]
        licence = package["license"] or "See licence file"
        rows.append(f"| [`{name} {version}`](https://crates.io/crates/{name}/{version}) "
                    f"| {licence} | {', '.join(links)} |")
    yield f"""## Rust dependencies

These {len(crates)} crates are dependencies of the default macOS build of `moss`
for `{TARGET}`, including build dependencies and procedural macros.
Identical texts appear once. “Standard texts” marks packages that omit their
licence files. Those entries use the terms declared in Cargo metadata, with
texts from the local copies of vst3 (MIT), cpal (Apache-2.0) and zune-core (Zlib).
AccessKit also credits Chromium under its BSD licence. Parts of iroh are
derived from Tailscale under the BSD 3-Clause licence (LICENSE-BSD3).

| Crate and version | Declared licence | Notices |
| --- | --- | --- |
""" + "\n".join(rows)
    for text, number in texts.items():
        yield f"### Text {number}\n\n````text\n{text}\n````"


def generate():
    crates = build_crates()
    standard = standard_texts(crates)
    # vst3 0.3.0 includes the generated bindings but omits the SDK's MIT notice.
    sdk = "MIT License\n\nCopyright (c) 2025 Steinberg Media Technologies GmbH\n\n" + standard["MIT"]
    yield """# Third-party notices for Moss

Generated by `python3 scripts/notices.py` from the local Cargo registry and vendored sources."""
    for name, text in [
        ("Signalsmith Stretch 1.3.2", read(VENDOR / "LICENSE.txt")),
        ("Signalsmith Linear", read(VENDOR / "signalsmith-linear/LICENSE.txt")),
        ("Steinberg VST 3 SDK 3.8.0", sdk),
    ]:
        yield f"## {name}\n\n````text\n{text}\n````"
    yield from rust_notices(crates, standard)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "THIRD_PARTY_NOTICES.md")
    output_path = parser.parse_args().output
    output = "\n\n".join(generate()) + "\n"
    output_path.write_text(output, encoding="utf-8")
