#!/usr/bin/env bash
# Removes what linux/install.sh installed (and the earlier web version, if it is still there).
# Settings and bookmarks stay unless you pass --purge; recordings are never removed. SDRplay's API
# is left alone: its installer put it there, and other programs may use it.
set -euo pipefail

prefix="${HOME}/.local"
purge=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix) prefix="${2:?--prefix needs a directory}"; shift 2 ;;
        --purge) purge=1; shift ;;
        -h|--help) echo "Usage: linux/uninstall.sh [--prefix DIR] [--purge]"; exit 0 ;;
        *) echo "uninstall.sh: unknown option $1" >&2; exit 2 ;;
    esac
done

data="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}/subfloor"

pkill -x subfloor 2>/dev/null && sleep 1 || true
rm -rf "$prefix/lib/subfloor"
rm -f "$prefix/bin/subfloor" "$prefix/bin/subfloor-native"
rm -f "$data/applications/subfloor.desktop" "$data/applications/subfloor-native.desktop" "$data/icons/hicolor/scalable/apps/subfloor.svg"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true

if (( purge )); then
    rm -rf "$config"
    echo "SubFloor, its settings and its bookmarks are removed. Recordings are kept."
else
    echo "SubFloor is removed. Settings and bookmarks are kept in $config (--purge removes them)."
fi
