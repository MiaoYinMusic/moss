#!/bin/bash
# Print Moss frames from a macOS crash report.
set -euo pipefail
[ "$#" = 1 ] || { echo "usage: scripts/symbolicate.sh REPORT" >&2; exit 1; }
export MOSS_SYMBOLS_DIR=${MOSS_SYMBOLS_DIR:-"$HOME/Library/Application Support/Moss Releases"}
/usr/bin/python3 - "$1" <<'PY'
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from uuid import UUID


def ips(text):
    # Some reports start with a separate JSON object describing the incident.
    report, end = json.JSONDecoder().raw_decode(text)
    if text[end:].strip():
        report = json.loads(text[end:])
    images = report["usedImages"]
    for thread, data in enumerate(report["threads"]):
        for index, frame in enumerate(data.get("frames", [])):
            image_index = frame.get("imageIndex")
            if image_index is None or not 0 <= image_index < len(images):
                continue
            image = images[image_index]
            name = image.get("name") or Path(image.get("path", "")).name
            name = name.lower()
            if name in ("moss", "moss-server") and "imageOffset" in frame:
                if not image.get("uuid"):
                    sys.exit(f"No UUID for {name} in this report.")
                yield name, UUID(image["uuid"]), thread, index, frame["imageOffset"]


def legacy(text):
    images = []
    for match in re.finditer(
        r"^\s*(0x[\da-f]+)\s*-\s*(0x[\da-f]+).*?<([\da-f-]+)>\s+.*?/(moss|moss-server)\s*$",
        text, re.M | re.I
    ):
        start, end, uuid, name = match.groups()
        images.append((int(start, 16), int(end, 16), name.lower(), UUID(uuid)))
    thread = "?"
    for line in text.splitlines():
        header = re.match(r"Thread (\d+)", line)
        if header:
            thread = header[1]
        frame = re.match(r"\s*(\d+)\s+\S+\s+(0x[\da-fA-F]+)", line)
        if frame:
            address = int(frame[2], 16)
            for start, end, name, uuid in images:
                if start <= address <= end:
                    yield name, uuid, thread, frame[1], address - start


def lookup(name, uuid):
    root = Path(os.environ["MOSS_SYMBOLS_DIR"])
    for dsym in sorted(root.glob(f"*/{name}.dSYM")):
        # keep_symbols writes this line only after checking the copy, so a copy that was
        # cut short by a failed release is never used.
        build = dsym.parent / "build.txt"
        checked = build.read_text() if build.is_file() else ""
        if f"{name}: {str(uuid).upper()} " not in checked:
            continue
        dwarf = dsym / "Contents/Resources/DWARF" / name
        result = subprocess.run(["dwarfdump", "--uuid", dwarf], text=True, stdout=subprocess.PIPE)
        for found, arch in re.findall(r"UUID: (\S+) \(([^)]+)\)", result.stdout):
            if UUID(found) == uuid:
                return dwarf, arch
    sys.exit(f"No symbols for {name} UUID {uuid} in {root}")


try:
    text = Path(sys.argv[1]).read_text().lstrip()
    frames = list(ips(text) if text.startswith("{") else legacy(text))
except (OSError, ValueError, KeyError, TypeError) as error:
    sys.exit(f"Cannot read crash report: {error}")
groups = {}
for name, uuid, thread, index, offset in frames:
    groups.setdefault((name, uuid), []).append((thread, index, hex(offset)))
if not groups:
    sys.exit("No Moss frames in this report.")
for (name, uuid), rows in groups.items():
    dwarf, arch = lookup(name, uuid)
    command = ["atos", "-o", dwarf, "-arch", arch, "-fullPath", "-offset"]
    lines = subprocess.check_output(command + [row[2] for row in rows], text=True)
    for (thread, index, _), line in zip(rows, lines.splitlines()):
        print(f"Thread {thread} frame {index} {name}: {line}")
PY
