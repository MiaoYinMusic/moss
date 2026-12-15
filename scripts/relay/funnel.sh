# Sent with the installer and uninstaller. An unreadable status must never
# count as a free port. The caller enables pipefail.
# Each phase has one budget. A stalled probe that ignores TERM gets one
# extra second to exit before timeout kills its process group.
deadline=$((SECONDS + 30))
before_deadline() {
    local remaining=$((deadline - SECONDS))
    (( remaining > 0 )) || return 124
    timeout --kill-after=1 "$remaining" "$@" || return $?
    (( SECONDS < deadline )) || return 124
}

funnel_state() {
    before_deadline tailscale funnel status --json | before_deadline python3 -c '
import json, re, sys

config = json.load(sys.stdin)
if not isinstance(config, dict):
    sys.exit("Cannot read Funnel status. Check tailscale funnel status on the host.")

def mapping(name):
    value = config.get(name)
    if value is None:
        return {}
    if not isinstance(value, dict):
        sys.exit("Unexpected Funnel configuration. Check port 8443 on the host.")
    return value

# A foreground rule or a second port can outlive the service too.
def conflicts(value):
    if isinstance(value, list):
        return any(conflicts(child) for child in value)
    if not isinstance(value, dict):
        return False
    return value.get("TCPForward") == "127.0.0.1:18795" or any(
        key == "8443" or key.endswith(":8443") or conflicts(child)
        for key, child in value.items()
    )

tcp = mapping("TCP")
public = mapping("AllowFunnel")
rule = tcp.get("8443")
hosts = [name for name, enabled in public.items() if enabled is not False and name.endswith(":8443")]
host = rule.get("TerminateTLS") if isinstance(rule, dict) else None
if (any(conflicts(child) for key, child in config.items() if key not in ("TCP", "AllowFunnel"))
        or any(conflicts(child) for port, child in tcp.items() if port != "8443")):
    print("occupied")
elif "8443" not in tcp:
    # Tailscale keeps the permission in AllowFunnel after a TCP rule is turned
    # off. Without a rule it forwards nothing.
    print("free")
elif (isinstance(host, str) and re.fullmatch(r"[a-zA-Z0-9.-]+", host)
      and hosts == [host + ":8443"] and public[hosts[0]] is True
      and rule.get("TCPForward") == "127.0.0.1:18795"):
    print(host + ":8443 tcp://127.0.0.1:18795")
else:
    print("occupied")
'
}

marker="$HOME/moss-relay/funnel"

keep_service() {
    echo "Kept the service. Check tailscale funnel status and who owns port 8443 before retrying." >&2
    exit 1
}

check_owner() {
    [[ $1 != free && $1 != occupied && -f $marker && ! -L $marker ]] || keep_service
    printf '%s\n' "$1" | cmp -s - "$marker" || keep_service
}

require_free_port() {
    local current
    current=$(funnel_state) || keep_service
    [[ $current == free ]] || keep_service
}

remove_rule() {
    local current
    current=$(funnel_state) || keep_service
    check_owner "$current"
    tailscale funnel --tls-terminated-tcp=8443 off || keep_service
    require_free_port
    rm -f "$marker"
}
