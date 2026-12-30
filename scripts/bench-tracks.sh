#!/usr/bin/env bash
# How many tracks Moss plays on this Mac without a drop-out, with plug-ins in many processes.
#
#   scripts/bench-tracks.sh           about an hour and a half, for numbers to compare
#   scripts/bench-tracks.sh --quick   short runs, to see whether it works
#   MINUTES=40 scripts/bench-tracks.sh   begins with what matters most, and stops in time
#
# It plays a real song on the sound card, muted: four notes on every beat of every track. It
# adds tracks until something is missing, and takes the middle of three results. A number of
# tracks plays if for 30 seconds every block of every plug-in was heard, no callback took longer
# than its block, and the system reported no overload. The Mac should have nothing else to do:
# then the column "others" shows 30 to 50 on an M4. A block has 128 frames when Moss is new.
#
# Plug-ins tell macOS their deadline, so that it gives them its fast cores: "on fast" is about
# 90 for load:3. If it is far below, that does not work on this Mac. macOS then moves them there
# only when they have much to do, so 30 tracks can lose a block where 60 lose none.
#
# Kinds of tracks:
#   load:P    our own CLAP test plug-in, which computes for P % of the time of a fast core. A
#             slow core of an M4 takes 1.9 times as long for it, but 2.4 times as long for Apple's
#             plug-ins and 3.8 times for Moss's devices
#   load:PxN  N of them, one behind the other
#   apple     DLSMusicDevice, AUGraphicEQ, AUMultibandCompressor, AUMatrixReverb, as they start
#   moss      Synth, EQ, Compressor and Reverb of Moss, which run on the audio thread
#   song      apple and moss by turns, chords that do not all begin together, and
#             AUGraphicEQ and AUMultibandCompressor on the output. No buses, no recorded sound
#   empty     only strips of the mixer
#
# Lines of the table:
#   most      the largest number of tracks that plays, and how that went
#   above     an eighth more tracks, to see what goes wrong first
#   fill      so many tracks would fill all fast cores if there were nothing but the devices,
#             and in the column "rounds" how many percent of a fast core each track needs.
#             Computed from two tracks that play alone in one process. "most" divided by it is
#             what Moss makes of this Mac
#
# Columns: "place" is whether Moss is the app in front or behind another one, because macOS
# then gives its plug-ins other cores. "fast" and "slow" are how busy those cores are, with
# everything on this Mac, and "on fast" the part of the work of Moss that fast cores did, all in
# percent. "middle" and "worst" are the part of its time that a callback took. "audio" is what the
# audio thread computed itself, and "waits" how long it waited for plug-ins. "late" counts
# the blocks of plug-ins that were silent, because they were not done in time, and "by" is how
# many microseconds later they were done. "overloads" were reported by the system, and "too
# long" took more than all their time. "seen" is for how many seconds the tool saw each callback
# by itself. On a busy Mac it sees only the worst of several, so "middle" is too high then.
# "others" is what was computed besides, in percent of one core, by other programs and by macOS
# itself.
set -euo pipefail
cd "$(dirname "$0")/.."

[ "$(uname)" = Darwin ] || { echo "Moss hosts plug-ins only on macOS yet." >&2; exit 2; }
rounds=3 seconds=30 minutes=${MINUTES:-600}
[ "${1:-}" = --quick ] && rounds=1 seconds=5
out=${OUT:-target/bench-tracks-$(date +%Y%m%d-%H%M%S).tsv}

echo "Building" >&2
cargo build --release --locked -p moss-project-session --example many_tracks
cargo build --release --locked -p moss-plugin-host --example clap_fixture
tool=${CARGO_TARGET_DIR:-target}/release/examples/many_tracks
mkdir -p "$(dirname "$out")"

pid=
# The tool removes its folder itself, but not when a signal ends it.
clean() {
    rm -rf "${TMPDIR:-/tmp}/moss-many-tracks-$pid"
    pid=
}
finish() {
    [ -n "$pid" ] || return 0
    kill "$pid" 2>/dev/null || true
    clean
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
    clean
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
        audio waits late by overloads "too long" seen others
    echo "load average"
} | tee "$out"

# What matters most comes first. Each line begins only if it probably ends in time. The fills take
# seconds, and the other lines are read against them.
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
fill load:3 128
fill apple 128
fill moss 128
most song 128
most load:3 128
most apple 128
most moss 128
--behind most song 128
--behind most load:3 128
most song 256
most load:3 256
most apple 256
most moss 256
--behind most load:3 256
most load:1 128
most load:10 128
most load:3x4 128
most load:3 1024
most moss 1024
most empty 128
LIST
echo "Saved in $out" >&2
