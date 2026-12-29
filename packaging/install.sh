#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
prefix=${PREFIX:-"$HOME/.local"}
install -Dm755 target/release/lith-client "${DESTDIR:-}${prefix}/bin/lith-client"
install -Dm644 packaging/lith.desktop "${DESTDIR:-}${prefix}/share/applications/org.lith.Client.desktop"
install -Dm644 LICENSE "${DESTDIR:-}${prefix}/share/licenses/lith/LICENSE"
# Every archive has these notices. A build for yourself can do without them.
[ ! -f target/THIRD-PARTY-LICENSES.txt ] ||
    install -Dm644 target/THIRD-PARTY-LICENSES.txt "${DESTDIR:-}${prefix}/share/licenses/lith/THIRD-PARTY-LICENSES.txt"
# The font is part of the program.
install -Dm644 crates/client/assets/fonts/OFL.txt "${DESTDIR:-}${prefix}/share/licenses/lith/Rubik-OFL.txt"
