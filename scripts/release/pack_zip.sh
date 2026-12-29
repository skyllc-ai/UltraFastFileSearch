#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
#
# pack_zip.sh BUNDLE OUT EPOCH
#
# Packs the folder BUNDLE into the ZIP archive OUT, with one root entry
# named as BUNDLE is (`uffs-macos-arm64/`) and everything in it below
# that entry, so that the same files always give the same bytes.
# release.yml packs the macOS archives with it when the LANE_CODESIGN
# repository variable is `true`, and `just release-sign-macos` packs them
# again with it after signing their binaries
# (scripts/release/sign_macos.sh): the archive it rebuilds differs from
# the one release.yml made in the signed files alone, and it proves that
# first by packing the unchanged files and comparing.
#
# What makes the bytes repeatable:
#   - the entries in one order: the root folder, then everything below
#     it sorted by its path in byte order (LC_ALL=C), a folder before
#     what it holds, never the order a file system lists them in;
#   - one time for every entry, EPOCH (seconds since 1970, UTC: the
#     released commit's time), written in UTC whatever the machine's zone;
#   - one mode per kind: 0755 for a folder and an executable file, 0644
#     for every other file, whatever the umask or the checkout left;
#   - `zip -X`: no extra fields (no owner, no second time stamp);
#   - ZIP and ZIPOPT, which Info-ZIP reads options from, are cleared.
#
# BUNDLE holds regular files and folders (an empty folder keeps its
# entry, as the `assets/` of the min tier does); a link or anything else
# in it is refused, as is an empty BUNDLE.  The modes and times of
# BUNDLE's files are set as described, in place.  OUT is replaced.  Exit
# 0 when OUT is written, 1 when the input is refused, 2 on a usage error.

set -euo pipefail

if (( $# != 3 )); then
  printf 'usage: pack_zip.sh BUNDLE OUT EPOCH\n' >&2
  exit 2
fi
bundle="$1"
out="$2"
epoch="$3"

fail() {
  printf 'pack_zip.sh: %s\n' "$1" >&2
  exit 1
}

[[ -d "$bundle" && ! -L "$bundle" ]] || fail "$bundle is not a folder"
[[ "$epoch" =~ ^[0-9]+$ ]] || fail "EPOCH must be whole seconds since 1970, not '$epoch'"

parent="$(cd "$(dirname "$bundle")" && pwd)"
root="$(basename "$bundle")"
case "$out" in
  /*) ;;
  *) out="$PWD/$out" ;;
esac

# The time as `touch -t` reads it, computed in UTC (GNU and BSD `date`
# spell "from these seconds" differently; Python says it one way).
stamp="$(python3 -c 'import sys, time; print(time.strftime("%Y%m%d%H%M.%S", time.gmtime(int(sys.argv[1]))))' "$epoch")"

entries=()
while IFS= read -r name; do
  path="$parent/$root/$name"
  if [[ -L "$path" ]]; then
    fail "$root/$name is a link: a bundle holds files and folders only"
  elif [[ -d "$path" ]]; then
    chmod 0755 "$path"
    entries+=("$root/$name/")
  elif [[ -f "$path" ]]; then
    if [[ -x "$path" ]]; then
      chmod 0755 "$path"
    else
      chmod 0644 "$path"
    fi
    entries+=("$root/$name")
  else
    fail "$root/$name is neither a file nor a folder"
  fi
done < <(cd "$parent/$root" && find . -mindepth 1 -print | sed 's|^\./||' | LC_ALL=C sort)

(( ${#entries[@]} > 0 )) || fail "$bundle is empty"
chmod 0755 "$parent/$root"

# The times last, in one pass: a mode change above does not move a time,
# and nothing is created below this line.
for entry in "$root/" "${entries[@]}"; do
  TZ=UTC touch -t "$stamp" "$parent/${entry%/}"
done

rm -f "$out"
# Every entry is named, in order, and `zip` is not asked to walk the
# folders itself (no -r): a folder named this way gives its own entry
# only.
(cd "$parent" && TZ=UTC env -u ZIP -u ZIPOPT zip -X -q "$out" "$root/" "${entries[@]}")
