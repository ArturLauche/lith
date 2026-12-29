#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
prefix=${PREFIX:-"$HOME/.local"}
install -Dm755 target/release/lith-client "${DESTDIR:-}${prefix}/bin/lith-client"
install -Dm644 packaging/lith.desktop "${DESTDIR:-}${prefix}/share/applications/org.lith.Client.desktop"
