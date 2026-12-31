#!/bin/bash
# install.sh OUTDIR | --remove: installs what build.sh has built, only in a virtual Mac for tests.
set -euo pipefail

if [[ $(/usr/sbin/sysctl -n kern.hv_vmm_present 2>/dev/null || true) != 1 ]]; then
    printf 'The test interface can only be installed or removed on a virtual Mac.\n' >&2
    exit 1
fi
if [[ $# -ne 1 || -z $1 ]]; then
    printf 'Usage: %s OUTDIR | --remove\n' "$0" >&2
    exit 2
fi

bundle=/Library/Audio/Plug-Ins/HAL/MossTestInterface.driver
remove=false
interface=
if [[ $1 == --remove ]]; then
    remove=true
    if [[ -x $bundle/Contents/Helpers/interface ]]; then
        # The command has to survive deletion of the bundle it came with.
        work=$(/usr/bin/mktemp -d)
        trap '/bin/rm -rf -- "$work"' EXIT
        /bin/cp -- "$bundle/Contents/Helpers/interface" "$work/interface"
        interface=$work/interface
    fi
else
    out_dir=$(cd -- "$1" && pwd -P)
    source_bundle=$out_dir/MossTestInterface.driver
    interface=$out_dir/interface
    if [[ ! -x $interface || ! -x $source_bundle/Contents/Helpers/interface ]]; then
        printf 'Build the driver and interface command in %s first.\n' "$out_dir" >&2
        exit 1
    fi
    /usr/bin/codesign --verify --strict "$source_bundle"
fi

# Not -v: it wants the password also where single commands need none.
if ! /usr/bin/sudo -n /usr/bin/true; then
    printf 'Installing or removing the test interface requires sudo without a prompt.\n' >&2
    exit 1
fi

/usr/bin/sudo -n /bin/rm -rf -- /Library/Audio/Plug-Ins/HAL/MossTestInterface.driver
if ! $remove; then
    /usr/bin/sudo -n /usr/bin/ditto "$source_bundle" "$bundle"
    /usr/bin/sudo -n /usr/sbin/chown -R root:wheel /Library/Audio/Plug-Ins/HAL/MossTestInterface.driver
fi

old=$(/usr/bin/pgrep -x coreaudiod || true)
if [[ -n $old ]]; then
    /usr/bin/sudo -n /usr/bin/killall coreaudiod
fi

deadline=$((SECONDS + 20))
while (( SECONDS < deadline )); do
    limit=$((deadline - SECONDS))
    if (( limit > 3 )); then
        limit=3
    fi
    if (( limit <= 0 )); then
        break
    fi

    status=0
    if [[ -n $interface ]]; then
        /usr/bin/perl -e 'alarm shift; exec @ARGV or exit 1' "$limit" "$interface" list \
            >/dev/null 2>&1 || status=$?
    else
        # Older bundles lack the helper. A fresh server has no bundle to load.
        /usr/bin/perl -e 'alarm shift; exec @ARGV or exit 1' "$limit" \
            /usr/sbin/system_profiler -detailLevel mini SPAudioDataType \
            >/dev/null 2>&1 || status=$?
        if [[ $status == 0 && ! -e $bundle && ! -L $bundle ]]; then
            status=3
        fi
    fi

    current=$(/usr/bin/pgrep -x coreaudiod || true)
    if [[ -n $current && $current != "$old" ]]; then
        if $remove && [[ $status == 3 ]]; then
            printf 'The test interface driver is gone.\n'
            exit 0
        fi
        if ! $remove && [[ $status == 0 ]]; then
            printf 'The test interface driver is loaded.\n'
            exit 0
        fi
    fi
    /bin/sleep 0.2
done

printf 'Core Audio did not confirm the requested driver state in time.\n' >&2
exit 1
