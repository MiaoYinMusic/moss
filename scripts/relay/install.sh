#!/bin/bash
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 || ! $1 =~ ^[[:alnum:]_][[:alnum:]_.@-]*$ ||
      ( $# == 2 && $2 != --funnel ) ]]; then
    echo "Usage: $0 <ssh-host> [--funnel]" >&2
    exit 2
fi

cd "$(dirname "$0")"
# Send the unit and the installer over one connection. No key crosses it.
{
    printf 'unit=%q\n' "$(cat moss-relay.service)"
    cat funnel.sh
    cat <<'REMOTE'
set -euo pipefail
umask 077
base="$HOME/moss-relay"
mkdir -p "$base/bin" "$base/data" "$HOME/.config/systemd/user"
chmod 700 "$base" "$base/data"
server="$base/bin/moss-server"
if [[ ! -x $server ]]; then
    echo "Run scripts/relay/build-linux.sh for this host first." >&2
    exit 1
fi
# With no arguments moss-server prints its usage and exits with status 1.
server_usage() {
    before_deadline "$server" 2>&1 || [[ $? == 1 ]]
}
has_isolation() {
    grep -Fxq 'On Linux, Moss isolates the server with Landlock and seccomp before starting any threads.' <<< "$1"
}
if ! usage=$(server_usage) || [[ $usage != *--key-file* || $usage != *--check* || $usage != *--direct* ]]; then
    echo "Build a version of moss-server with --key-file, --check and --direct support before installing." >&2
    exit 1
fi
if ! has_isolation "$usage"; then
    echo "Build moss-server with Landlock and seccomp isolation before installing." >&2
    exit 1
fi

key="$base/key"
tmp=
backup=
updating=false
cleanup() {
    if [[ -n $tmp ]]; then rm -f "$tmp"; fi
    if [[ -n $backup ]]; then
        if $updating; then
            echo "Update interrupted. Check the previous server files in $backup." >&2
        else
            rm -rf "$backup"
        fi
    fi
}
trap cleanup EXIT
if [[ ! -e $key && ! -L $key ]]; then
    tmp=$(mktemp "$base/key.XXXXXXXX")
    openssl rand -hex 32 | tr -d '\n' > "$tmp"
    ln "$tmp" "$key"
fi
if [[ ! -f $key || -L $key || $(wc -c < "$key") -gt 65 ]] || ! grep -Eqx '[0-9a-fA-F]{64}' "$key"; then
    echo "Restore ~/moss-relay/key from backup. It must contain 64 hex digits." >&2
    exit 1
fi
chmod 600 "$key"

listener_pid() {
    local pid sockets child
    pid=$(before_deadline systemctl --user show -p MainPID --value moss-relay.service) || return 1
    [[ $pid =~ ^[1-9][0-9]*$ ]] || return 1
    # After rollback the restored unit may still use a single process.
    child=$pid
    if grep -Eq '^ExecStart=.* --direct( |$)' "$service"; then
        child=$(before_deadline cat "/proc/$pid/task/$pid/children") || return 1
        [[ $child =~ ^([1-9][0-9]*)[[:space:]]*$ ]] || return 1
        child=${BASH_REMATCH[1]}
        [[ /proc/$child/exe -ef /proc/$pid/exe ]] || return 1
    fi
    sockets=$(before_deadline ss -H -ltnp) || return 1
    # Reject a second listener on this port (including IPv6), or a different
    # process occupying loopback while the service is restarting.
    before_deadline awk -v pid="$pid" -v child="$child" '
        /:18795[[:space:]]/ {
            if ($4 != "127.0.0.1:18795" || !index($0, "pid=" child ",")) exit 1
            count++
            next
        }
        index($0, "pid=" pid ",") || index($0, "pid=" child ",") {
            if (child == pid || $4 !~ /^127[.]0[.]0[.]1:[0-9]+$/) exit 1
        }
        END { if (count != 1) exit 1 }
    ' <<< "$sockets" || return 1
    echo "$pid $child"
}

wait_for_server() {
    deadline=$((SECONDS + 30))
    while (( SECONDS < deadline )); do
        # Check the protocol as well as the listener's owner before publishing.
        if ready_pid=$(listener_pid) && before_deadline "$server" --check 127.0.0.1:18795; then
            return 0
        fi
        (( SECONDS < deadline )) || break
        sleep 1
    done
    return 1
}

verify_listener() {
    if $public; then
        require_free_port
        [[ ! -e $marker && ! -L $marker ]] || keep_service
    fi
    [[ $(listener_pid) == "$ready_pid" ]]
}

publish() {
    local current record
    tailscale funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795
    deadline=$((SECONDS + 30))
    current=$(funnel_state)
    if [[ $current == free || $current == occupied || ( $state != free && $current != "$state" ) ]]; then
        echo "Check the Funnel hostname and forwarding target on 8443. Kept the service running." >&2
        exit 1
    fi
    record=$(mktemp "$base/funnel.XXXXXXXX")
    printf '%s\n' "$current" > "$record"
    [[ ! -e $marker && ! -L $marker ]] || keep_service
    mv -f "$record" "$marker"
    echo "Funnel forwards $current."
}

state=$(funnel_state) || keep_service
if [[ $state != free ]]; then check_owner "$state"; fi
public=false
if [[ $state != free || ${1:-} == --funnel ]]; then public=true; fi
user=$(before_deadline id -un)
if $public; then
    if ! linger=$(before_deadline loginctl show-user "$user" -p Linger --value) || [[ $linger != yes ]]; then
        echo "Kept the current service and Funnel settings. Run loginctl enable-linger $user on the server, then rerun the installer with --funnel." >&2
        exit 1
    fi
fi
service="$HOME/.config/systemd/user/moss-relay.service"
active=false
if before_deadline systemctl --user is-active --quiet moss-relay.service; then
    active=true
else
    # systemctl distinguishes inactive (3) and not yet installed (4).
    case $? in
        3|4) ;;
        *) keep_service ;;
    esac
