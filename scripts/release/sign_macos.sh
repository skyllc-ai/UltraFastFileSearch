#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
#
# sign_macos.sh TAG [--prefix P] [--profile NAME] [--identifier ID] [--workdir DIR]
#
# The second stage of a release when the LANE_CODESIGN repository
# variable is `true` (`just release-sign-macos vX.Y.Z`, on the owner's
# Mac).  release.yml built the release and left it as a DRAFT with every
# asset, the macOS binaries ad-hoc signed; this script signs every macOS
# executable of that draft with the Developer ID identity in this Mac's
# keychain, has Apple notarize them, packs the three macOS archives
# again, writes the release's checksum lists again, replaces those
# assets on the draft, publishes it, and dispatches the workflows
# release.yml leaves to it.  No Apple certificate, key or credential ever
# reaches GitHub (docs/release-signing-and-homebrew.md).
#
# What it signs: the raw `<name>-macos-arm64` assets, the same binaries
# inside the min, normal and full archives, every other Mach-O executable
# those archives hold (the diagnostic tools of the full tier, the bundled
# `uffs-tui` demo), and `UFFS.app` as a bundle.  What it replaces on the
# draft: those raw assets, the three archives, CHECKSUMS.txt and
# SHA256SUMS (which `uffs --update` and install.sh verify a download
# against).  Every other asset keeps the bytes release.yml attested.
#
# It refuses, before it downloads anything, unless: this is macOS; TAG is
# vX.Y.Z; the tag names a commit in the default branch's history (an
# annotated tag must carry a signature GitHub verifies); its release
# exists and is a draft; LANE_CODESIGN is `true`; exactly one Developer
# ID Application identity qualifies (gopass P/signing-identity names it,
# by its name or its SHA-1, or the keychain holds one); and the notary
# profile NAME is in the keychain.  Then, before it signs anything:
# every asset of the draft is in CHECKSUMS.txt with its SHA-256,
# CHECKSUMS.txt is what scripts/release/checksums.sh writes for them,
# every asset carries the build provenance of release.yml in this
# repository for the tag's commit (`gh attestation verify`), each macOS
# archive is what scripts/release/pack_zip.sh packs from its own files
# (so the archive rebuilt after signing differs in the signed files
# alone), and every copy of a binary is the same bytes as its raw asset.
#
# Nothing is published until every step has passed: a failure leaves the
# release a draft, and running the same command again starts over from
# the verified downloads kept in DIR (default target/release-sign/TAG).
# A draft whose macOS assets this script already replaced is accepted on
# such a run, by the SHA-256 of every file it has uploaded.  Exit 0 when
# the release is published and every workflow dispatched, 1 on any
# refusal or failure, 2 on a usage error.
#
# Written for the bash 3.2 that macOS ships: no associative arrays, no
# mapfile, and no expansion of an array that may be empty.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$here/../.." && pwd)"
pack="$here/pack_zip.sh"
sums="$here/checksums.sh"

usage() {
  printf 'usage: sign_macos.sh vX.Y.Z [--prefix P] [--profile NAME] [--identifier ID] [--workdir DIR]\n' >&2
  exit 2
}

(( $# >= 1 )) || usage
tag="$1"
shift
prefix="keys/apple"
profile="uffs-notary"
identifier="com.skyllc.uffs"
work=""
while (( $# > 0 )); do
  (( $# >= 2 )) || usage
  case "$1" in
    --prefix) prefix="$2" ;;
    --profile) profile="$2" ;;
    --identifier) identifier="$2" ;;
    --workdir) work="$2" ;;
    *) usage ;;
  esac
  shift 2
done
[[ -n "$work" ]] || work="$repo_root/target/release-sign/$tag"

# The macOS target and its three archives, as release.yml names them,
# and the bundle the normal and full archives hold.
platform="macos-arm64"
tiers=("uffs-$platform-min" "uffs-$platform" "uffs-$platform-full")
app="UFFS.app"
app_exe="$app/Contents/MacOS/uffs"
# The organization whose repository dispatches the package managers, as
# the submit-* jobs of release.yml check it.
canonical_owner="skyllc-ai"
runbook="docs/release-signing-and-homebrew.md"

say() { printf '%s\n' "$*"; }
step() { printf '\n── %s\n' "$*"; }
refuse() {
  printf '❌ %s\n' "$1" >&2
  exit 1
}
# After the downloads: say that the draft stays a draft and how to go on.
fail() {
  printf '❌ %s\n' "$1" >&2
  printf '   Nothing was published: %s is still a draft.  Fix the cause, then run again: just release-sign-macos %s\n' "$tag" "$tag" >&2
  exit 1
}

sha256_of() {
  local digest rest
  if command -v sha256sum >/dev/null; then
    read -r digest rest < <(sha256sum "$1")
  else
    read -r digest rest < <(shasum -a 256 "$1")
  fi
  printf '%s\n' "$digest"
}

# A Mach-O executable, by its first four bytes (thin of either byte
# order, or universal): what codesign signs and Gatekeeper judges.
is_macho() {
  local magic
  magic="$(od -An -tx1 -N4 "$1" | tr -d ' \n')"
  case "$magic" in
    cffaedfe | cefaedfe | feedfacf | feedface | cafebabe | bebafeca) return 0 ;;
  esac
  return 1
}

