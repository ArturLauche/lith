#!/bin/sh
# Bundle the release binary, desktop entry and installer and licences into one archive.
set -eu
cd "$(dirname "$0")/.."
binary=target/release/lith-client
[ -x "$binary" ] || { echo "Build first: cargo build --locked --release -p lith-client" >&2; exit 1; }
archive=target/lith-linux-$(uname -m).tar.gz
tar -czf "$archive" --transform 's,^,lith/,' --owner=0 --group=0 \
    "$binary" packaging/lith.desktop packaging/install.sh README.md CHANGELOG.md \
    LICENSE crates/client/assets/fonts/OFL.txt
echo "$archive"
