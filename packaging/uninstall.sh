#!/bin/sh
set -eu
prefix=${PREFIX:-"$HOME/.local"}
root=${DESTDIR:-}${prefix}
rm -f "$root/bin/lith-client" \
    "$root/share/applications/org.lith.Client.desktop" \
    "$root/share/icons/hicolor/"*/apps/org.lith.Client.svg \
    "$root/share/icons/hicolor/"*/apps/org.lith.Client.png \
    "$root/share/icons/hicolor/symbolic/apps/org.lith.Client"*-symbolic.svg \
    "$root/share/licenses/lith/LICENSE" \
    "$root/share/licenses/lith/THIRD-PARTY-LICENSES.txt" \
    "$root/share/licenses/lith/Rubik-OFL.txt"