# Everything below DIR, one line per entry in byte order: `d <path>` for
# a folder, `f <x or -> <sha256> <path>` for a file.  Two trees with the
# same lines hold the same files with the same bytes.
manifest_of() {
  local dir="$1" name mode
  while IFS= read -r name; do
    if [[ -d "$dir/$name" ]]; then
      printf 'd %s\n' "$name"
    else
      if [[ -x "$dir/$name" ]]; then mode=x; else mode=-; fi
      printf 'f %s %s %s\n' "$mode" "$(sha256_of "$dir/$name")" "$name"
    fi
  done < <(cd "$dir" && find . -mindepth 1 -print | sed 's|^\./||' | LC_ALL=C sort)
}

# The signing identifier of one bare binary: the CLI itself carries the
# bundle's identifier, every other tool that identifier and its name.
identifier_of() {
  if [[ "$1" == "uffs" ]]; then
    printf '%s\n' "$identifier"
  else
    printf '%s.%s\n' "$identifier" "$1"
  fi
}

# ─── 1. Refusals that need nothing downloaded ─────────────────────────
step "What must hold before anything is downloaded"

os="$(uname -s)"
[[ "$os" == "Darwin" ]] || refuse "this runs on macOS only (this is $os): codesign, notarytool and the keychain that holds the Developer ID are Apple's"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || refuse "'$tag' is not a release tag vX.Y.Z"
for tool in gh codesign xcrun security spctl ditto zip unzip python3 od; do
  command -v "$tool" >/dev/null || refuse "$tool is not on PATH"
done

cd "$repo_root"
repo="$(gh repo view --json nameWithOwner --jq .nameWithOwner)" || refuse "gh cannot read this repository (gh auth status)"
default_branch="$(gh repo view "$repo" --json defaultBranchRef --jq .defaultBranchRef.name)" || refuse "gh cannot read the default branch of $repo"

# The tag, read from GitHub.  release.yml makes it itself, at the commit
# it built, as a plain ref (a lightweight tag); `just release-tag`, the
# fallback, pushes an annotated, signed one.  Either way it must name a
# commit that is in the default branch's history, as release.yml's own
# guard demands of a commit it is asked to build.
ref="$(gh api "repos/$repo/git/ref/tags/$tag" --jq '"\(.object.type) \(.object.sha)"')" \
  || refuse "there is no tag $tag on GitHub: release.yml makes it when it builds the release"
read -r ref_type ref_sha <<< "$ref"
case "$ref_type" in
  commit)
    commit="$ref_sha"
    ;;
  tag)
    fields="$(gh api "repos/$repo/git/tags/$ref_sha" --jq '"\(.tag) \(.verification.verified) \(.verification.reason) \(.object.type) \(.object.sha)"')" \
      || refuse "gh cannot read the tag object $ref_sha"
    read -r tag_name verified reason target_type commit <<< "$fields"
    [[ "$tag_name" == "$tag" ]] || refuse "the ref $tag points at a tag object named $tag_name"
    [[ "$verified" == "true" ]] || refuse "$tag is an annotated tag whose signature GitHub does not verify (reason: $reason)"
    [[ "$target_type" == "commit" ]] || refuse "$tag points at a $target_type, not a commit"
    ;;
  *)
    refuse "$tag points at a $ref_type, not a commit"
    ;;
esac
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || refuse "GitHub names '$commit' as the commit of $tag"
relation="$(gh api "repos/$repo/compare/$commit...$default_branch" --jq .status)" \
  || refuse "gh cannot compare $commit with $default_branch"
if [[ "$relation" != "identical" && "$relation" != "ahead" ]]; then
  refuse "$tag names $commit, which is not in the history of $default_branch ($default_branch is '$relation' of it): only a commit that landed there is released"
