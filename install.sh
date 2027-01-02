#!/bin/sh
# Installs NuxApps from this folder and adds it to the applications menu of the current user.
#   ./install.sh            install, or update after `git pull`; builds only what GitHub has not built already
#   ./install.sh --build    always build it here
#   ./install.sh --remove   remove the program, its icon and its menu entry
set -eu
cd "$(dirname "$0")"

build=
case "${1:-}" in
    '') ;;
    --build) build=1 ;;
    --remove)
        data="${XDG_DATA_HOME:-$HOME/.local/share}"
        rm -f "$HOME/.local/bin/nuxapps" "$data/icons/nuxapps.svg" "$data/applications/nuxapps.desktop"
        if command -v update-desktop-database >/dev/null 2>&1; then update-desktop-database -q "$data/applications" || true; fi
        echo "NuxApps is removed. The editors and ~/.config/nuxapps are still there."
        exit 0 ;;
    *) sed -n '2,5s/^# \{0,1\}//p' "$0"; exit 2 ;;
esac

if [ "$(id -u)" = 0 ]; then echo "Run this as your own user, without sudo." >&2; exit 1; fi

# GitHub builds every change of the program. When its newest build holds the same program as this folder, take it.
ready_made() {
    [ -z "$build" ] && [ "$(uname -m)" = x86_64 ] && command -v git >/dev/null 2>&1 && command -v curl >/dev/null 2>&1 || return 1
    [ -z "$(git status --porcelain --untracked-files=no 2>/dev/null || echo unknown)" ] || return 1
    commit=$(curl -fsSL --max-time 12 "${NUXAPPS_URL:-https://github.com/BuggingDev/AdobeNuxApp/releases/latest/download}/nuxapps.txt" 2>/dev/null |
        sed -n 's/^commit \([0-9a-f]\{40\}\)$/\1/p')
    [ -n "$commit" ] && git merge-base --is-ancestor "$commit" HEAD 2>/dev/null || return 1
    [ -z "$(tools/program-changes.sh "$commit" 2>/dev/null || echo unknown)" ]
}
if ready_made; then
    if sh ./get.sh; then exit 0; fi
    echo "Building NuxApps here instead."
fi

missing=
command -v git >/dev/null 2>&1 || missing="$missing git"
command -v cargo >/dev/null 2>&1 || missing="$missing rust"
if ! command -v cc >/dev/null 2>&1; then
    missing="$missing a-C-compiler"
elif ! printf '#include <seccomp.h>\nint main(void) { return seccomp_api_get() == 0; }\n' | cc -x c - -lseccomp -o /dev/null 2>/dev/null; then
    missing="$missing libseccomp-headers"
fi
if [ -n "$missing" ]; then
    echo "Missing:$missing" >&2
    echo "  Arch      sudo pacman -S --needed base-devel git rust libseccomp zenity" >&2
    echo "  Fedora    sudo dnf install gcc git cargo libseccomp-devel zenity" >&2
    echo "  Debian    sudo apt install build-essential git libseccomp-dev zenity   and Rust from https://rustup.rs" >&2
    echo "  openSUSE  sudo zypper install gcc git cargo libseccomp-devel zenity" >&2
    exit 1
fi

# The program compares this commit with the newest one to find its updates.
NUXAPPS_COMMIT=$(git rev-parse --verify -q HEAD 2>/dev/null || true)
export NUXAPPS_COMMIT
cargo build --release --locked

"${CARGO_TARGET_DIR:-target}/release/nuxapps" --install
