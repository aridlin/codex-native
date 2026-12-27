#!/bin/sh
# Install the current user's copy. Quitting is optional, updates apply on relaunch.
set -eu
cd "$(dirname "$0")"
bin=${1:-./codex-native}
if [ ! -f "$bin" ] || [ ! -x "$bin" ]; then
    echo "Expected the executable from the release or ./install.sh target/release/codex-native" >&2
    exit 1
fi
root="$HOME/.local/lib/codex-native"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
link="$HOME/.local/bin/codex-native"
case "$root" in *[\"\$\`\\%]*) echo "Install path cannot be represented in a desktop launcher." >&2; exit 1;; esac
if [ -e "$link" ] || [ -L "$link" ]; then
    if [ "$(readlink "$link" || true)" != "$root/codex-native" ]; then
        echo "Another program already owns $link" >&2
        exit 1
    fi
fi
install -d "$root" "$HOME/.local/bin" "$apps" "$icons"
stage=$(mktemp "$root/.install.XXXXXXXX")
trap 'rm -f -- "$stage"' EXIT
install -m 755 "$bin" "$stage"
mv -fT "$stage" "$root/codex-native"
if [ ! -L "$link" ]; then ln -s "$root/codex-native" "$link"; fi
install -m 644 art/codex-native.svg "$icons/io.github.aridlin.CodexNative.svg"
cat > "$apps/io.github.aridlin.CodexNative.desktop" <<LAUNCHER
[Desktop Entry]
Type=Application
Name=Codex Native
Comment=Chat and work with Codex in a native Linux window
Exec="$root/codex-native"
Icon=io.github.aridlin.CodexNative
Terminal=false
Categories=Development;
StartupNotify=true
StartupWMClass=codex-native
LAUNCHER
echo "Installed $root/codex-native"