fi
say "✅ $tag names $commit, in the history of $default_branch"

# The release: there, and a draft.
if ! is_draft="$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft)"; then
  refuse "$repo has no release $tag: release.yml leaves it as a draft when LANE_CODESIGN is true (Actions tab: did the run finish?)"
fi

# The lanes, read once.  A variable that is not set is off, as in a
# workflow's `vars.X == 'true'`.
lanes="$(gh variable list --repo "$repo" --json name,value --jq '.[] | "\(.name)=\(.value)"')" \
  || refuse "gh cannot read the repository's variables (it needs the owner's rights)"
lane_on() { grep -qx "$1=true" <<< "$lanes"; }

if [[ "$is_draft" != "true" ]]; then
  printf '❌ %s is published already: a published release is never changed.\n' "$tag" >&2
  printf '   If its package managers were not told yet, dispatch them by hand:\n' >&2
  if lane_on LANE_BREW; then
    printf '     gh workflow run brew-publish.yml --repo %s --ref %s -f release-tag=%s\n' "$repo" "$default_branch" "$tag" >&2
  fi
  printf '     gh workflow run winget-publish.yml --repo %s --ref %s -f release-tag=%s\n' "$repo" "$default_branch" "$tag" >&2
  printf '     gh workflow run release-plz.yml --repo %s --ref %s -f publish_tag=%s\n' "$repo" "$default_branch" "$tag" >&2
  exit 1
fi
say "✅ the release $tag is a draft"

lane_on LANE_CODESIGN || refuse "LANE_CODESIGN is not true: release.yml leaves a release for this step only with that variable on ($runbook)"
say "✅ $repo: LANE_CODESIGN is on"

# The signing identity: named in gopass (by its name or its SHA-1), or
# the one Developer ID Application identity of the keychain.  It is used
# by its SHA-1, so two certificates of the same name are told apart.
wanted=""
if command -v gopass >/dev/null; then
  entries="$(gopass ls --flat "$prefix")" || refuse "gopass cannot list $prefix (unlock the store, or pass another prefix)"
  if grep -qxF "$prefix/signing-identity" <<< "$entries"; then
    wanted="$(gopass show -o "$prefix/signing-identity")" || refuse "gopass cannot read $prefix/signing-identity"
    [[ -n "$wanted" ]] || refuse "$prefix/signing-identity is empty in gopass"
  fi
fi
listing="$(security find-identity -v -p codesigning)" || refuse "security cannot list this Mac's code-signing identities"
pairs="$(sed -n 's/^ *[0-9][0-9]*) \([0-9A-F]\{40\}\) "\(.*\)"$/\1 \2/p' <<< "$listing" | LC_ALL=C sort -u)"
if [[ "$wanted" =~ ^[0-9A-Fa-f]{40}$ ]]; then
  upper="$(tr 'a-f' 'A-F' <<< "$wanted")"
  candidates="$(awk -v h="$upper" '$1 == h' <<< "$pairs")"
  origin="the SHA-1 $wanted in gopass $prefix/signing-identity"
elif [[ -n "$wanted" ]]; then
  candidates="$(awk -v n="$wanted" '{ hash = $1; sub(/^[^ ]+ /, ""); if ($0 == n) print hash " " $0 }' <<< "$pairs")"
  origin="the name '$wanted' in gopass $prefix/signing-identity"
else
  candidates="$(awk '{ hash = $1; sub(/^[^ ]+ /, ""); if (index($0, "Developer ID Application: ") == 1) print hash " " $0 }' <<< "$pairs")"
  origin="the keychain's Developer ID Application identities"
fi
count="$(awk 'NF { n++ } END { print n + 0 }' <<< "$candidates")"
if [[ "$count" != 1 ]]; then
  printf '❌ %s match %s valid code-signing identities in the keychain, not one:\n' "$origin" "$count" >&2
  if [[ -n "$candidates" ]]; then
    printf '     %s\n' "$candidates" >&2
  fi
  printf '   Store the SHA-1 of the release certificate in gopass: gopass insert %s/signing-identity\n' "$prefix" >&2
  exit 1
fi
ident_hash="${candidates%% *}"
ident_name="${candidates#* }"
[[ "$ident_name" == "Developer ID Application: "* ]] || refuse "$ident_name is no Developer ID Application identity"
say "✅ signing with $ident_name ($ident_hash)"

