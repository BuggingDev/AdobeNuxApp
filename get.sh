#!/bin/sh
# Installs NuxApps, or updates it, without building it: no Rust, no compiler, no sudo.
#   curl -fsSL https://raw.githubusercontent.com/BuggingDev/AdobeNuxApp/main/get.sh | sh
# It takes the newest program that GitHub built from the main branch, checks it against its SHA-256 sum, puts it at
# ~/.local/bin/nuxapps and adds it to the applications menu. Remove it with: ~/.local/bin/nuxapps --remove
set -eu

fail() { echo "$*" >&2; exit 1; }

# A function, so nothing runs when the download of this script stops halfway.
main() {
    from="${NUXAPPS_URL:-https://github.com/BuggingDev/AdobeNuxApp/releases/latest/download}"
    source="https://github.com/BuggingDev/AdobeNuxApp/blob/main/GUIDE.md#build-and-run"
    [ "$(id -u)" != 0 ] || fail "Run this as your own user, without sudo."
    [ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || fail "NuxApps needs Linux on a 64-bit Intel or AMD processor."
    for tool in curl sha256sum; do
        command -v "$tool" >/dev/null 2>&1 || fail "Install $tool first."
    done

    mkdir -p "$HOME/.local/bin"
    dir=$(mktemp -d "$HOME/.local/bin/.nuxapps.XXXXXX")
    trap 'rm -rf "$dir"' EXIT
    trap 'exit 1' HUP INT TERM
    echo "Downloading NuxApps..."
    curl -fsSL --retry 2 --connect-timeout 15 -o "$dir/nuxapps.txt" "$from/nuxapps.txt" &&
        curl -fsSL --retry 2 --connect-timeout 15 -o "$dir/nuxapps" "$from/nuxapps" ||
        fail "The download failed. Check your internet connection and try again."
    sum=$(sed -n 's/^sha256 \([0-9a-f]\{64\}\)$/\1/p' "$dir/nuxapps.txt")
    [ -n "$sum" ] && echo "$sum  $dir/nuxapps" | sha256sum -c - >/dev/null 2>&1 ||
        fail "The downloaded file is damaged, or a new version came out just now. Try again."
    chmod 755 "$dir/nuxapps"
    "$dir/nuxapps" --version >/dev/null 2>&1 ||
        fail "The ready-made program does not run on this system, which may be older than 2022. Build it instead: $source"
    "$dir/nuxapps" --install

    missing=
    for tool in git python3 zenity; do
        command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
    done
    [ -z "$missing" ] || echo "Also install these with your package manager, NuxApps uses them:$missing"
}

main
