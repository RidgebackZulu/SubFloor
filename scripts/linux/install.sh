#!/usr/bin/env bash
# Builds SubFloor for Linux and installs it for the current user, with a launcher entry.
# Made for Omarchy (Arch + Hyprland) and works on other Arch-based systems; on other distributions
# install the packages listed below by hand and run it with --no-deps.
#
#   scripts/linux/install.sh                 build and install into ~/.local
#   scripts/linux/install.sh --with-sdrplay  also install SDRplay's API and service (for an RSP)
#   scripts/linux/install.sh --help          all options
set -euo pipefail

SDRPLAY_API_VERSION="3.15.2"
SDRPLAY_API_URL="https://www.sdrplay.com/software/SDRplay_RSP_API-Linux-${SDRPLAY_API_VERSION}.run"

prefix="${HOME}/.local"
with_sdrplay=0
install_deps=1

usage() {
    cat <<EOF
Usage: scripts/linux/install.sh [options]

  --prefix DIR      Install under DIR (default ~/.local): DIR/bin/subfloor, DIR/lib/subfloor
  --with-sdrplay    Download and run SDRplay's own API installer (asks you to accept its licence),
                    then enable its sdrplay service. Needed for an RSP; without it SubFloor runs
                    on its demo signal and IQ recordings.
  --no-deps         Do not install packages with pacman (or an AUR helper)
  -h, --help        This help

Packages used: swift (6.0 or later), flac, ffmpeg (Apple Lossless and other formats), libpulse
(audio through PipeWire), and a Chromium-family browser for the window (Omarchy ships Chromium).
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix) prefix="${2:?--prefix needs a directory}"; shift 2 ;;
        --prefix=*) prefix="${1#*=}"; shift ;;
        --with-sdrplay) with_sdrplay=1; shift ;;
        --no-deps) install_deps=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "install.sh: unknown option $1" >&2; usage >&2; exit 2 ;;
    esac
done

say()  { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m==> %s\033[0m\n' "$*" >&2; }
die()  { printf '\033[1;31m==> %s\033[0m\n' "$*" >&2; exit 1; }

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[[ -f "$repo/Package.swift" && -d "$repo/Sources/SubFloorLinux" ]] || die "Run this from a SubFloor checkout."
[[ "$(id -u)" -ne 0 ]] || warn "Running as root installs SubFloor for root only; run it as yourself instead."

case "$(uname -m)" in
    x86_64|aarch64) ;;
    *) die "SubFloor for Linux needs x86_64 or aarch64 (this is $(uname -m))." ;;
esac

# MARK: Packages

aur_helper() {
    for h in yay paru; do command -v "$h" >/dev/null 2>&1 && { echo "$h"; return; }; done
}

swift_ok() {
    command -v swift >/dev/null 2>&1 || return 1
    local v
    v="$(swift --version 2>/dev/null | sed -n 's/.*Swift version \([0-9]*\)\.\([0-9]*\).*/\1 \2/p' | head -n1)"
    [[ -n "$v" ]] || return 1
    read -r major minor <<<"$v"
    (( major > 6 || (major == 6 && minor >= 0) ))
}

if (( install_deps )); then
    if command -v pacman >/dev/null 2>&1; then
        say "Installing packages with pacman (flac, ffmpeg, libpulse, libusb)"
        # libusb: the SDRplay API service needs it.
        sudo pacman -S --needed --noconfirm flac ffmpeg libpulse libusb
        if ! swift_ok; then
            if pacman -Si swift-language >/dev/null 2>&1; then
                say "Installing Swift (swift-language)"
                sudo pacman -S --needed --noconfirm swift-language
            elif helper="$(aur_helper)" && [[ -n "$helper" ]]; then
                say "Installing Swift from the AUR (swift-bin) with $helper"
                "$helper" -S --needed --noconfirm swift-bin
            fi
        fi
    else
        warn "No pacman here: install swift (6.0+), flac, ffmpeg and libpulse yourself."
    fi
fi
swift_ok || die "Swift 6.0 or later is needed: install swift-bin from the AUR (yay -S swift-bin), or the toolchain from swift.org/install, then run this again."

# MARK: SDRplay API