# The notary credentials: a keychain profile `xcrun notarytool
# store-credentials` made; the key stays in this keychain.
if ! notary_check="$(xcrun notarytool history --keychain-profile "$profile" 2>&1)"; then
  printf '%s\n' "$notary_check" >&2
  refuse "the notary profile '$profile' is not in the keychain or does not sign in: make it once with xcrun notarytool store-credentials $profile ($runbook)"
fi
say "✅ the notary profile $profile signs in"

# What the rebuilt archives need: the commit's time (their entries'
# time) and the entitlements at that commit.
commit_date="$(gh api "repos/$repo/commits/$commit" --jq .commit.committer.date)" || refuse "gh cannot read the commit $commit"
epoch="$(python3 -c 'import sys, datetime; print(int(datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc).timestamp()))' "$commit_date")" \
  || refuse "the commit's date '$commit_date' is not a UTC time"

# ─── 2. The draft's assets, verified ──────────────────────────────────
step "The draft's assets, verified before anything is signed"

mkdir -p "$work"
orig="$work/orig"
fresh="$work/fresh"
uploaded="$work/uploaded"
mkdir -p "$uploaded"
gh api "repos/$repo/contents/packaging/macos/uffs.entitlements?ref=$commit" -H 'Accept: application/vnd.github.raw' > "$work/entitlements.plist" \
  || refuse "gh cannot read packaging/macos/uffs.entitlements at $commit (a release built before that file existed cannot be signed)"
grep -q '<plist' "$work/entitlements.plist" || refuse "packaging/macos/uffs.entitlements at $commit is no property list"

rm -rf "$fresh"
gh release download "$tag" --repo "$repo" --dir "$fresh" || refuse "the assets of the draft $tag could not be downloaded"

# The raw macOS binaries of the draft, as release.yml names them: every
# asset `<name>-macos-arm64`.  Read from the draft, so a binary a later
# release adds is signed without a second list to keep here.
raw_assets=()
for path in "$fresh"/*-"$platform"; do
  [[ -f "$path" ]] || continue
  raw_assets+=("${path##*/}")