fi
previous="$server.previous"
if [[ $state != free ]] && $active; then
    # Prefer the executable that is actually serving this project.
    pid=$(before_deadline systemctl --user show -p MainPID --value moss-relay.service)
    [[ $pid =~ ^[1-9][0-9]*$ ]] || keep_service
    backup=$(mktemp -d "$base/rollback.XXXXXXXX")
    install -m 755 "/proc/$pid/exe" "$backup/server"
elif [[ -x $previous && -f $service ]]; then
    # The service may have been stopped to back up its data before building.
    backup=$(mktemp -d "$base/rollback.XXXXXXXX")
    install -m 755 "$previous" "$backup/server"
fi
if [[ -n $backup ]]; then install -m 600 "$service" "$backup/unit"; fi
if [[ $state != free ]]; then
    remove_rule
elif [[ -f $marker || -L $marker ]]; then
    # A rule removed by hand no longer belongs to this installer.
    rm -f "$marker"
fi

updating=true
printf '%s\n' "$unit" > "$service"
systemctl --user daemon-reload
systemctl --user enable moss-relay.service
deadline=$((SECONDS + 30))
require_free_port
action=start
if $active; then action=restart; fi
if ! systemctl --user "$action" moss-relay.service || ! wait_for_server || ! verify_listener; then
    deadline=$((SECONDS + 30))
    require_free_port
    if [[ -n $backup ]]; then
        mv -f "$backup/server" "$server"
        mv -f "$backup/unit" "$service"
        updating=false
        systemctl --user daemon-reload
        require_free_port
        # Older servers interpret --check as a data folder.
        if usage=$(server_usage) && [[ $usage == *--check* ]] &&
                systemctl --user restart moss-relay.service && wait_for_server && verify_listener; then
            if $public && ! has_isolation "$usage"; then
                rm -f "$previous"
                echo "Update failed. Restored the previous server on loopback only. Funnel remains off because this build does not advertise Landlock and seccomp isolation. Rebuild before publishing." >&2
                exit 1
            fi
            if $public; then publish; fi
            rm -f "$previous"
            echo "Update failed. Restored the previous Moss server. Check the new build." >&2
            exit 1
        fi
    fi
    deadline=$((SECONDS + 30))
    require_free_port
    echo "Moss did not pass the check on 127.0.0.1:18795. Funnel remains off. Check ss -ltnp and journalctl --user -u moss-relay.service." >&2
    systemctl --user stop moss-relay.service
    exit 1
fi
if $public; then publish; fi
updating=false
rm -f "$previous"
echo "Moss is ready on 127.0.0.1:18795."
if ! $public; then
    echo "To keep it running after logout, run on the server: loginctl enable-linger $user"
fi

REMOTE
} | ssh "$1" bash -s -- "${2:-}"
printf "To view the key privately, run: ssh %s 'cat ~/moss-relay/key; echo'\n" "$1"
