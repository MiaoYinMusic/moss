#!/bin/bash
# Starts a second Moss next to the first, as another person, to try working
# together on one Mac. Its settings, recent projects and shared data are in a
# folder of its own. The list of plug-ins comes from the first one, so that
# they are not all started again to see what they are.
#
#   scripts/second-moss.sh             after scripts/bundle.sh
#   scripts/second-moss.sh --mute      options of Moss go at the end
set -euo pipefail
cd "$(dirname "$0")/.."
app=target/Moss.app
[ -d "$app" ] || { echo "Run scripts/bundle.sh first."; exit 1; }
first="$HOME/Library/Application Support/Moss"
second="$HOME/Library/Application Support/Moss 2"
mkdir -p "$second"
if [ -f "$first/plugins.cache" ] && [ ! -f "$second/plugins.cache" ]; then
    /bin/cp "$first/plugins.cache" "$second/plugins.cache"
fi
# Otherwise both would have the name of this Mac's user.
[ -f "$second/settings.txt" ] || echo 'me.name = "Second"' > "$second/settings.txt"
open -n "$app" --args --profile "$second" "$@"