done
(( ${#raw_assets[@]} > 0 )) || refuse "the draft $tag holds no raw macOS binary (no asset named <name>-$platform)"
macos_assets=("${raw_assets[@]}")
for base in "${tiers[@]}"; do
  macos_assets+=("$base.zip")
done
replaced_assets=("${macos_assets[@]}" CHECKSUMS.txt SHA256SUMS)

# One asset's provenance: signed by release.yml of this repository for
# the tag's commit, either from the push of the tag or (the usual path:
# release-auto-trigger.yml dispatches release.yml when the release PR
# merges) from the default branch at that commit.  The commit is pinned
# in both, so the files of another release, attested as they are, are
# refused here.
attest_ok() {
  local path="$1" pushed dispatched
  if pushed="$(gh attestation verify "$path" --repo "$repo" \
        --signer-workflow "$repo/.github/workflows/release.yml" \
        --source-ref "refs/tags/$tag" --source-digest "$commit" 2>&1)"; then
    return 0
  fi
  if dispatched="$(gh attestation verify "$path" --repo "$repo" \
        --signer-workflow "$repo/.github/workflows/release.yml" \
        --source-ref "refs/heads/$default_branch" --source-digest "$commit" 2>&1)"; then
    return 0
  fi
  printf '%s\n%s\n' "$pushed" "$dispatched" >&2
  return 1
}

# Every asset is listed with its SHA-256, the lists are what checksums.sh
# writes, and every asset carries release.yml's provenance for this
# commit.
verify_release() {
  local dir="$1" name path check="$work/recheck"
  for name in "${replaced_assets[@]}"; do
    [[ -f "$dir/$name" ]] || fail "the draft has no asset $name"
  done
  cmp -s "$dir/CHECKSUMS.txt" "$dir/SHA256SUMS" || fail "the draft's SHA256SUMS is not its CHECKSUMS.txt"
  rm -rf "$check"
  cp -R "$dir" "$check"
  bash "$sums" "$check"
  if ! cmp -s "$dir/CHECKSUMS.txt" "$check/CHECKSUMS.txt"; then
    printf '   in the one list, not the other:\n' >&2
    LC_ALL=C comm -3 <(LC_ALL=C sort "$dir/CHECKSUMS.txt") <(LC_ALL=C sort "$check/CHECKSUMS.txt") >&2
    fail "the draft's assets are not the ones its CHECKSUMS.txt lists (or checksums.sh writes another list): none is signed"
  fi
  rm -rf "$check"
  for path in "$dir"/*; do
    name="${path##*/}"
    attest_ok "$path" || fail "$name carries no build provenance of release.yml in $repo for $tag at $commit: none is signed"
  done
}

if [[ ! -d "$orig" ]]; then
  verify_release "$fresh"
  mv "$fresh" "$orig"
  say "✅ every asset of the draft is listed, attested and kept in $orig"
else
  # A run after one that stopped: the kept downloads are verified again,
  # and the draft may hold only them or what an earlier run uploaded.
  verify_release "$orig"
  (cd "$orig" && find . -mindepth 1 -print | LC_ALL=C sort) > "$work/orig.names"
  (cd "$fresh" && find . -mindepth 1 -print | LC_ALL=C sort) > "$work/fresh.names"
  cmp -s "$work/orig.names" "$work/fresh.names" || fail "the draft's assets are not the ones kept in $orig: delete $work, then the draft and its tag (gh release delete $tag --cleanup-tag --yes), and release again"
  for path in "$fresh"/*; do
    name="${path##*/}"
    if ! cmp -s "$path" "$orig/$name" && [[ ! -f "$uploaded/$(sha256_of "$path")" ]]; then
      fail "the draft's $name is neither the verified download kept in $orig nor a file this script uploaded: delete $work, then the draft and its tag (gh release delete $tag --cleanup-tag --yes), and release again"
    fi
  done
  rm -rf "$fresh"
  say "✅ the draft holds the verified downloads kept in $orig, or files this script uploaded"
fi

# ─── 3. The archives, unpacked and checked against pack_zip.sh ────────
step "The macOS archives, unpacked"

stage="$work/stage"
lists="$work/lists"
rm -rf "$stage" "$lists"
mkdir -p "$stage" "$lists"
: > "$lists/all-bare"
app_tiers=()
for base in "${tiers[@]}"; do
  entries="$(unzip -Z1 "$orig/$base.zip")" || fail "$base.zip cannot be read"
  bad="$(awk -v b="$base/" '$0 == b { next } index($0, b) == 1 && index($0, "/../") == 0 && $0 !~ /\/\.\.$/ { next } { print }' <<< "$entries")"
  [[ -z "$bad" ]] || fail "$base.zip holds entries outside its one folder $base/: $bad"
  (cd "$stage" && TZ=UTC env -u UNZIP -u UNZIPOPT unzip -q "$orig/$base.zip")
  links="$(find "$stage/$base" -type l -print)"
  [[ -z "$links" ]] || fail "$base.zip holds links, which no archive of release.yml does: $links"
  bash "$pack" "$stage/$base" "$work/repacked.zip" "$epoch"
  cmp -s "$work/repacked.zip" "$orig/$base.zip" \
    || fail "pack_zip.sh on this Mac does not write the $base.zip release.yml wrote from the same files (another zip, or a release built with LANE_CODESIGN off?): nothing was signed"
  rm -f "$work/repacked.zip"
  manifest_of "$stage/$base" > "$lists/$base.before"

  # Its Mach-O executables: the bare ones, which sit beside each other
  # in the folder, and the bundle's one.
  : > "$lists/$base.bare"
  while IFS= read -r name; do
    [[ -f "$stage/$base/$name" ]] || continue
    is_macho "$stage/$base/$name" || continue
    case "$name" in
      "$app_exe") ;;
      "$app"/*) fail "$base.zip holds a second executable in $app ($name): this script signs a bundle of one" ;;
      */*) fail "$base.zip holds an executable below a folder ($name): this script signs the ones beside each other and $app" ;;
      *) printf '%s\n' "$name" >> "$lists/$base.bare" ;;
    esac
  done < <(cd "$stage/$base" && find . -mindepth 1 -print | sed 's|^\./||' | LC_ALL=C sort)
  [[ -s "$lists/$base.bare" ]] || fail "$base.zip holds no executable"
  cat "$lists/$base.bare" >> "$lists/all-bare"

  if [[ -d "$stage/$base/$app" ]]; then
    [[ -f "$stage/$base/$app/Contents/Info.plist" ]] || fail "the $app of $base.zip has no Contents/Info.plist"
    [[ -f "$stage/$base/$app_exe" ]] || fail "the $app of $base.zip has no Contents/MacOS/uffs"
    is_macho "$stage/$base/$app_exe" || fail "the Contents/MacOS/uffs of $base.zip's $app is no executable"
    for sealed in "$app/Contents/_CodeSignature" "$app/Contents/CodeResources"; do
      [[ ! -e "$stage/$base/$sealed" ]] || fail "$base.zip holds $sealed already: release.yml packs the bundle unsealed"
    done
    app_tiers+=("$base")
  fi
