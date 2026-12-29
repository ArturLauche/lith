#!/bin/sh
set -eu
prefix=${PREFIX:-"$HOME/.local"}
root=${DESTDIR:-}${prefix}
rm -f "$root/bin/lith-client" \
    "$root/share/applications/org.lith.Client.desktop" \
    "$root/share/licenses/lith/LICENSE" \
    "$root/share/licenses/lith/THIRD-PARTY-LICENSES.txt" \
    "$root/share/licenses/lith/Rubik-OFL.txt"
