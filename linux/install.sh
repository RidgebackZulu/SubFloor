#!/usr/bin/env bash
# Builds SubFloor and installs it for you: ~/.local/bin/subfloor, with a launcher entry. The
# earlier Linux version (the web one) and the native preview's files are replaced.
# (For a pacman package instead: cd linux/packaging && makepkg -si)
#
#   linux/install.sh            build and install
#   linux/install.sh --no-deps  skip pacman
set -euo pipefail

prefix="${HOME}/.local"
install_deps=1
while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix) prefix="${2:?--prefix needs a directory}"; shift 2 ;;
        --no-deps) install_deps=0; shift ;;
        -h|--help) sed -n '2,7p' "$0"; exit 0 ;;
        *) echo "install.sh: unknown option $1" >&2; exit 2 ;;
    esac
done

say()  { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m==> %s\033[0m\n' "$*" >&2; }
die()  { printf '\033[1;31m==> %s\033[0m\n' "$*" >&2; exit 1; }

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[[ -f "$here/Cargo.toml" ]] || die "Run this from a SubFloor checkout."

if (( install_deps )) && command -v pacman >/dev/null 2>&1; then
    pkgs=(vulkan-icd-loader fontconfig libxkbcommon wayland libpulse)
    command -v cargo >/dev/null 2>&1 || pkgs+=(rust)
    # A Vulkan driver for each GPU, if none is installed yet (Omarchy normally has them).
    if ! ls /usr/share/vulkan/icd.d/*.json >/dev/null 2>&1; then
        gpus="$(lspci 2>/dev/null | grep -Ei 'vga|3d|display' || true)"
        grep -qi amd <<<"$gpus" && pkgs+=(vulkan-radeon)
        grep -qi intel <<<"$gpus" && pkgs+=(vulkan-intel)
        grep -qi nvidia <<<"$gpus" && pkgs+=(nvidia-utils)
    fi
    say "Installing packages: ${pkgs[*]}"
    sudo pacman -S --needed --noconfirm "${pkgs[@]}"
fi
command -v cargo >/dev/null 2>&1 || die "Rust is needed: sudo pacman -S rust (or rustup), then run this again."

say "Building (release; a few minutes the first time)"
(cd "$here" && cargo build --release --locked -p sf-app)

data="${XDG_DATA_HOME:-$HOME/.local/share}"

# What earlier versions left: the web version (scripts/linux/install.sh) and the native preview.
if [[ -d "$prefix/lib/subfloor" || -e "$data/applications/subfloor-native.desktop" || -e "$prefix/bin/subfloor-native" ]]; then
    say "Removing the earlier SubFloor (settings, bookmarks and recordings stay)"
    pkill -x subfloor 2>/dev/null || true
    rm -rf "$prefix/lib/subfloor"
    rm -f "$prefix/bin/subfloor" "$prefix/bin/subfloor-native" "$data/applications/subfloor-native.desktop"
fi

mkdir -p "$prefix/bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 "$here/target/release/subfloor" "$prefix/bin/subfloor"
install -m 644 "$here/packaging/subfloor.svg" "$data/icons/hicolor/scalable/apps/subfloor.svg"
sed "s|^Exec=subfloor$|Exec=$prefix/bin/subfloor|" "$here/packaging/subfloor.desktop" > "$data/applications/subfloor.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true

say "Installed: $prefix/bin/subfloor  (launcher: SubFloor)"
echo "    With the SDRplay API installed it opens your RSP; check with: subfloor --probe-rsp"
case ":$PATH:" in *":$prefix/bin:"*) ;; *) warn "$prefix/bin is not on your PATH" ;; esac
