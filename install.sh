#!/bin/sh
# Builds NuxApps and adds it to the applications menu of the current user.
#   ./install.sh            build and install, or update after `git pull`
#   ./install.sh --remove   remove the program, its icon and its menu entry
set -eu
cd "$(dirname "$0")"

bin="$HOME/.local/bin/nuxapps"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
icon="$data/icons/nuxapps.svg"
entry="$data/applications/nuxapps.desktop"

refresh_menu() {
    if command -v update-desktop-database >/dev/null 2>&1; then update-desktop-database -q "$data/applications" || true; fi
}

case "${1:-}" in
    '') ;;
    --remove)
        rm -f "$bin" "$icon" "$entry"
        refresh_menu
        echo "NuxApps is removed. The editors and ~/.config/nuxapps are still there."
        exit 0 ;;
    *) sed -n '2,4s/^# \{0,1\}//p' "$0"; exit 2 ;;
esac

if [ "$(id -u)" = 0 ]; then echo "Run this as your own user, without sudo." >&2; exit 1; fi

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

mkdir -p "$(dirname "$bin")" "$(dirname "$icon")" "$(dirname "$entry")"
# A new file under the same name, so a NuxApps that is open keeps running.
install -m755 "${CARGO_TARGET_DIR:-target}/release/nuxapps" "$bin.new"
mv "$bin.new" "$bin"
install -m644 assets/nuxapps.svg "$icon"
cat > "$entry" <<END
[Desktop Entry]
Type=Application
Name=NuxApps
Comment=Manage After Effects and Premiere Pro
Exec="$bin"
Icon=$icon
Categories=AudioVideo;Video;AudioVideoEditing;
Terminal=false
END
refresh_menu
echo "NuxApps is installed. Open it from your applications menu."
