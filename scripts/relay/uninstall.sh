#!/bin/bash
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 || ! $1 =~ ^[[:alnum:]_][[:alnum:]_.@-]*$ ||
      ( $# == 2 && $2 != --delete-data ) ]]; then
    echo "Usage: $0 <ssh-host> [--delete-data]" >&2
    exit 2
fi

cd "$(dirname "$0")"
{
    cat funnel.sh
    cat <<'REMOTE'
set -euo pipefail
state=$(funnel_state) || keep_service
if [[ $state != free ]]; then remove_rule; fi
rm -f "$marker"

unit="$HOME/.config/systemd/user/moss-relay.service"
if [[ -f $unit ]]; then
    systemctl --user disable --now moss-relay.service
    rm -f "$unit"
    systemctl --user daemon-reload
fi
rm -f "$HOME/moss-relay/bin/moss-server" "$HOME/moss-relay/bin/moss-server.previous"
if [[ ${1:-} == --delete-data ]]; then
    rm -rf "$HOME/moss-relay/data"
    rm -f "$HOME/moss-relay/key"
    echo "Deleted the server projects and creation key."
else
    echo "Kept ~/moss-relay/data and ~/moss-relay/key."
fi
REMOTE
} | ssh "$1" bash -s -- "${2:-}"