done
LC_ALL=C sort -u "$lists/all-bare" > "$lists/bare"

# One binary, one sequence of bytes: every copy of a name is the copy of
# the first archive that holds it, and a raw asset is that copy too.
source_of() {
  local name="$1" base
  for base in "${tiers[@]}"; do
    if grep -qxF "$name" "$lists/$base.bare"; then
      printf '%s\n' "$stage/$base/$name"
      return 0
    fi
  done
  return 1
}
while IFS= read -r name; do
  first="$(source_of "$name")"
  for base in "${tiers[@]}"; do
    if grep -qxF "$name" "$lists/$base.bare"; then
      cmp -s "$stage/$base/$name" "$first" || fail "the $name of $base.zip is not the $name of the other archives"
    fi
  done
done < "$lists/bare"
for raw in "${raw_assets[@]}"; do
  name="${raw%-"$platform"}"
  is_macho "$orig/$raw" || fail "the asset $raw is no executable"
  grep -qxF "$name" "$lists/bare" || fail "the asset $raw is in none of the archives as $name"
  cmp -s "$orig/$raw" "$(source_of "$name")" || fail "the $name of the archives is not the raw asset $raw"
done
if (( ${#app_tiers[@]} > 0 )); then
  app_from="${app_tiers[0]}"
  grep -qxF "uffs-$platform" <<< "$(printf '%s\n' "${raw_assets[@]}")" || fail "the draft has no raw asset uffs-$platform to compare the bundle's executable with"
  cmp -s "$stage/$app_from/$app_exe" "$orig/uffs-$platform" || fail "the executable of $app is not the raw asset uffs-$platform"
  manifest_of "$stage/$app_from/$app" > "$lists/app.before"
  for base in "${app_tiers[@]}"; do
    manifest_of "$stage/$base/$app" > "$lists/app.other"
    cmp -s "$lists/app.before" "$lists/app.other" || fail "the $app of $base.zip is not the $app of $app_from.zip"
  done
  app_id="$(python3 -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb"))["CFBundleIdentifier"])' "$stage/$app_from/$app/Contents/Info.plist")" \
    || fail "the Info.plist of $app names no CFBundleIdentifier"
fi
bare_count="$(awk 'END { print NR }' "$lists/bare")"
say "✅ the three archives are what pack_zip.sh packs from their files; $bare_count executables and ${#app_tiers[@]} copies of $app to sign"

# ─── 4. Sign, verify, notarize ────────────────────────────────────────
step "Signing with the Developer ID"

# The signature of FILE (a binary or the bundle) is the release
# identity's, under IDENTIFIER, time-stamped by Apple, with the hardened
# runtime: read back from the file, never taken from codesign's exit.
check_signature() {
  local path="$1" want_id="$2" label="$3" details want
  codesign --verify --strict --verbose=2 "$path" || fail "the signature of $label does not verify"
  details="$(codesign -dvv "$path" 2>&1)" || fail "codesign cannot read the signature of $label"
  grep -qxF "Authority=$ident_name" <<< "$details" || fail "the signature of $label lacks Authority=$ident_name"
  grep -qxF "Identifier=$want_id" <<< "$details" || fail "the signature of $label lacks Identifier=$want_id"
  for want in "Timestamp=" "(runtime)"; do
    [[ "$details" == *"$want"* ]] || fail "the signature of $label lacks $want"
  done
}

signed="$work/signed"
rm -rf "$signed"
mkdir -p "$signed/bin"
while IFS= read -r name; do
  cp "$(source_of "$name")" "$signed/bin/$name"
  chmod 0755 "$signed/bin/$name"
  id="$(identifier_of "$name")"
  codesign --force --options runtime --timestamp --identifier "$id" \
    --entitlements "$work/entitlements.plist" --sign "$ident_hash" "$signed/bin/$name" \
    || fail "codesign could not sign $name"
  check_signature "$signed/bin/$name" "$id" "$name"
  say "✅ $name signed as $id, hardened runtime, Apple time stamp"
