#!/bin/bash
# scripts/test-all.sh [NAME...]
# Everything that tests itself, with one result for each: format, docs, clippy, the tests of all
# crates, and the stories that work real windows of Moss, hidden and muted. Names choose
# some of it, for example "tests", "stories" or "prints song".
# Returns 1 if anything fails. No agent, microphone or plug-in of others takes part.
set -uo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
unset CDPATH
cd "$(dirname "$0")/.." || exit
# The stories share songs, and their folders hold the invitations.
umask 077
out=${CARGO_TARGET_DIR:-target}/test-all
mkdir -p "$out" || exit
out=$(cd "$out" && pwd) || exit
# Settings of a trial by hand must not change what is tested here.
timeout=${MOSS_DRIVE_TIMEOUT:-300}
unset "${!MOSS_@}"
export MOSS_TEST_HIDDEN_EDITOR=1 MOSS_DRIVE_BUILD=0 MOSS_DRIVE_TIMEOUT=$timeout

# Each check has a process group of its own, which ends with this script.
stop() {
    trap '' INT TERM HUP
    local job
    for job in $(jobs -p); do
        kill -TERM -- "-$job" 2>/dev/null && wait "$job"
    done
    exit "$1"
}
trap 'stop 130' INT
trap 'stop 143' TERM
trap 'stop 129' HUP

cargo() { command cargo "$1" --offline --locked "${@:2}"; }

format() { command cargo fmt --all --check; }

docs() { python3 scripts/check-docs.py --self-test && python3 scripts/check-docs.py; }

clippy() {
    cargo clippy --workspace --all-targets -- -D warnings &&
        cargo clippy --workspace --all-targets --features moss/drive -- -D warnings
}

tests() {
    local which=(--workspace --exclude moss-plugin-host --features moss/drive) skip=()
    # Build first, so that the answer of pgrep is still true when the tests begin.
    cargo test "${which[@]}" --no-run || return
    # One test plays a virtual keyboard, which every open Moss hears. 1 means that none is open.
    pgrep -qxi moss
    if [[ $? != 1 ]]; then
        echo "note: left out the virtual MIDI keyboard, because Moss may be open"
        skip=(-- --skip virtual_keyboard)
    fi
    cargo test "${which[@]}" --no-fail-fast ${skip[@]+"${skip[@]}"}
}

host() { cargo test -p moss-plugin-host --no-fail-fast; }

build() {
    cargo build --release -p moss --features drive -p moss-sharing --bin moss --bin moss-server
}

story() {
    local file=scripts/ui-tests/$1.py
    if [[ -f $file ]]; then
        exec scripts/ui-tests/run-two-windows.sh "$out/$1" "$file"
    else
        # Apple's Audio Units are for the story about them.
        MOSS_DRIVE_APPLE_AU=$([[ $1 == au ]] && echo 1 || echo 0) \
            exec scripts/ui-tests/run-one-window.sh "$out/$1" "scripts/ui-tests/$1.txt" --demo --clips 0
    fi
}

passed=0
failed=()
run() {
    local name=$1 start=$SECONDS log=$out/$1.log
    # What an earlier run has left must not count.
    rm -rf "${out:?}/$name" "$log" || exit
    echo "RUN   $name"
    set -m
    if [[ $2 == story ]]; then
        (story "$name"; exit $?) </dev/null >"$log" 2>&1 &
    else
        # Run the check and all its build steps under one deadline.
        python3 -I scripts/run-limited.py "$name" bash -uo pipefail -c \
            "$(declare -f cargo "$name")"$'\n'"$name" </dev/null >"$log" 2>&1 &
    fi
    set +m
    if wait $!; then
        passed=$((passed + 1))
        local count
        count=$(awk '/^test result/ { n += $4 } END { if (n) print ", " n " tests" }' "$log")
        echo "PASS  $name ($((SECONDS - start)) s$count)"
        sed -n 's/^note: left out/      left out/p' "$log"
    else
        failed+=("$name")
        echo "FAIL  $name ($((SECONDS - start)) s), see $log"
        # Of the tests those that failed, of a story how it ended.
        { grep -E '^(error|test .* FAILED|.* panicked at)' "$log" || tail -n 8 "$log"; } |
            head -n 12 | cut -c 1-200 | sed 's/^/      /'
        return 1
    fi
}

checks=(format docs clippy tests host)
stories=()
for file in scripts/ui-tests/*.py scripts/ui-tests/*.txt; do
    [[ -f $file ]] || continue
    name=${file##*/}
    stories+=("${name%.*}")
done
all=("${checks[@]}" "${stories[@]}")

twice() { printf '%s\n' "$@" | sort | uniq -d | head -n 1; }
is_one_of() {
    local one
    for one in "${@:2}"; do [[ $one == "$1" ]] && return; done
    return 1
}

if [[ -f scripts/ui-tests/.py || -f scripts/ui-tests/.txt ]]; then
    echo "Give the story in scripts/ui-tests/ a name." >&2
    exit 2
fi
name=$(twice build stories "${all[@]}")
if [[ -n $name ]]; then
    echo "Two things are called \"$name\". Give the story in scripts/ui-tests/ another name." >&2
    exit 2
fi
if [[ $# == 0 ]]; then
    set -- "${all[@]}"
elif [[ $# == 1 && $1 == stories ]]; then
    set -- "${stories[@]}"
fi
for name; do
    if ! is_one_of "$name" "${all[@]}"; then
        echo "There is no \"$name\". Choose from: ${all[*]}" >&2
        exit 2
    fi
done
name=$(twice "$@")
if [[ -n $name ]]; then
    echo "Give \"$name\" once. A second run would replace what the first one has left." >&2
    exit 2
fi

is_built=
for name; do
    if is_one_of "$name" "${checks[@]}"; then
        run "$name" "$name"
        continue
    fi
    # Never try yesterday's Moss because today's does not build.
    if [[ -z $is_built ]]; then
        if run build build; then is_built=yes; else is_built=no; fi
    fi
    if [[ $is_built == yes ]]; then
        run "$name" story "$name"
    else
        failed+=("$name")
        echo "FAIL  $name (not run)"
    fi
done

echo
if ((${#failed[@]})); then
    echo "$passed passed, ${#failed[@]} failed in $((SECONDS / 60)) min $((SECONDS % 60)) s: ${failed[*]}"
    exit 1
fi
echo "All $passed passed in $((SECONDS / 60)) min $((SECONDS % 60)) s"
