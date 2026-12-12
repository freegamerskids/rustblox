#!/usr/bin/env bash
# Register the rustblox player as this user's roblox-player and roblox handler.
#
# It installs a small wrapper in $XDG_BIN_HOME (default ~/.local/bin) so the
# desktop entry never depends on the caller's PATH, installs the desktop entry
# under $XDG_DATA_HOME/applications, and registers both URI schemes with
# xdg-mime. Nothing is installed system-wide and no root is needed.
#
# Usage:
#   install.sh [--bin PATH] [--prefix DIR] [--dry-run] [--uninstall]
#
#   --bin PATH     Player binary to wrap (default: player from PATH)
#   --prefix DIR   Data prefix for tests; default $XDG_DATA_HOME or
#                  ~/.local/share. The wrapper still goes to $XDG_BIN_HOME.
#   --dry-run      Print the planned paths and commands; change nothing
#   --uninstall    Remove the entry, wrapper and handler registration
#
# This script must not be run by an agent on a shared machine: it changes the
# owner's default URI handler.

set -euo pipefail

bin="${RUSTBLOX_PLAYER_BIN:-player}"
prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
dry_run=0
uninstall=0

usage() {
    sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --bin)
            [ "$#" -ge 2 ] || { echo "error: --bin needs a value" >&2; exit 2; }
            bin="$2"
            shift 2
            ;;
        --prefix)
            [ "$#" -ge 2 ] || { echo "error: --prefix needs a value" >&2; exit 2; }
            prefix="$2"
            shift 2
            ;;
        --dry-run)
            dry_run=1
            shift
            ;;
        --uninstall)
            uninstall=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown option $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
desktop_src="$script_dir/rustblox-player.desktop"
[ -f "$desktop_src" ] || { echo "error: missing $desktop_src" >&2; exit 1; }

bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
wrapper="$bin_dir/rustblox-player"
applications="$prefix/applications"
desktop_dest="$applications/rustblox-player.desktop"

# Quote one word for a POSIX shell wrapper.
shell_quote() {
    printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# Quote one word for a desktop entry Exec line.
desktop_quote() {
    printf '"%s"' "$(printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/`/\\`/g' -e 's/\$/\\$/g')"
}

if [ "$uninstall" = 1 ]; then
    if [ "$dry_run" = 1 ]; then
        echo "would remove $desktop_dest"
        echo "would remove $wrapper"
        echo "would unregister x-scheme-handler/roblox-player and x-scheme-handler/roblox when rustblox-player.desktop is the current handler"
        exit 0
    fi
    rm -f "$desktop_dest" "$wrapper"
    if command -v xdg-mime >/dev/null 2>&1; then
        for scheme in roblox-player roblox; do
            current="$(xdg-mime query default "x-scheme-handler/$scheme" 2>/dev/null || true)"
            if [ "$current" = "rustblox-player.desktop" ]; then
                xdg-mime default "" "x-scheme-handler/$scheme" 2>/dev/null || true
            fi
        done
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$applications" >/dev/null 2>&1 || true
    fi
    echo "uninstalled rustblox player handler"
    exit 0
fi

if ! command -v "$bin" >/dev/null 2>&1; then
    echo "error: player binary '$bin' was not found on PATH (use --bin PATH)" >&2
    exit 1
fi
bin_abs=$(command -v "$bin")
case "$bin_abs" in
    /*) ;;
    *) bin_abs="$(cd "$(dirname "$bin_abs")" && pwd)/$(basename "$bin_abs")" ;;
esac
case "$bin_abs" in
    *$'\n'*|*$'\r'*) echo "error: the binary path contains a line break" >&2; exit 1 ;;
esac
case "$wrapper" in
    *$'\n'*|*$'\r'*) echo "error: the wrapper path contains a line break" >&2; exit 1 ;;
esac

wrapper_line="exec $(shell_quote "$bin_abs") launch \"\$@\""
exec_line="$(desktop_quote "$wrapper") launch %u"
try_exec_line="$wrapper"

if [ "$dry_run" = 1 ]; then
    echo "wrapper: $wrapper"
    echo "desktop: $desktop_dest"
    echo "wrapper command: $wrapper_line"
    echo "desktop Exec: $exec_line"
    echo "register: xdg-mime default rustblox-player.desktop x-scheme-handler/roblox-player"
    echo "register: xdg-mime default rustblox-player.desktop x-scheme-handler/roblox"
    exit 0
fi

mkdir -p "$bin_dir" "$applications"
printf '#!/bin/sh\n%s\n' "$wrapper_line" > "$wrapper"
chmod 0755 "$wrapper"

EXEC_LINE="$exec_line" TRYEXEC_LINE="$try_exec_line" awk '
    /^Exec=/ { print "Exec=" ENVIRON["EXEC_LINE"]; next }
    /^TryExec=/ { print "TryExec=" ENVIRON["TRYEXEC_LINE"]; next }
    { print }
' "$desktop_src" > "$desktop_dest"
chmod 0644 "$desktop_dest"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$applications" >/dev/null 2>&1 || true
fi

if ! command -v xdg-mime >/dev/null 2>&1; then
    echo "error: xdg-mime is required to register the URI handlers" >&2
    exit 1
fi
xdg-mime default rustblox-player.desktop x-scheme-handler/roblox-player
xdg-mime default rustblox-player.desktop x-scheme-handler/roblox

echo "installed wrapper: $wrapper"
echo "installed desktop entry: $desktop_dest"
echo "registered x-scheme-handler/roblox-player and x-scheme-handler/roblox"