done < "$lists/bare"
if (( ${#app_tiers[@]} > 0 )); then
  cp -R "$stage/$app_from/$app" "$signed/$app"
  # The bundle is signed as one: its executable's signature binds the
  # Info.plist and seals the resources, so it is not the bare uffs's.
  codesign --force --options runtime --timestamp \
    --entitlements "$work/entitlements.plist" --sign "$ident_hash" "$signed/$app" \
    || fail "codesign could not sign $app"
  check_signature "$signed/$app" "$app_id" "$app"
  [[ -f "$signed/$app/Contents/_CodeSignature/CodeResources" ]] || fail "codesign left $app without Contents/_CodeSignature/CodeResources"
  say "✅ $app signed as $app_id, sealed, hardened runtime, Apple time stamp"
fi

step "Notarizing (Apple's notary service; usually minutes)"
notary="$work/notarize"
rm -rf "$notary"
mkdir -p "$notary/uffs"
while IFS= read -r name; do
  cp "$signed/bin/$name" "$notary/uffs/"
done < "$lists/bare"
if (( ${#app_tiers[@]} > 0 )); then
  cp -R "$signed/$app" "$notary/uffs/$app"
fi
ditto -c -k --keepParent "$notary/uffs" "$notary/uffs-notarize.zip"
if ! submitted="$(xcrun notarytool submit "$notary/uffs-notarize.zip" --keychain-profile "$profile" \
      --wait --timeout 30m --output-format json)"; then
  printf '%s\n' "$submitted" >&2
  fail "the notary service did not take the submission"
fi
parsed="$(python3 -c 'import json, sys; answer = json.loads(sys.argv[1]); print(answer.get("id", "-"), answer.get("status", "-"))' "$submitted")" \
  || fail "the notary service's answer is no JSON: $submitted"
read -r submission status <<< "$parsed"
if [[ "$status" != "Accepted" ]]; then
  xcrun notarytool log "$submission" --keychain-profile "$profile" >&2 || printf '   (the notary log of %s could not be read)\n' "$submission" >&2
  fail "the notary service answered '$status' for submission $submission"
fi
say "✅ notarized: submission $submission accepted"

# Gatekeeper's own verdict on what a user will run.
gatekeeper() {
  local label="$1" verdict
  shift
  verdict="$(spctl --assess "$@" 2>&1)" || { printf '%s\n' "$verdict" >&2; fail "Gatekeeper refuses $label"; }
  [[ "$verdict" == *"source=Notarized Developer ID"* ]] || { printf '%s\n' "$verdict" >&2; fail "Gatekeeper does not see $label as notarized"; }
}
while IFS= read -r name; do
  gatekeeper "$name" --type open --context context:primary-signature --verbose=2 "$signed/bin/$name"
done < "$lists/bare"
if (( ${#app_tiers[@]} > 0 )); then
  gatekeeper "$app" --type execute --verbose=2 "$signed/$app"
  # The ticket goes into the bundle, so it opens on a Mac that is
  # offline (a bare binary has no place for one; Gatekeeper asks Apple).
  # Apple's ticket servers can trail the notary's answer by a moment.
  stapled=0
  for attempt in 1 2 3 4 5 6; do
    if xcrun stapler staple "$signed/$app"; then
      stapled=1
      break
    fi
    say "   the ticket of $app is not served yet (attempt $attempt of 6); waiting 20 s"
    sleep 20
  done
  (( stapled == 1 )) || fail "the notarization ticket could not be stapled to $app"
  xcrun stapler validate "$signed/$app" || fail "the ticket stapled to $app does not validate"
  [[ -f "$signed/$app/Contents/CodeResources" ]] || fail "stapler left $app without Contents/CodeResources"
  check_signature "$signed/$app" "$app_id" "$app (stapled)"
fi
say "✅ Gatekeeper accepts every executable as Notarized Developer ID"

# ─── 5. The archives and the lists, again ─────────────────────────────
step "The archives packed again, the checksum lists written again"

out="$work/out"
rm -rf "$out"
cp -R "$orig" "$out"
for raw in "${raw_assets[@]}"; do
  cp "$signed/bin/${raw%-"$platform"}" "$out/$raw"
done
unpacked="$work/unpacked"
for base in "${tiers[@]}"; do
  while IFS= read -r name; do
    cp "$signed/bin/$name" "$stage/$base/$name"
  done < "$lists/$base.bare"
  : > "$lists/$base.expected"
  cat "$lists/$base.bare" >> "$lists/$base.expected"
  if [[ -d "$stage/$base/$app" ]]; then
    rm -rf "${stage:?}/$base/$app"
    cp -R "$signed/$app" "$stage/$base/$app"
    printf '%s\n' "$app_exe" "$app/Contents/_CodeSignature" "$app/Contents/_CodeSignature/CodeResources" "$app/Contents/CodeResources" >> "$lists/$base.expected"
  fi
  bash "$pack" "$stage/$base" "$out/$base.zip" "$epoch"

  # What the new archive holds, read back from the archive itself: the
  # files of the old one, with the signed files changed and the bundle's
  # seal and ticket added, and nothing else.
  rm -rf "$unpacked"
  mkdir -p "$unpacked"
  (cd "$unpacked" && TZ=UTC env -u UNZIP -u UNZIPOPT unzip -q "$out/$base.zip")
  manifest_of "$unpacked/$base" > "$lists/$base.after"
  differing="$(LC_ALL=C comm -3 <(LC_ALL=C sort "$lists/$base.before") <(LC_ALL=C sort "$lists/$base.after") \
    | sed -e 's/^[[:space:]]*//' -e 's/^d //' -e 's/^f [x-] [0-9a-f]* //' | LC_ALL=C sort -u)"
  wanted_paths="$(LC_ALL=C sort -u "$lists/$base.expected")"
  if [[ "$differing" != "$wanted_paths" ]]; then
    printf '   differing:\n%s\n   expected:\n%s\n' "$differing" "$wanted_paths" >&2
    fail "the rebuilt $base.zip does not differ from release.yml's in the signed files alone"
  fi
done
rm -rf "$unpacked"
bash "$sums" "$out"

# Only the macOS lines may change, and each of them must.
changed="$(LC_ALL=C comm -13 <(LC_ALL=C sort "$orig/CHECKSUMS.txt") <(LC_ALL=C sort "$out/CHECKSUMS.txt") | sed -n 's/^[0-9a-f]*  \.\///p' | LC_ALL=C sort)"
expected="$(printf '%s\n' "${macos_assets[@]}" | LC_ALL=C sort)"
[[ "$changed" == "$expected" ]] || fail "the new CHECKSUMS.txt changes $(tr '\n' ' ' <<< "$changed")instead of the ${#macos_assets[@]} macOS assets"
say "✅ CHECKSUMS.txt and SHA256SUMS differ in the ${#macos_assets[@]} macOS lines alone; each archive differs in its signed files alone"

# ─── 6. Upload, check, publish, dispatch ──────────────────────────────
step "Replacing ${#replaced_assets[@]} assets on the draft"

replace=()
for name in "${replaced_assets[@]}"; do
  replace+=("$out/$name")
  cp "$out/$name" "$uploaded/$(sha256_of "$out/$name")"
done
gh release upload "$tag" --repo "$repo" --clobber "${replace[@]}" || fail "the upload to the draft did not finish"

check="$work/check"
rm -rf "$check"
patterns=()
for name in "${replaced_assets[@]}"; do
  patterns+=(--pattern "$name")
done
gh release download "$tag" --repo "$repo" --dir "$check" "${patterns[@]}" || fail "the replaced assets could not be read back"
for name in "${replaced_assets[@]}"; do
  cmp -s "$check/$name" "$out/$name" || fail "the draft's $name is not the file uploaded"
done
say "✅ the draft holds the signed files"

step "Publishing $tag"
gh release edit "$tag" --repo "$repo" --draft=false || fail "the release could not be published"
now="$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft)" || refuse "gh cannot read the release $tag after publishing it"
[[ "$now" == "false" ]] || fail "GitHub still shows $tag as a draft"
say "✅ $tag is published"

step "The package managers (as release.yml dispatches them when LANE_CODESIGN is off)"
missed=()
dispatch() {
  local workflow="$1" input="$2"
  if [[ "${repo%%/*}" != "$canonical_owner" ]]; then
    say "   $repo is no repository of $canonical_owner: $workflow not dispatched"
    return 0
  fi
  if gh workflow run "$workflow" --repo "$repo" --ref "$default_branch" -f "$input=$tag"; then
    say "✅ $workflow dispatched for $tag"
  else
    missed+=("gh workflow run $workflow --repo $repo --ref $default_branch -f $input=$tag")
  fi
}
if lane_on LANE_BREW; then
  dispatch brew-publish.yml release-tag
else
  say "   LANE_BREW is off: brew-publish.yml not dispatched"
fi
dispatch winget-publish.yml release-tag
dispatch release-plz.yml publish_tag
if (( ${#missed[@]} > 0 )); then
  printf '❌ %s is published, but these dispatches failed; run them by hand:\n' "$tag" >&2
  printf '     %s\n' "${missed[@]}" >&2
  exit 1
fi

printf '\n✅ %s: macOS binaries signed by %s and notarized; the release is published.\n' "$tag" "$ident_name"
