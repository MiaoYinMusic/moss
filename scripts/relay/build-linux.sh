#!/bin/bash
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"

usage() {
    echo "Usage: $0 <ssh-host> [--local] | $0 --local" >&2
    exit 2
}

local_build=false
if [[ $# == 1 && $1 == --local ]]; then
    local_build=true
else
    [[ $# -ge 1 && $# -le 2 && $1 =~ ^[[:alnum:]_][[:alnum:]_.@-]*$ ]] || usage
    if [[ $# == 2 ]]; then
        [[ $2 == --local ]] || usage
        local_build=true
    fi
fi

cd "$(dirname "$0")/../.."
root=$PWD
work=$(mktemp -d "${TMPDIR:-/tmp}/moss-build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/crates"
/bin/cp -R crates/sharing crates/sharing-network "$work/crates/"
/bin/cp Cargo.lock rust-toolchain.toml "$work/"
# Both manifests name what they take from the workspace, so a new crate needs no change here.
needed=$(sed -nE 's/^([a-z0-9_-]+)(\.workspace| = \{ workspace) = true.*/\1/p' \
    crates/sharing/Cargo.toml crates/sharing-network/Cargo.toml | sort -u | paste -sd '|' -)
awk -v needed="^($needed)[[:space:]]*=" '
    BEGIN { print "[workspace]\nresolver = \"3\"\nmembers = [\"crates/sharing\", \"crates/sharing-network\"]" }
    /^\[/ { section = $0 }
    section == "[workspace.package]" && !/^#/ { print }
    $0 == "[workspace.dependencies]" { print }
    # An entry can go over several lines, up to the bracket that closes it.
    section == "[workspace.dependencies]" && (open > 0 || $0 ~ needed) {
        print
        sub(/#.*/, "")
        open += gsub(/[[{]/, "") - gsub(/[]}]/, "")
    }
' Cargo.toml > "$work/Cargo.toml"

cd "$work"
# Prune unused packages in the copy, without fetching Windows-only sources.
cargo fetch --offline --target x86_64-unknown-linux-gnu
# Copy just the sparse index entries and cached archives for this lockfile.
# cargo vendor would also require the sources for every Windows target.
registry=${CARGO_HOME:-$HOME/.cargo}/registry
indexes=("$registry"/index/index.crates.io-*)
index=${indexes[0]##*/}
if [[ ! -d ${indexes[0]}/.cache || ${#indexes[@]} != 1 ]]; then
    echo "Use the default Cargo sparse index for crates.io on this Mac." >&2
    exit 1
fi
cache="$work/cargo/registry"
mkdir -p "$cache/index/$index" "$cache/cache/$index"
/bin/cp "$registry/index/$index/config.json" "$cache/index/$index/"
awk -F '"' '
    /^name = / { name = $2 }
    /^version = / { version = $2 }
    /^checksum = / {
        if (NR == FNR) { locked[name,version] = $2; next }
        if (locked[name,version] != $2) {
            print "Check Cargo.lock for " name " " version > "/dev/stderr"
            exit 1
        }
        print name, version
    }
' "$root/Cargo.lock" Cargo.lock | while read -r name version; do
    case ${#name} in
        1|2) dir=${#name} ;;
        3) dir=3/${name:0:1} ;;
        *) dir=${name:0:2}/${name:2:2} ;;
    esac
    mkdir -p "$cache/index/$index/.cache/$dir"
    /bin/cp "$registry/index/$index/.cache/$dir/$name" "$cache/index/$index/.cache/$dir/"
    archive="$registry/cache/$index/$name-$version.crate"
    if [[ -f $archive ]]; then
        /bin/cp "$archive" "$cache/cache/$index/"
    fi
done

if $local_build; then
    export CARGO_HOME="$work/cargo"
    cargo fetch --offline --locked --target x86_64-unknown-linux-gnu
    # test-local.py also needs the UDP endpoints confined to loopback.
    cargo build --offline --locked --release -p moss-sharing --features test-relay --bin moss-server --target-dir "$root/target/relay"
    echo "$root/target/relay/release/moss-server"
    exit 0
fi

channel=$(awk -F '"' '/^channel[[:space:]]*=/ {print $2}' rust-toolchain.toml)
[[ $channel =~ ^[[:alnum:]._-]+$ ]] || { echo "Check channel in rust-toolchain.toml." >&2; exit 1; }
# Bookworm builds against an older glibc than Ubuntu 24.04. Mount only the
# staging directory, never the live projects or key.
COPYFILE_DISABLE=1 tar -czf - . | ssh "$1" "channel=$channel;" '
    set -eu
    umask 077
    # Snap Docker has a private /tmp. Mount a directory under HOME instead.
    mkdir -p "$HOME/moss-relay/bin"
    work=$(mktemp -d "$HOME/moss-relay/build.XXXXXXXX")
    cleanup() { rm -rf "$work"; }
    trap cleanup EXIT
    tar -xzf - -C "$work"
    docker run --rm --network none --user "$(id -u):$(id -g)" \
        -e CARGO_HOME=/work/cargo -e RUSTUP_TOOLCHAIN="$channel" \
        -v "$work:/work" -w /work "rust:${channel}-bookworm" \
        cargo build --offline --locked --release -p moss-sharing --bin moss-server
    server="$HOME/moss-relay/bin/moss-server"
    install -m 755 "$work/target/release/moss-server" "$work/server"
    if ! "$work/server" 2>&1 | grep -q "Landlock and seccomp"; then
        echo "Kept the installed server. The new build does not isolate itself." >&2
        exit 1
    fi
    if [ -x "$server" ] && [ ! -e "$server.previous" ]; then
        install -m 755 "$server" "$work/previous"
        ln "$work/previous" "$server.previous"
    fi
    mv -f "$work/server" "$server"
'
