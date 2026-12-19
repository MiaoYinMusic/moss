#!/bin/bash
# Print the path Cargo chose for the third player in regions.py.
set -euo pipefail
nice -n 10 cargo test --offline --locked --workspace --exclude moss-plugin-host \
    --features moss/drive --test track_renders --no-run --message-format=json-render-diagnostics |
    python3 -c '
import json, sys
paths = []
for line in sys.stdin:
    item = json.loads(line)
    if item.get("executable") and item["target"]["name"] == "track_renders":
        paths.append(item["executable"])
if len(paths) != 1:
    sys.exit("Expected one track_renders test binary.")
print(paths[0])
'