header="/usr/local/include/sdrplay_api.h"
if (( with_sdrplay )) && [[ ! -f "$header" ]]; then
    say "Downloading SDRplay's API ${SDRPLAY_API_VERSION} installer"
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    curl -fL --proto '=https' -o "$tmp/sdrplay_api.run" "$SDRPLAY_API_URL" \
        || die "Could not download $SDRPLAY_API_URL; get the Linux API from sdrplay.com/api and run it, then run this again."
    # SDRplay's installer asks dpkg (Debian's) for the architecture name and gives up without it.
    # Arch has no dpkg, so give it one that answers just that question.
    mkdir -p "$tmp/bin"
    if ! command -v dpkg >/dev/null 2>&1; then
        case "$(uname -m)" in x86_64) deb_arch=amd64 ;; aarch64) deb_arch=arm64 ;; esac
        printf '#!/bin/sh\n[ "$1" = --print-architecture ] && { echo %s; exit 0; }\nexit 1\n' "$deb_arch" > "$tmp/bin/dpkg"
        chmod +x "$tmp/bin/dpkg"
    fi
    say "Running SDRplay's installer (read and accept its licence; it asks for sudo)"
    (cd "$tmp" && PATH="$PATH:$tmp/bin" sh ./sdrplay_api.run) || true
    [[ -f "$header" ]] || die "SDRplay's API was not installed (see its messages above). Run this again to retry, or leave out --with-sdrplay to install SubFloor without RSP support."
fi
if [[ -f "$header" ]]; then
    if command -v systemctl >/dev/null 2>&1 && systemctl list-unit-files sdrplay.service >/dev/null 2>&1; then
        if ! systemctl is-enabled --quiet sdrplay.service 2>/dev/null || ! systemctl is-active --quiet sdrplay.service 2>/dev/null; then
            say "Enabling and starting the SDRplay API service"
            sudo systemctl enable --now sdrplay.service || warn "Start it later with: sudo systemctl enable --now sdrplay"
        fi
    fi
    sdrplay="with SDRplay support"
    scratch="$repo/.build/linux-sdrplay"
else
    sdrplay="without SDRplay support (run with --with-sdrplay to add it)"
    scratch="$repo/.build/linux"
fi

# MARK: Build
# A separate build folder with and without the SDRplay API: SwiftPM keeps a build plan until
# Package.swift changes, so it would not notice the API being installed later.

say "Building SubFloor $sdrplay (a few minutes the first time)"
build=(swift build -c release --product subfloor --static-swift-stdlib --manifest-cache none --scratch-path "$scratch")
# Newer Swift releases build with swift-build by default, which lays out its products differently;
# ask for SwiftPM's own build system where it can be chosen.
if (cd "$repo" && swift build --help 2>&1) | grep -q -- '--build-system'; then
    build+=(--build-system native)
fi
(cd "$repo" && "${build[@]}")
bin="$(cd "$repo" && "${build[@]}" --show-bin-path 2>/dev/null || true)"
exe="$bin/subfloor"
if [[ ! -x "$exe" ]]; then
    # Wherever this Swift put it: the newest executable named subfloor in the build folder.
    exe="$(find "$scratch" -type f -name subfloor -perm -u+x -printf '%T@ %p\n' 2>/dev/null | sort -rn | head -n1 | cut -d' ' -f2-)"
fi
[[ -n "$exe" && -x "$exe" ]] || die "The build finished but no subfloor executable was found under $scratch."

# MARK: Install

lib="$prefix/lib/subfloor"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
say "Installing into $lib"
mkdir -p "$lib" "$prefix/bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 "$exe" "$lib/subfloor.new" && mv -f "$lib/subfloor.new" "$lib/subfloor"
rm -rf "$lib/SubFloor_SubFloorLinux.resources"
# The UI's files, straight from the source tree (the build only copies them).
mkdir -p "$lib/SubFloor_SubFloorLinux.resources"
cp -R "$repo/Sources/SubFloorLinux/Web" "$lib/SubFloor_SubFloorLinux.resources/Web"
ln -sfn "$lib/subfloor" "$prefix/bin/subfloor"
install -m 644 "$repo/Sources/SubFloorLinux/Web/icon.svg" "$data/icons/hicolor/scalable/apps/subfloor.svg"

cat > "$data/applications/subfloor.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=SubFloor
GenericName=SDR Receiver
Comment=SDRplay receiver: waterfall, decoders and lossless recording
Exec=$prefix/bin/subfloor
Icon=subfloor
Terminal=false
Categories=AudioVideo;Audio;Network;HamRadio;
Keywords=sdr;radio;sdrplay;rsp;waterfall;ham;cw;ft8;
StartupNotify=false
EOF
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$data/icons/hicolor" 2>/dev/null || true

say "SubFloor $("$lib/subfloor" --version | sed 's/^SubFloor //') is installed $sdrplay."
echo "    Launch it from the app launcher (Super + Space on Omarchy), or run: subfloor"
case ":$PATH:" in
    *":$prefix/bin:"*) ;;
    *) warn "$prefix/bin is not on your PATH; add it, or run $prefix/bin/subfloor" ;;
esac
command -v flac >/dev/null 2>&1 || warn "flac is not installed: audio recordings will be saved as WAV."
