#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
#
# render_formula.sh TEMPLATE BASE_URL MACOS_ARM_ZIP LINUX_X64_ZIP OUT
#
# Writes the Homebrew formula of one release to OUT: the template
# packaging/homebrew/uffs.rb with @BASE@ replaced by BASE_URL (the
# release's download URL, `https://github.com/<repo>/releases/download/
# vX.Y.Z`) and the two SHA-256 placeholders by the digests of the two
# archives given, which are the published assets, downloaded.
# brew-publish.yml calls it; it is a script of its own so the formula a
# release would publish can be rendered and checked on any machine from
# the release's files.
#
# Exit 0 when OUT is written and is valid Ruby, 1 when an input is
# missing or a placeholder is left in the result, 2 on a usage error.

set -euo pipefail

if (( $# != 5 )); then
  printf 'usage: render_formula.sh TEMPLATE BASE_URL MACOS_ARM_ZIP LINUX_X64_ZIP OUT\n' >&2
  exit 2
fi
template="$1"
base="$2"
macos_zip="$3"
linux_zip="$4"
out="$5"

fail() {
  printf 'render_formula.sh: %s\n' "$1" >&2
  exit 1
}

sha256_of() {
  local digest rest
  if command -v sha256sum >/dev/null; then
    read -r digest rest < <(sha256sum "$1")
  else
    read -r digest rest < <(shasum -a 256 "$1")
  fi
  [[ "$digest" =~ ^[0-9a-f]{64}$ ]] || fail "no SHA-256 for $1"
  printf '%s\n' "$digest"
}

for input in "$template" "$macos_zip" "$linux_zip"; do
  [[ -f "$input" ]] || fail "$input is not a file"
done
# The URL goes into a sed replacement delimited by `|`.
[[ "$base" =~ ^https://[A-Za-z0-9./_-]+$ ]] || fail "'$base' is not a release download URL"

macos_sha="$(sha256_of "$macos_zip")"
linux_sha="$(sha256_of "$linux_zip")"
sed -e "s|@BASE@|${base}|g" \
    -e "s|@MACOS_ARM_SHA@|${macos_sha}|g" \
    -e "s|@LINUX_X64_SHA@|${linux_sha}|g" \
    "$template" > "$out"

# A placeholder the substitution missed would publish a formula that
# cannot install.
left="$(grep -n '@[A-Z0-9_]*@' "$out")" || left=""
[[ -z "$left" ]] || fail "the rendered formula still holds a placeholder: $left"
ruby -c "$out" > /dev/null || fail "the rendered formula is not valid Ruby"
