# Shared by bundle.sh and release.sh.
symbol_uuid() {
    dwarfdump --uuid "$1" | awk '/^UUID: / {print $2, $3}'
}

check_symbols() {
    local program symbols
    program=$(symbol_uuid "$1")
    symbols=$(symbol_uuid "$2")
    if [ -z "$program" ] || [ "$program" != "$symbols" ]; then
        echo "UUID mismatch: $1 ($program) and $2 ($symbols)." >&2
        exit 1
    fi
    # dsymutil can succeed even when the object files are gone.
    if ! otool -l "$2/Contents/Resources/DWARF/${1##*/}" | /usr/bin/grep -w '__debug_line' > /dev/null; then
        echo "$2 has no source line table. Rebuild with debug info." >&2
        exit 1
    fi
    echo "$program"
}

keep_symbols() (
    umask 077
    version=$1
    commit=$2
    app=$3
    root=${MOSS_SYMBOLS_DIR:-"$HOME/Library/Application Support/Moss Releases"}
    outside() {
        case "$1/" in
            /*) ;;
            *) echo "Give MOSS_SYMBOLS_DIR as a full path." >&2; exit 1 ;;
        esac
        case "$1/" in
            "$(pwd -P)/"* | "$PWD/"*) echo "Keep MOSS_SYMBOLS_DIR outside the repository." >&2; exit 1 ;;
        esac
    }
    # Before anything is made there, and again once links are resolved.
    outside "$root"
    mkdir -p "$root"
    root=$(cd "$root" && pwd -P)
    outside "$root"

    folder="$root/$version-${commit:0:7}"
    if [ -e "$folder" ]; then
        # A previous publish attempt may have failed after saving its symbols.
        folder=$(mktemp -d "$folder.XXXXXX")
    else
        mkdir "$folder"
    fi
    printf 'Version: %s\nCommit: %s\n' "$version" "$commit" > "$folder/build.txt"
    for name in moss moss-server; do
        symbols="$folder/$name.dSYM"
        /bin/cp -R "target/$name.dSYM" "$symbols"
        uuid=$(check_symbols "$app/Contents/MacOS/$name" "$symbols")
        printf '%s: %s\n' "$name" "$uuid" >> "$folder/build.txt"
    done
    echo "Saved private symbols in $folder"
)
