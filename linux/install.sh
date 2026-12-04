#!/usr/bin/env bash
# Builds the native SubFloor (M0 preview) and installs it for you, beside the current Linux version:
#   ~/.local/bin/subfloor-native, plus a "SubFloor (native)" launcher entry.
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
mkdir -p "$prefix/bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 "$here/target/release/subfloor-native" "$prefix/bin/subfloor-native"
install -m 644 "$here/../Sources/SubFloorLinux/Web/icon.svg" "$data/icons/hicolor/scalable/apps/subfloor.svg"
cat > "$data/applications/subfloor-native.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=SubFloor (native)
GenericName=SDR Receiver
Comment=SDRplay receiver, drawn on the GPU (preview)
Exec=$prefix/bin/subfloor-native
Icon=subfloor
Terminal=false
Categories=AudioVideo;Audio;Network;HamRadio;
Keywords=sdr;radio;sdrplay;rsp;waterfall;ham;
StartupWMClass=subfloor
DESKTOP
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true

say "Installed: $prefix/bin/subfloor-native  (launcher: SubFloor (native))"
echo "    With the SDRplay API installed it opens your RSP; check with: subfloor-native --probe-rsp"
case ":$PATH:" in *":$prefix/bin:"*) ;; *) warn "$prefix/bin is not on your PATH" ;; esac
