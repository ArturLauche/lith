#!/usr/bin/env bash
# Collect the complete source of the FFmpeg in packaging/ffmpeg.env, for GPL version 3, section 6.
# Everything is fetched by the builder's own scripts, at the revisions they pin for that build.
# Needs Docker, git, cargo and network. Usage: collect.sh <new folder>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../ffmpeg.env"
mkdir "$1"
out=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch() { # repository, commit, folder
    git init -q "$3"
    git -C "$3" fetch -q --depth=1 "$1" "$2"
    git -C "$3" checkout -q FETCH_HEAD
    [ "$(git -C "$3" rev-parse HEAD)" = "$2" ]
}
fetch https://github.com/BtbN/FFmpeg-Builds.git "$SCRIPTS_COMMIT" "$work/scripts"
fetch https://github.com/FFmpeg/FFmpeg.git "$FFMPEG_COMMIT" "$work/ffmpeg"
git -C "$work/scripts" archive --prefix=FFmpeg-Builds/ HEAD | xz -T0 > "$out/build-scripts.tar.xz"
git -C "$work/ffmpeg" archive --prefix=ffmpeg/ HEAD | xz -T0 > "$out/ffmpeg.tar.xz"

# Ask the scripts which parts belong to this variant, and drop the others.
cd "$work/scripts"
stage() { # script, function
    bash -c 'arguments=("$@"); set -- "$1" "$2" "$3"
        source util/vars.sh "$@" && source util/dl_functions.sh && source "variants/$1-$2.sh" &&
        source "${arguments[3]}" && declare -F "${arguments[4]}" > /dev/null || exit 99
        "${arguments[4]}"' _ "$TARGET" "$VARIANT" "$ADDIN" "$1" "$2"
}
printf 'Archive\tFetched with\tRevisions in it\n' > "$out/MANIFEST.tsv"
printf 'build-scripts.tar.xz\thttps://github.com/BtbN/FFmpeg-Builds.git %s\n' "$SCRIPTS_COMMIT" >> "$out/MANIFEST.tsv"
printf 'ffmpeg.tar.xz\thttps://github.com/FFmpeg/FFmpeg.git %s\n' "$FFMPEG_COMMIT" >> "$out/MANIFEST.tsv"
declare -A wanted
for script in scripts.d/*.sh scripts.d/*/*.sh; do
    status=0
    stage "$script" ffbuild_enabled > /dev/null || status=$?
    # A script that cannot be read is an error, not a part that is left out.
    [ "$status" != 99 ] || { echo "Cannot read $script" >&2; exit 1; }
    if [ "$status" != 0 ]; then
        rm "$script"
        continue
    fi
    commands=$(stage "$script" ffbuild_dockerdl)
    [ -n "$commands" ] || continue
    name=$(basename "$script" .sh)
    [ -z "${wanted[$name]:-}" ] || { echo "Two scripts are called $name" >&2; exit 1; }
    wanted[$name]=$(tr '\n' ';' <<< "$commands")
done
[ -n "${wanted[50-x264]}" ]
# On GitHub this variable would make it look for its tools in Lith's repository.
env -u GITHUB_REPOSITORY ./download.sh
for name in $(printf '%s\n' "${!wanted[@]}" | sort); do
    # The scripts find an archive again only by its full name, which holds a checksum of its commands.
    file=$(readlink ".cache/downloads/$name.tar.xz")
    # A missing or empty archive ends the script here.
    [ -s ".cache/downloads/$file" ]
    cp ".cache/downloads/$file" "$out/"
    tar -tf "$out/$file" > "$work/list"
    [ "$(wc -l < "$work/list")" -gt 5 ] || { echo "$name is empty" >&2; exit 1; }
    # What was really fetched has to be what the script pins.
    heads=
    if grep -E '(^|/)\.git/HEAD$' "$work/list" > "$work/heads"; then
        heads=$(tar -xOf "$out/$file" -T "$work/heads" | sort -u | tr '\n' ' ')
        for commit in $(grep -oE '\b[0-9a-f]{40}\b' <<< "${wanted[$name]}"); do
            [[ $heads == *$commit* ]] && continue
            # Some histories are deleted on purpose, right after this very commit was checked out.
            grep -qE "checkout \"?$commit\"? && rm -rf [^ ]+/\.git" <<< "${wanted[$name]}" ||
                { echo "$name lacks $commit" >&2; exit 1; }
        done
    fi
    printf '%s\t%s\t%s\n' "$file" "${wanted[$name]}" "$heads" >> "$out/MANIFEST.tsv"
done
# The builder's script goes on if these cannot be fetched.
for part in glslang spirv-headers spirv-tools; do
    tar -tf "$out"/50-shaderc_*.tar.xz "./third_party/$part" > /dev/null
done

# rav1e fetches its Rust libraries while it is built, so they are not in its archive.
mkdir "$work/rav1e"
tar -xJf "$out"/50-rav1e_*.tar.xz -C "$work/rav1e"
(cd "$work/rav1e" && cargo vendor --locked --versioned-dirs vendor > vendor-config.toml)
tar -C "$work/rav1e" -cf - vendor vendor-config.toml | xz -T0 > "$out/50-rav1e-crates.tar.xz"
printf '50-rav1e-crates.tar.xz\tcargo vendor --locked, in the archive of 50-rav1e\n' >> "$out/MANIFEST.tsv"

# The licence texts of everything, each one once.
declare -A seen
for archive in "$out"/*.tar.xz; do
    folder=$(mktemp -d -p "$work")
    tar -tf "$archive" > "$work/list"
    awk 'tolower($0) !~ /\/(tests?|fuzz(ing)?|docs?|examples?|python)\// &&
        /^(\.\/)?([^\/]+\/)?([^\/]+\/)?([^\/]+\/)?(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE)[^\/]*$|^\.\/distrib\/gpl\.txt$/' \
        "$work/list" > "$folder.list"
    # NVIDIA's headers carry their licence at the top.
    grep -E '^\./ffnvcodec/include/ffnvcodec/nvEncodeAPI\.h$' "$work/list" >> "$folder.list" || [ $? = 1 ]
    tar -xf "$archive" -C "$folder" -T "$folder.list"
    found=0
    while IFS= read -r file; do
        [ -f "$folder/$file" ] || continue
        found=1
        sum=$(sha256sum < "$folder/$file")
        [ -z "${seen[$sum]:-}" ] || { printf '%s %s: same text as %s\n\n' "$(basename "$archive" .tar.xz)" "$file" "${seen[$sum]}"; continue; }
        seen[$sum]="$(basename "$archive" .tar.xz) $file"
        printf '%s\n%s\n%s\n' "$(printf '=%.0s' {1..79})" "${seen[$sum]}" "$(printf '=%.0s' {1..79})"
        case $file in
        *.h) sed '/\*\//q' "$folder/$file" ;;
        *) cat "$folder/$file" ;;
        esac
        printf '\n\n'
    done < "$folder.list"
    [ "$found" = 1 ] || { echo "$(basename "$archive") has no licence" >&2; exit 1; }
done > "$out/LICENSES.txt"

cp "$here/README.txt" "$here/../ffmpeg.env" "$out/"
(cd "$out" && sha256sum -- * > "$work/sums" && mv "$work/sums" SHA256SUMS)
echo "${#wanted[@]} libraries, $(du -sm "$out" | cut -f1) MB"
