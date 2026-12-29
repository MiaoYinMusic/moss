#!/usr/bin/env bash
# How many tracks Moss plays on this Mac without a drop-out, with plug-ins in many processes.
#
#   scripts/bench-tracks.sh           about 40 minutes, for numbers to compare
#   scripts/bench-tracks.sh --quick   short runs, to see whether it works
#   MINUTES=20 scripts/bench-tracks.sh   begins with what matters most, and stops in time
#
# It plays a real song on the sound card, muted: four notes on every beat of every track. It
# adds tracks until something is late, and takes the middle of three results. A number of tracks
# plays if for 30 seconds no plug-in missed its deadline, no callback took longer than its
# block, and the system reported no overload. The Mac should have nothing else to do. The
# table gets the load average before and after each line, which tells whether that was so.
#
# Kinds of tracks:
#   load:P    our own CLAP test plug-in, which computes for P % of the time of a fast core
#   load:PxN  N of them, one behind the other
#   apple     DLSMusicDevice, AUGraphicEQ, AUMultibandCompressor, AUMatrixReverb, as they start
#   moss      Synth, EQ, Compressor and Reverb of Moss, which run on the audio thread
#   mixed     apple and moss by turns
#   empty     only strips of the mixer
#
# Lines of the table:
#   most      the largest number of tracks that plays, and how that went
#   above     an eighth more tracks, to see what goes wrong first
#   bound     the same plug-ins without Moss: all in one process, on so many threads. Moss
#             cannot do better, and what is missing is the price of its processes and rules
#   bound 75  the same, if it has to be done after 75 % of the time, as Moss demands
#   cost      how many percent of a fast core one track needs
#
# Columns: "place" is whether Moss is the app in front or behind another one, because macOS
# then gives its plug-ins other cores. "fast" and "slow" are how busy those cores are, with
# everything on this Mac, and "on fast" the part of the work of Moss that fast cores did, all in
# percent. "middle" and "worst" are the part of its time that a callback took. "audio" is what the
# audio thread computed itself, and "waits" how long it waited for plug-ins. "late" counts
# the blocks that plug-ins missed, and "by" is how many microseconds later they were done.
# "overloads" were reported by the system, and "too long" took more than all their time. "seen" is
# for how many seconds the tool saw each callback by itself. On a busy Mac it sees only the worst
# of several, so "middle" is too high then.
set -euo pipefail
cd "$(dirname "$0")/.."

[ "$(uname)" = Darwin ] || { echo "Moss hosts plug-ins only on macOS yet." >&2; exit 2; }
rounds=3 seconds=30 minutes=${MINUTES:-40}
[ "${1:-}" = --quick ] && rounds=1 seconds=5
out=${OUT:-target/bench-tracks-$(date +%Y%m%d-%H%M%S).tsv}

echo "Building" >&2
cargo build --release --locked -p moss-project-session --example many_tracks
cargo build --release --locked -p moss-plugin-host --example clap_fixture
tool=${CARGO_TARGET_DIR:-target}/release/examples/many_tracks
mkdir -p "$(dirname "$out")"

pid=
finish() {
    [ -z "$pid" ] || kill "$pid" 2>/dev/null || true
    [ -z "$pid" ] || rm -rf "${TMPDIR:-/tmp}/moss-many-tracks-$pid"
}
trap finish EXIT
trap 'exit 130' INT TERM

load() { sysctl -n vm.loadavg | cut -d' ' -f2; }

# Adds the lines that the tool prints, with the load average before and after. A kind that
# does not work is no reason to lose the others.
run() {
    local before lines; before=$(load); lines=$(mktemp)
    "$tool" --rounds $rounds --seconds $seconds --steps "$steps" "$@" >"$lines" &
    pid=$!
    wait $pid || echo "FAILED: $*" >&2
    pid=
    # The load average looks back for a minute. Moss itself is in the second number.
    sed "s|$|"$'\t'"$before, $(load)|" "$lines" | tee -a "$out"
    rm "$lines"
}

steps=$("$tool" steps)
{
    echo "# $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.perflevel0.logicalcpu) fast and" \
        "$(sysctl -n hw.perflevel1.logicalcpu 2>/dev/null || echo 0) slow cores, macOS $(sw_vers -productVersion)"
    echo "# $rounds rounds of $seconds s, $steps steps are 1 %, $(date '+%Y-%m-%d %H:%M')"
    printf '%s\t' line kind buffer place tracks rounds plug-ins fast slow "on fast" middle worst \
        audio waits late by overloads "too long" seen
    echo "load average"
} | tee "$out"

# What matters most comes first. Each line begins only if it probably ends in time.
begin=$SECONDS longest=0
while read -r what; do
    [ -n "$what" ] || continue
    if ((SECONDS - begin + longest > minutes * 60)); then
        echo "No time left for: $what" >&2
        continue
    fi
    started=$SECONDS
    # shellcheck disable=SC2086 # several words
    run $what </dev/null
    if ((SECONDS - started > longest)); then longest=$((SECONDS - started)); fi
done <<'LIST'
most load:3 256
bound load:3 256
--behind most load:3 256
most apple 256
most moss 256
bound moss 256
most mixed 256
--share 75 bound load:3 256
most load:1 256
most load:10 256
most load:3x4 256
--behind most apple 256
most load:3 128
most load:3 1024
most moss 1024
most moss 128
most apple 128
most apple 1024
bound load:1 256
bound load:10 256
bound load:3 128
bound load:3 1024
most empty 256
LIST
for kind in load:3 apple moss; do run cost $kind 256; done
echo "Saved in $out" >&2
