#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
archive=${1:-"$root/target/lith-linux-$(uname -m).tar.gz"}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
mkdir "$tmp/unpacked" "$tmp/dest"
tar -xzf "$archive" -C "$tmp/unpacked"
bundle="$tmp/unpacked/lith"
for file in target/release/lith-client packaging/lith.desktop packaging/install.sh \
    packaging/uninstall.sh LICENSE target/THIRD-PARTY-LICENSES.txt crates/client/assets/fonts/OFL.txt \
    crates/client/assets/brand/lith-mark.svg; do
    [ -f "$bundle/$file" ] || { echo "Archive is missing $file" >&2; exit 1; }
done
grep -q '^Exec=lith-client$' "$bundle/packaging/lith.desktop"
grep -q '^Icon=org.lith.Client$' "$bundle/packaging/lith.desktop"
mkdir -p "$tmp/dest/usr/share/lith/clips" "$tmp/dest/usr/share/lith/settings"
touch "$tmp/dest/usr/share/lith/clips/keep" "$tmp/dest/usr/share/lith/settings/keep"
DESTDIR="$tmp/dest" PREFIX=/usr sh "$bundle/packaging/install.sh"
icons=share/icons/hicolor
for file in bin/lith-client share/applications/org.lith.Client.desktop \
    $icons/scalable/apps/org.lith.Client.svg $icons/48x48/apps/org.lith.Client.png \
    $icons/symbolic/apps/org.lith.Client-symbolic.svg \
    $icons/symbolic/apps/org.lith.Client-live-symbolic.svg \
    $icons/symbolic/apps/org.lith.Client-problem-symbolic.svg \
    share/licenses/lith/LICENSE share/licenses/lith/THIRD-PARTY-LICENSES.txt \
    share/licenses/lith/Rubik-OFL.txt; do
    [ -f "$tmp/dest/usr/$file" ] || { echo "Install is missing $file" >&2; exit 1; }
done
DESTDIR="$tmp/dest" PREFIX=/usr sh "$bundle/packaging/uninstall.sh"
[ -f "$tmp/dest/usr/share/lith/clips/keep" ]
[ -f "$tmp/dest/usr/share/lith/settings/keep" ]
[ ! -e "$tmp/dest/usr/bin/lith-client" ]
[ -z "$(find "$tmp/dest" -name 'org.lith.Client*')" ] || { echo "Uninstall left icons behind" >&2; exit 1; }
echo 'Linux archive install and uninstall passed.'
