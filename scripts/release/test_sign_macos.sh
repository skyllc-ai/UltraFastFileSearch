#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
#
# The tests of scripts/release/sign_macos.sh (`just release-sign-macos`),
# pack_zip.sh and checksums.sh (`just test-release-scripts`).  Each case
# builds a draft release the way release.yml builds one with
# LANE_CODESIGN on (pack_zip.sh for the three macOS archives,
# checksums.sh for the lists, every asset attested), puts its own `gh`,
# `codesign`, `xcrun`, `security`, `spctl`, `ditto`, `gopass`, `uname`
# and `sleep` first on the PATH (they answer from the case's files and
# write down every call), runs the script, and checks what it did: every
# refusal stops it before anything is signed or uploaded, a failed
# notarization leaves the draft a draft and a second run finishes it,
# and a run that passes replaces exactly the macOS assets and the two
# lists, publishes, and dispatches the workflows release.yml would have.
# No Apple tool, key or keychain and nothing on GitHub is touched.  Exit
# 1 when a case fails.
#
# The last cases are notes_signed_macos.py's: the notes release.yml
# writes still hold the two places it rewrites for a signed release.
#
# The stand-in executables are files that begin with the four bytes of a
# 64-bit Mach-O, which is how sign_macos.sh tells an executable from the
# other files of an archive; the stand-in `codesign` appends a line
# naming the identity and the identifier it was given.

set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
script="$repo/scripts/release/sign_macos.sh"
pack="$repo/scripts/release/pack_zip.sh"
sums="$repo/scripts/release/checksums.sh"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

failed=0
count=0
tag=v0.7.0
commit=1111111111111111111111111111111111111111
commit_date=2026-11-24T10:00:01Z
epoch="$(python3 -c 'import sys, datetime; print(int(datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc).timestamp()))' "$commit_date")"
hash1=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
hash2=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB
ident="Developer ID Application: Sky, LLC. (TEAM123456)"
slug="skyllc-ai/UltraFastFileSearch"
bundle_id="com.skyllc.uffs"

sha() {
  local digest rest
  if command -v sha256sum >/dev/null; then
    read -r digest rest < <(sha256sum "$1")
  else
    read -r digest rest < <(shasum -a 256 "$1")
  fi
  printf '%s\n' "$digest"
}

# A stand-in executable: the Mach-O magic, then a line that names it.
macho() {
  printf '\317\372\355\376 the %s executable\n' "$2" > "$1"
  chmod +x "$1"
}

# ─── The stand-ins ────────────────────────────────────────────────────
bin="$scratch/bin"
mkdir -p "$bin"

cat > "$bin/gh" <<'GH'
#!/usr/bin/env bash
set -euo pipefail
printf 'gh %s\n' "$*" >> "$CALLS"
sub="$1 $2"
shift 2
# The flags every call may carry, and the rest in order.
args=()
patterns=()
dir=""
source_ref=""
source_digest=""
signer=""
named_repo=""
while (( $# > 0 )); do
  case "$1" in
    --repo|-R) named_repo="$2"; shift ;;
    --jq|-q|--json|-H|--ref) shift ;;
    --dir) dir="$2"; shift ;;
    --pattern) patterns+=("$2"); shift ;;
    --signer-workflow) signer="$2"; shift ;;
    --source-ref) source_ref="$2"; shift ;;
    --source-digest) source_digest="$2"; shift ;;
    -f) shift ;;
    --clobber|--draft=false) ;;
    *) args+=("$1") ;;
  esac
  shift
done
r="$(cat "$FIX/repo")"
need() { [[ -f "$FIX/$1" ]] || { printf 'HTTP 404: Not Found\n' >&2; exit 1; }; cat "$FIX/$1"; }
case "$sub" in
  "repo view")
    if (( ${#args[@]} > 0 )); then printf 'main\n'; else printf '%s\n' "$r"; fi ;;
  "variable list") cat "$FIX/vars" ;;
  "api repos/$r/git/ref/tags/"*) need ref ;;
  "api repos/$r/git/tags/"*) need tagobj ;;
  "api repos/$r/compare/"*) need relation ;;
  "api repos/$r/commits/"*) need commit-date ;;
  "api repos/$r/contents/"*) need entitlements.plist ;;
  "release view") need isdraft ;;
  "release download")
    mkdir -p "$dir"
    for path in "$FIX/release"/*; do
      name="${path##*/}"
      if (( ${#patterns[@]} > 0 )); then
        keep=0
        for p in "${patterns[@]}"; do
          if [[ "$p" == "$name" ]]; then keep=1; fi
        done
        (( keep )) || continue
      fi
      cp "$path" "$dir/$name"
    done ;;
  "release upload")
    [[ ! -f "$FIX/refuse-upload" ]] || { printf 'HTTP 502\n' >&2; exit 1; }
    for path in "${args[@]:1}"; do cp "$path" "$FIX/release/${path##*/}"; done
    # An upload that stores other bytes than it was given, for the case
    # that must read the draft back.
    if [[ -f "$FIX/upload-corrupts" ]]; then printf 'x' >> "$FIX/release/CHECKSUMS.txt"; fi ;;
  "release edit")
    [[ ! -f "$FIX/refuse-publish" ]] || { printf 'HTTP 502\n' >&2; exit 1; }
    [[ -f "$FIX/publish-changes-nothing" ]] || printf 'false\n' > "$FIX/isdraft" ;;
  "attestation verify")
    file="${args[0]}"
    [[ "$named_repo" == "$r" && "$signer" == "$r/.github/workflows/release.yml" ]] || { printf 'wrong identity\n' >&2; exit 1; }
    [[ "$source_ref" == "$(cat "$FIX/attest-ref")" ]] || { printf 'source ref differs\n' >&2; exit 1; }
    [[ "$source_digest" == "$(cat "$FIX/attest-commit")" ]] || { printf 'source digest differs\n' >&2; exit 1; }
    if command -v sha256sum >/dev/null; then read -r h _ < <(sha256sum "$file"); else read -r h _ < <(shasum -a 256 "$file"); fi
    grep -qx "$h" "$FIX/attested" || { printf 'no attestation for %s\n' "$file" >&2; exit 1; } ;;
  "workflow run") ;;
  *) printf 'gh stand-in: no answer for %s\n' "$sub" >&2; exit 99 ;;
esac
GH

cat > "$bin/codesign" <<'CS'
#!/usr/bin/env bash
set -euo pipefail
# The stand-in executables begin with bytes that are no text in any
# UTF-8 locale; sed and grep read them as bytes.
export LC_ALL=C
printf 'codesign %s\n' "$*" >> "$CALLS"
target="${*: -1}"
# A bundle is signed through its executable; its identifier is the one
# its Info.plist names unless the call names another.
file="$target"
plist_id=""
if [[ -d "$target" ]]; then
  file="$target/Contents/MacOS/uffs"
  plist_id="$(sed -n 's/.*<key>CFBundleIdentifier<\/key><string>\([^<]*\)<\/string>.*/\1/p' "$target/Contents/Info.plist")"
fi
case "$1" in
  --force)
    identity=""
    identifier="$plist_id"
    while (( $# > 1 )); do
      case "$1" in --sign) identity="$2" ;; --identifier) identifier="$2" ;; esac
      shift
    done
    # A codesign that answers success and changes nothing, for the case
    # that must notice a binary left as it was.
    if [[ ! -f "$FIX/codesign-changes-nothing" ]]; then
      printf '\nSIGNED %s %s\n' "$identity" "$identifier" >> "$file"
      if [[ -d "$target" ]]; then
        mkdir -p "$target/Contents/_CodeSignature"
        printf 'the seal of %s\n' "$identifier" > "$target/Contents/_CodeSignature/CodeResources"
      fi
    fi ;;
  --verify) [[ -f "$FIX/codesign-changes-nothing" ]] || grep -q '^SIGNED ' "$file" ;;
  -dvv)
    identifier="$(cat "$FIX/unsigned-identifier")"
    if [[ ! -f "$FIX/codesign-changes-nothing" ]]; then
      grep -q '^SIGNED ' "$file" || { printf '%s: code object is not signed at all\n' "$file" >&2; exit 1; }
      identifier="$(sed -n 's/^SIGNED [^ ]* //p' "$file" | tail -n 1)"
    fi
    runtime="flags=0x10000(runtime)"
    [[ ! -f "$FIX/no-runtime" ]] || runtime="flags=0x2(adhoc)"
    printf 'Identifier=%s\nCodeDirectory v=20500 size=1 %s hashes=1\nAuthority=%s\nTimestamp=24 Nov 2026\nTeamIdentifier=TEAM123456\n' "$identifier" "$runtime" "$(cat "$FIX/ident-name")" >&2 ;;
  *) exit 99 ;;
esac
CS

cat > "$bin/xcrun" <<'XC'
#!/usr/bin/env bash
set -euo pipefail
printf 'xcrun %s\n' "$*" >> "$CALLS"
case "$1 $2" in
  "notarytool history") [[ -f "$FIX/profile-ok" ]] || { printf 'No Keychain password item found for profile\n' >&2; exit 69; } ;;
  "notarytool submit") cat "$FIX/notary-answer" ;;
  "notarytool log") printf '{"issues": [{"message": "The binary is not signed."}]}\n' ;;
  "stapler staple")
    # The ticket servers trail the notary: refuse as often as the case
    # says, then staple.
    left="$(cat "$FIX/staple-refusals")"
    if (( left > 0 )); then
      printf '%s\n' "$((left - 1))" > "$FIX/staple-refusals"
      printf 'CloudKit query for %s failed\n' "$3" >&2
      exit 65
    fi
    printf 'the ticket\n' > "$3/Contents/CodeResources" ;;
  "stapler validate") [[ -f "$3/Contents/CodeResources" ]] ;;
  *) exit 99 ;;
esac
XC

cat > "$bin/spctl" <<'SP'
#!/usr/bin/env bash
set -euo pipefail
printf 'spctl %s\n' "$*" >> "$CALLS"
if [[ -f "$FIX/gatekeeper-unnotarized" ]]; then
  printf '%s: accepted\nsource=Developer ID\n' "${*: -1}" >&2
  exit 0
fi
if [[ -f "$FIX/gatekeeper-refuses" ]]; then
  printf '%s: rejected\nsource=Unnotarized Developer ID\n' "${*: -1}" >&2
  exit 3
fi
printf '%s: accepted\nsource=Notarized Developer ID\n' "${*: -1}" >&2
SP

cat > "$bin/security" <<'SE'
#!/usr/bin/env bash
set -euo pipefail
printf 'security %s\n' "$*" >> "$CALLS"
cat "$FIX/identities"
SE

cat > "$bin/gopass" <<'GO'
#!/usr/bin/env bash
set -euo pipefail
printf 'gopass %s\n' "$*" >> "$CALLS"
case "$1" in
  ls) if [[ -f "$FIX/gopass-identity" ]]; then printf 'keys/apple/signing-identity\n'; fi ;;
  show) cat "$FIX/gopass-identity" ;;
  *) exit 99 ;;
esac
GO

cat > "$bin/ditto" <<'DI'
#!/usr/bin/env bash
set -euo pipefail
printf 'ditto %s\n' "$*" >> "$CALLS"
src="${*: -2:1}"
dst="${*: -1}"
(cd "$(dirname "$src")" && zip -qr "$dst" "$(basename "$src")")
DI

cat > "$bin/uname" <<'UN'
#!/usr/bin/env bash
cat "$FIX/uname"
UN

cat > "$bin/sleep" <<'SL'
#!/usr/bin/env bash
printf 'sleep %s\n' "$*" >> "$CALLS"
SL
chmod +x "$bin"/*

# ─── The draft release, as release.yml makes it ───────────────────────
tiers=(uffs-macos-arm64-min uffs-macos-arm64 uffs-macos-arm64-full)
engine=(uffs uffsd uffsmcp uffs-mft uffs-update)
diag=(uffs-analyze-diff uffs-scan-mft-magic)
plain_docs=(LICENSE DEMO-LICENSE.txt)

base="$scratch/base"
mkdir -p "$base/release" "$base/stage" "$base/built"
for name in "${engine[@]}" "${diag[@]}" uffs-tui; do
  macho "$base/built/$name" "$name"
done
for name in "${engine[@]}"; do
  cp "$base/built/$name" "$base/release/$name-macos-arm64"
done
# The tiers of release.yml's stage_bundle, for the macOS target.
stage_tier() {
  local zipbase="$1" tier="$2" folder="$base/stage/$1" name
  mkdir -p "$folder/assets"
  case "$tier" in
    min) for name in uffs uffsd uffs-update; do cp "$base/built/$name" "$folder/"; done ;;
    normal) for name in "${engine[@]}"; do cp "$base/built/$name" "$folder/"; done ;;
    full) for name in "${engine[@]}" "${diag[@]}"; do cp "$base/built/$name" "$folder/"; done ;;
  esac
  cp "$base/built/uffs-tui" "$folder/"
  for name in "${plain_docs[@]}"; do printf '%s of UFFS\n' "$name" > "$folder/$name"; done
  if [[ "$tier" != "min" ]]; then
    for name in README.md TRADEMARK.md CHANGELOG.md; do printf '%s of UFFS\n' "$name" > "$folder/$name"; done
    printf 'icns\n' > "$folder/assets/uffs.icns"
    printf 'png\n' > "$folder/assets/uffs-hero-1024.png"
    mkdir -p "$folder/packaging/macos" "$folder/UFFS.app/Contents/MacOS" "$folder/UFFS.app/Contents/Resources"
    printf 'plist template\n' > "$folder/packaging/macos/Info.plist.in"
    printf '#!/usr/bin/env bash\n' > "$folder/packaging/macos/bundle.sh"
    chmod +x "$folder/packaging/macos/bundle.sh"
    cp "$base/built/uffs" "$folder/UFFS.app/Contents/MacOS/uffs"
    printf 'icns\n' > "$folder/UFFS.app/Contents/Resources/uffs.icns"
    printf '<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string><key>CFBundleExecutable</key><string>uffs</string></dict></plist>\n' "$bundle_id" > "$folder/UFFS.app/Contents/Info.plist"
  fi
}
stage_tier uffs-macos-arm64-min min
stage_tier uffs-macos-arm64 normal
stage_tier uffs-macos-arm64-full full
for zipbase in "${tiers[@]}"; do
  bash "$pack" "$base/stage/$zipbase" "$base/release/$zipbase.zip" "$epoch"
done
others=(uffs-linux-x64 uffsd-linux-x64 uffs-linux-x64.zip uffs-linux-x64-min.zip uffs-windows-x64.exe
  uffs-broker-windows-x64.exe uffs-windows-x64.zip sbom-uffs-cli.cdx.json)
for name in "${others[@]}"; do
  printf 'the asset %s\n' "$name" > "$base/release/$name"
done
bash "$sums" "$base/release"
for path in "$base/release"/*; do sha "$path"; done > "$base/attested"
printf '%s\n' "$slug" > "$base/repo"
printf 'ENABLE_CRATES_IO_PUBLISH=true\nLANE_CODESIGN=true\nLANE_BREW=true\n' > "$base/vars"
# The tag release.yml makes itself: a ref that names the commit.
printf 'commit %s\n' "$commit" > "$base/ref"
printf 'identical\n' > "$base/relation"
printf '%s\n' "$commit_date" > "$base/commit-date"
printf '%s\n' "$commit" > "$base/attest-commit"
printf 'refs/heads/main\n' > "$base/attest-ref"
printf '<?xml version="1.0"?>\n<plist version="1.0"><dict/></plist>\n' > "$base/entitlements.plist"
printf 'true\n' > "$base/isdraft"
printf '  1) %s "%s"\n     1 valid identities found\n' "$hash1" "$ident" > "$base/identities"
printf '%s\n' "$ident" > "$base/ident-name"
printf 'uffs-adhoc\n' > "$base/unsigned-identifier"
touch "$base/profile-ok"
printf '0\n' > "$base/staple-refusals"
printf '{"id": "sub-1", "status": "Accepted", "message": "Processing complete"}\n' > "$base/notary-answer"
printf 'Darwin\n' > "$base/uname"
rm -rf "$base/built"

# ─── The harness ──────────────────────────────────────────────────────
case_dir=""
out=""
code=0
name=""
start() {
  count=$((count + 1))
  name="$1"
  case_dir="$scratch/case-$count"
  cp -R "$base" "$case_dir"
  : > "$case_dir/calls"
}
run() {
  code=0
  : > "$case_dir/calls"
  out="$(FIX="$case_dir" CALLS="$case_dir/calls" PATH="$bin:$PATH" "$BASH" "$script" "$@" --workdir "$case_dir/work" 2>&1)" || code=$?
}
bad() {
  printf '❌ %s: %s\n' "$name" "$1"
  printf '%s\n' "$out" | sed 's/^/   | /'
  failed=1
}
expect_code() { [[ "$code" == "$1" ]] || bad "exit $code, expected $1"; }
expect_out() { [[ "$out" == *"$1"* ]] || bad "the output lacks: $1"; }
expect_no_out() { if [[ "$out" == *"$1"* ]]; then bad "the output has: $1"; fi; }
expect_call() { grep -qF -- "$1" "$case_dir/calls" || bad "no call: $1"; }
expect_no_call() { if grep -qF -- "$1" "$case_dir/calls"; then bad "an unwanted call: $1"; fi; }
# The draft still holds release.yml's files, every one.
expect_untouched() {
  local path
  for path in "$base/release"/*; do
    cmp -s "$path" "$case_dir/release/${path##*/}" || bad "${path##*/} was changed on the draft"
  done
}
# A refusal: exit 1 with the reason, and nothing signed, sent, published.
expect_refused() {
  expect_code 1
  expect_out "$1"
  expect_no_call "codesign --force"
  expect_no_call "notarytool submit"
  expect_no_call "gh release upload"
  expect_no_call "gh release edit"
  expect_no_call "gh workflow run"
  if [[ -f "$case_dir/isdraft" && "$(cat "$case_dir/isdraft")" == "false" && "$(cat "$base/isdraft")" == "true" && ! -f "$case_dir/was-published" ]]; then
    bad "the release was published"
  fi
}
# A failure after the signing began: the draft stays a draft, and says so.
expect_still_draft() {
  expect_code 1
  expect_out "$1"
  expect_out "is still a draft"
  expect_no_call "gh release edit"
  expect_no_call "gh workflow run"
  [[ "$(cat "$case_dir/isdraft")" == "true" ]] || bad "the release was published"
}
signed_line() { printf 'SIGNED %s %s' "$hash1" "$1"; }
identifier_for() {
  if [[ "$1" == "uffs" ]]; then printf '%s\n' "$bundle_id"; else printf '%s.%s\n' "$bundle_id" "$1"; fi
}
# A run that passed: the macOS assets and the lists replaced, the rest
# untouched, every archive changed in its signed files alone, the release
# published, the workflows dispatched.
expect_published() {
  expect_code 0
  expect_out "is published"
  local asset zipbase check="$case_dir/verify" before="$case_dir/before" entry
  for asset in "${others[@]}"; do
    cmp -s "$case_dir/release/$asset" "$base/release/$asset" || bad "$asset was changed"
  done
  for asset in "${engine[@]}"; do
    [[ "$(tail -n 1 "$case_dir/release/$asset-macos-arm64")" == "$(signed_line "$(identifier_for "$asset")")" ]] \
      || bad "$asset-macos-arm64 is not the binary signed as $(identifier_for "$asset")"
  done
  rm -rf "$check" "$before"
  mkdir -p "$check" "$before"
  for zipbase in "${tiers[@]}"; do
    (cd "$check" && unzip -q "$case_dir/release/$zipbase.zip")
    (cd "$before" && unzip -q "$base/release/$zipbase.zip")
    # Every file of the old archive is in the new one; the executables
    # are the signed ones, the rest the same bytes.
    while IFS= read -r entry; do
      [[ -f "$before/$entry" ]] || continue
      if [[ ! -f "$check/$entry" ]]; then
        bad "$zipbase.zip lost $entry"
      elif [[ "$(od -An -tx1 -N4 "$before/$entry" | tr -d ' \n')" == "cffaedfe" ]]; then
        grep -q "^SIGNED $hash1 " "$check/$entry" || bad "the $entry of $zipbase.zip is not signed"
      else
        cmp -s "$before/$entry" "$check/$entry" || bad "$zipbase.zip changed $entry"
      fi
    done < <(unzip -Z1 "$base/release/$zipbase.zip")
    for asset in uffs uffsd uffs-update; do
      cmp -s "$check/$zipbase/$asset" "$case_dir/release/$asset-macos-arm64" || bad "$zipbase.zip holds another $asset than the raw asset"
    done
    [[ "$(tail -n 1 "$check/$zipbase/uffs-tui")" == "$(signed_line "$bundle_id.uffs-tui")" ]] || bad "the uffs-tui of $zipbase.zip is not signed as $bundle_id.uffs-tui"
    # The entries: the old ones, and for a tier with the bundle its seal
    # and its ticket.
    if [[ "$zipbase" == "uffs-macos-arm64-min" ]]; then
      diff <(unzip -Z1 "$base/release/$zipbase.zip") <(unzip -Z1 "$case_dir/release/$zipbase.zip") > /dev/null || bad "$zipbase.zip holds other entries"
    else
      diff <( { unzip -Z1 "$base/release/$zipbase.zip"; printf '%s\n' "$zipbase/UFFS.app/Contents/CodeResources" "$zipbase/UFFS.app/Contents/_CodeSignature/" "$zipbase/UFFS.app/Contents/_CodeSignature/CodeResources"; } | LC_ALL=C sort) \
        <(unzip -Z1 "$case_dir/release/$zipbase.zip") > /dev/null || bad "$zipbase.zip holds other entries than the old ones, the seal and the ticket"
      [[ "$(tail -n 1 "$check/$zipbase/UFFS.app/Contents/MacOS/uffs")" == "$(signed_line "$bundle_id")" ]] || bad "the UFFS.app of $zipbase.zip is not signed as $bundle_id"
      cmp -s "$check/$zipbase/UFFS.app/Contents/CodeResources" <(printf 'the ticket\n') || bad "the UFFS.app of $zipbase.zip carries no ticket"
    fi
  done
  for asset in uffsmcp uffs-mft; do
    cmp -s "$check/uffs-macos-arm64/$asset" "$case_dir/release/$asset-macos-arm64" || bad "uffs-macos-arm64.zip holds another $asset than the raw asset"
  done
  for asset in "${diag[@]}"; do
    [[ "$(tail -n 1 "$check/uffs-macos-arm64-full/$asset")" == "$(signed_line "$bundle_id.$asset")" ]] || bad "the $asset of the full tier is not signed as $bundle_id.$asset"
  done
  # One notarized submission holds what the archives hold: the copies
  # of one binary are the same bytes everywhere.
  cmp -s "$check/uffs-macos-arm64-min/uffs-tui" "$check/uffs-macos-arm64-full/uffs-tui" || bad "the tiers hold different uffs-tui"
  cmp -s "$check/uffs-macos-arm64/UFFS.app/Contents/MacOS/uffs" "$check/uffs-macos-arm64-full/UFFS.app/Contents/MacOS/uffs" || bad "the tiers hold different UFFS.app"
  if command -v sha256sum > /dev/null; then
    (cd "$case_dir/release" && sha256sum -c --status CHECKSUMS.txt) || bad "CHECKSUMS.txt does not match the published files"
  else
    (cd "$case_dir/release" && shasum -a 256 -c --status CHECKSUMS.txt) || bad "CHECKSUMS.txt does not match the published files"
  fi
  cmp -s "$case_dir/release/CHECKSUMS.txt" "$case_dir/release/SHA256SUMS" || bad "SHA256SUMS is not CHECKSUMS.txt"
  local changed
  changed="$(LC_ALL=C comm -13 <(LC_ALL=C sort "$base/release/CHECKSUMS.txt") <(LC_ALL=C sort "$case_dir/release/CHECKSUMS.txt") | sed 's/^[0-9a-f]*  //' | LC_ALL=C sort | tr '\n' ' ')"
  [[ "$changed" == "./uffs-macos-arm64 ./uffs-macos-arm64-full.zip ./uffs-macos-arm64-min.zip ./uffs-macos-arm64.zip ./uffs-mft-macos-arm64 ./uffs-update-macos-arm64 ./uffsd-macos-arm64 ./uffsmcp-macos-arm64 " ]] || bad "CHECKSUMS.txt changed in: $changed"
  [[ "$(cat "$case_dir/isdraft")" == "false" ]] || bad "the release is still a draft"
  # The order: upload, then publish, then the dispatches.
  local upload publish winget
  upload="$(awk '/^gh release upload/ { n = NR } END { print n }' "$case_dir/calls")"
  publish="$(awk '/^gh release edit/ { n = NR } END { print n }' "$case_dir/calls")"
  winget="$(awk '/^gh workflow run winget-publish.yml/ { n = NR } END { print n }' "$case_dir/calls")"
  if [[ -z "$upload" || -z "$publish" || -z "$winget" ]] || (( upload > publish || publish > winget )); then
    bad "not upload, publish, dispatch in that order"
  fi
  expect_call "gh workflow run winget-publish.yml --repo $slug --ref main -f release-tag=$tag"
  expect_call "gh workflow run release-plz.yml --repo $slug --ref main -f publish_tag=$tag"
  # One signature per binary and one for the bundle, and one submission.
  [[ "$(grep -c '^codesign --force' "$case_dir/calls")" == 9 ]] || bad "not 8 binaries and one bundle signed: $(grep -c '^codesign --force' "$case_dir/calls")"
  [[ "$(grep -c '^xcrun notarytool submit' "$case_dir/calls")" == 1 ]] || bad "not one notary submission"
}

# ─── pack_zip.sh and checksums.sh ─────────────────────────────────────
start "pack_zip.sh packs the same bytes from the same files"
mkdir -p "$case_dir/a/uffs-macos-arm64/assets" "$case_dir/a/uffs-macos-arm64/UFFS.app/Contents/MacOS"
printf 'bin\n' > "$case_dir/a/uffs-macos-arm64/uffs"
chmod 0700 "$case_dir/a/uffs-macos-arm64/uffs"
printf 'app\n' > "$case_dir/a/uffs-macos-arm64/UFFS.app/Contents/MacOS/uffs"
chmod 0755 "$case_dir/a/uffs-macos-arm64/UFFS.app/Contents/MacOS/uffs"
for doc in README.md LICENSE CHANGELOG.md a-z z-a; do printf '%s\n' "$doc" > "$case_dir/a/uffs-macos-arm64/$doc"; done
chmod 0600 "$case_dir/a/uffs-macos-arm64/LICENSE"
bash "$pack" "$case_dir/a/uffs-macos-arm64" "$case_dir/one.zip" "$epoch"
# The same files, made in another order, at another time, in another
# zone, with other modes: the same archive.
mkdir -p "$case_dir/b/uffs-macos-arm64"
for doc in z-a a-z CHANGELOG.md LICENSE README.md; do printf '%s\n' "$doc" > "$case_dir/b/uffs-macos-arm64/$doc"; done
mkdir -p "$case_dir/b/uffs-macos-arm64/UFFS.app/Contents/MacOS" "$case_dir/b/uffs-macos-arm64/assets"
printf 'app\n' > "$case_dir/b/uffs-macos-arm64/UFFS.app/Contents/MacOS/uffs"
chmod 0555 "$case_dir/b/uffs-macos-arm64/UFFS.app/Contents/MacOS/uffs"
printf 'bin\n' > "$case_dir/b/uffs-macos-arm64/uffs"
chmod 0755 "$case_dir/b/uffs-macos-arm64/uffs"
chmod 0700 "$case_dir/b/uffs-macos-arm64/assets"
TZ=UTC touch -t 203001010000.00 "$case_dir/b/uffs-macos-arm64/README.md"
(cd "$case_dir/b" && TZ=Asia/Tokyo bash "$pack" uffs-macos-arm64 ../two.zip "$epoch")
out=""
cmp -s "$case_dir/one.zip" "$case_dir/two.zip" || bad "two packings of the same files differ"
listed="$(unzip -Z1 "$case_dir/one.zip" | tr '\n' ' ')"
[[ "$listed" == "uffs-macos-arm64/ uffs-macos-arm64/CHANGELOG.md uffs-macos-arm64/LICENSE uffs-macos-arm64/README.md uffs-macos-arm64/UFFS.app/ uffs-macos-arm64/UFFS.app/Contents/ uffs-macos-arm64/UFFS.app/Contents/MacOS/ uffs-macos-arm64/UFFS.app/Contents/MacOS/uffs uffs-macos-arm64/a-z uffs-macos-arm64/assets/ uffs-macos-arm64/uffs uffs-macos-arm64/z-a " ]] \
  || bad "the entries are not the root, then every path in byte order with the empty folder kept: $listed"
# No extra field in any entry (no owner, no second time stamp), the
# commit's time on each, and one mode per kind.
verbose="$(unzip -Zv "$case_dir/one.zip")"
extras="$(grep -c 'extra field' <<< "$verbose")" || bad "zipinfo names no extra-field length to check"
empty="$(grep -c 'extra field.* 0 bytes' <<< "$verbose")" || bad "no entry without an extra field"
[[ "$extras" == "$empty" ]] || bad "an entry carries an extra field"
modes="$(unzip -Z "$case_dir/one.zip" | awk '$1 ~ /^[-d]/ { print $1 }' | LC_ALL=C sort -u | tr '\n' ' ')"
[[ "$modes" == "-rw-r--r-- -rwxr-xr-x drwxr-xr-x " ]] || bad "other modes than 0644, 0755 and a folder's 0755: $modes"

start "pack_zip.sh refuses a link and an empty folder"
mkdir -p "$case_dir/l/bundle" "$case_dir/e/bundle"
printf 'x\n' > "$case_dir/l/bundle/file"
ln -s file "$case_dir/l/bundle/link"
code=0
out="$(bash "$pack" "$case_dir/l/bundle" "$case_dir/l.zip" "$epoch" 2>&1)" || code=$?
expect_code 1
expect_out "is a link"
[[ ! -f "$case_dir/l.zip" ]] || bad "an archive was written from a bundle with a link"
code=0
out="$(bash "$pack" "$case_dir/e/bundle" "$case_dir/e.zip" "$epoch" 2>&1)" || code=$?
expect_code 1
expect_out "is empty"

start "checksums.sh lists every file but the two lists, as sha256sum ./* does"
mkdir -p "$case_dir/d"
printf 'x\n' > "$case_dir/d/uffsd-linux-x64"
printf 'y\n' > "$case_dir/d/uffs-linux-x64"
printf 'z\n' > "$case_dir/d/sbom-uffs-cli.cdx.json"
printf 'old\n' > "$case_dir/d/CHECKSUMS.txt"
printf 'older\n' > "$case_dir/d/SHA256SUMS"
bash "$sums" "$case_dir/d"
out="$(cat "$case_dir/d/CHECKSUMS.txt")"
want="$(printf '%s  ./sbom-uffs-cli.cdx.json\n%s  ./uffs-linux-x64\n%s  ./uffsd-linux-x64' "$(sha "$case_dir/d/sbom-uffs-cli.cdx.json")" "$(sha "$case_dir/d/uffs-linux-x64")" "$(sha "$case_dir/d/uffsd-linux-x64")")"
[[ "$out" == "$want" ]] || bad "CHECKSUMS.txt is not the three files in byte order"
cmp -s "$case_dir/d/CHECKSUMS.txt" "$case_dir/d/SHA256SUMS" || bad "SHA256SUMS is not CHECKSUMS.txt"

# ─── The refusals ─────────────────────────────────────────────────────
start "not macOS"
printf 'Linux\n' > "$case_dir/uname"
run "$tag"
expect_refused "this runs on macOS only"
expect_no_call "gh "

start "not a release tag"
run 0.7.0
expect_refused "is not a release tag vX.Y.Z"

start "no tag on GitHub"
rm "$case_dir/ref"
run "$tag"
expect_refused "there is no tag $tag on GitHub"

start "an annotated tag GitHub does not verify"
printf 'tag 2222222222222222222222222222222222222222\n' > "$case_dir/ref"
printf '%s false unsigned commit %s\n' "$tag" "$commit" > "$case_dir/tagobj"
run "$tag"
expect_refused "whose signature GitHub does not verify"

start "a commit that is not in main's history"
printf 'diverged\n' > "$case_dir/relation"
run "$tag"
expect_refused "is not in the history of main"

start "no release for the tag"
rm "$case_dir/isdraft"
run "$tag"
expect_refused "has no release $tag"

start "the release is published already"
printf 'false\n' > "$case_dir/isdraft"
touch "$case_dir/was-published"
run "$tag"
expect_refused "is published already"
expect_out "gh workflow run brew-publish.yml --repo $slug --ref main -f release-tag=$tag"
expect_out "gh workflow run winget-publish.yml --repo $slug --ref main -f release-tag=$tag"
expect_out "gh workflow run release-plz.yml --repo $slug --ref main -f publish_tag=$tag"
expect_no_call "gh release download"

start "LANE_CODESIGN off"
printf 'LANE_BREW=true\n' > "$case_dir/vars"
run "$tag"
expect_refused "LANE_CODESIGN is not true"
expect_no_call "gh release download"

start "no Developer ID identity in the keychain"
printf '     0 valid identities found\n' > "$case_dir/identities"
run "$tag"
expect_refused "match 0 valid code-signing identities"

start "two Developer ID identities and none named"
printf '  1) %s "%s"\n  2) %s "%s"\n' "$hash1" "$ident" "$hash2" "$ident" > "$case_dir/identities"
run "$tag"
expect_refused "match 2 valid code-signing identities"

start "two of the same name, the one named by its SHA-1 in gopass"
printf '  1) %s "%s"\n  2) %s "%s"\n' "$hash2" "$ident" "$hash1" "$ident" > "$case_dir/identities"
printf '%s\n' "$hash1" > "$case_dir/gopass-identity"
run "$tag"
expect_published
expect_out "signing with $ident ($hash1)"

start "no notary profile"
rm "$case_dir/profile-ok"
run "$tag"
expect_refused "the notary profile 'uffs-notary' is not in the keychain"
expect_no_call "gh release download"

start "a release built before the entitlements file existed"
rm "$case_dir/entitlements.plist"
run "$tag"
expect_refused "gh cannot read packaging/macos/uffs.entitlements"

start "an asset that is not what CHECKSUMS.txt lists"
printf 'tampered\n' >> "$case_dir/release/uffs-linux-x64"
run "$tag"
expect_refused "are not the ones its CHECKSUMS.txt lists"
expect_out "is still a draft"

start "an asset without release.yml's provenance"
grep -vx "$(sha "$case_dir/release/uffsd-macos-arm64")" "$base/attested" > "$case_dir/attested"
run "$tag"
expect_refused "uffsd-macos-arm64 carries no build provenance"

start "provenance of another commit (another release's files)"
printf '3333333333333333333333333333333333333333\n' > "$case_dir/attest-commit"
run "$tag"
expect_refused "carries no build provenance"

start "an archive release.yml did not pack with pack_zip.sh"
mkdir "$case_dir/x"
(cd "$case_dir/x" && unzip -q "$case_dir/release/uffs-macos-arm64.zip" && zip -qr "$case_dir/release/uffs-macos-arm64.zip.new" uffs-macos-arm64)
mv "$case_dir/release/uffs-macos-arm64.zip.new" "$case_dir/release/uffs-macos-arm64.zip"
bash "$sums" "$case_dir/release"
for path in "$case_dir/release"/*; do sha "$path"; done > "$case_dir/attested"
run "$tag"
expect_refused "pack_zip.sh on this Mac does not write the uffs-macos-arm64.zip release.yml wrote"

# An archive rebuilt for a case: unpack it, change it, pack it as
# release.yml does, and attest the draft again.
rebuild() {
  local zipbase="$1"
  shift
  rm -rf "$case_dir/x"
  mkdir "$case_dir/x"
  (cd "$case_dir/x" && unzip -q "$case_dir/release/$zipbase.zip")
  "$@" "$case_dir/x/$zipbase"
  bash "$pack" "$case_dir/x/$zipbase" "$case_dir/release/$zipbase.zip" "$epoch"
  bash "$sums" "$case_dir/release"
  for path in "$case_dir/release"/*; do sha "$path"; done > "$case_dir/attested"
}

start "an archive whose uffsd is not the raw asset"
other_uffsd() { macho "$1/uffsd" "another uffsd"; }
rebuild uffs-macos-arm64-full other_uffsd
run "$tag"
expect_refused "the uffsd of uffs-macos-arm64-full.zip is not the uffsd of the other archives"

start "an archive with an executable below a folder"
nested_exe() { macho "$1/assets/helper" helper; }
rebuild uffs-macos-arm64 nested_exe
run "$tag"
expect_refused "holds an executable below a folder (assets/helper)"

start "a bundle with a second executable"
second_exe() { macho "$1/UFFS.app/Contents/MacOS/helper" helper; }
rebuild uffs-macos-arm64 second_exe
run "$tag"
expect_refused "holds a second executable in UFFS.app"

start "the two bundles differ"
other_icon() { printf 'another icon\n' > "$1/UFFS.app/Contents/Resources/uffs.icns"; }
rebuild uffs-macos-arm64-full other_icon
run "$tag"
expect_refused "the UFFS.app of uffs-macos-arm64-full.zip is not the UFFS.app of uffs-macos-arm64.zip"

start "an archive with a link"
add_link() { ln -s uffs "$1/uffs-link"; }
rm -rf "$case_dir/x"
mkdir "$case_dir/x"
(cd "$case_dir/x" && unzip -q "$case_dir/release/uffs-macos-arm64-min.zip" && add_link uffs-macos-arm64-min && zip -qry "$case_dir/release/uffs-macos-arm64-min.zip.new" uffs-macos-arm64-min)
mv "$case_dir/release/uffs-macos-arm64-min.zip.new" "$case_dir/release/uffs-macos-arm64-min.zip"
bash "$sums" "$case_dir/release"
for path in "$case_dir/release"/*; do sha "$path"; done > "$case_dir/attested"
run "$tag"
expect_refused "holds links"

# ─── Runs that pass, and runs again ───────────────────────────────────
start "a draft signed, notarized, packed again and published"
run "$tag"
expect_published
expect_call "gh workflow run brew-publish.yml --repo $slug --ref main -f release-tag=$tag"
expect_call "--identifier $bundle_id.uffsd"
expect_call "--options runtime --timestamp"
expect_call "xcrun stapler staple"
expect_no_call "sleep"

start "a release built from the push of a signed tag"
printf 'tag 2222222222222222222222222222222222222222\n' > "$case_dir/ref"
printf '%s true valid commit %s\n' "$tag" "$commit" > "$case_dir/tagobj"
printf 'refs/tags/%s\n' "$tag" > "$case_dir/attest-ref"
printf 'ahead\n' > "$case_dir/relation"
run "$tag"
expect_published

start "LANE_BREW off: published, Homebrew not dispatched"
printf 'LANE_CODESIGN=true\n' > "$case_dir/vars"
run "$tag"
expect_published
expect_no_call "gh workflow run brew-publish.yml"
expect_out "LANE_BREW is off"

start "the ticket is served on the third attempt"
printf '2\n' > "$case_dir/staple-refusals"
run "$tag"
expect_published
[[ "$(grep -c '^sleep 20' "$case_dir/calls")" == 2 ]] || bad "not two waits before the ticket was stapled"

start "the ticket is never served"
printf '99\n' > "$case_dir/staple-refusals"
run "$tag"
expect_still_draft "could not be stapled"
expect_no_call "gh release upload"
expect_untouched

start "a signature without the hardened runtime"
touch "$case_dir/no-runtime"
run "$tag"
expect_still_draft "lacks (runtime)"
expect_no_call "notarytool submit"
expect_no_call "gh release upload"

start "Gatekeeper does not accept the notarized binary"
touch "$case_dir/gatekeeper-refuses"
run "$tag"
expect_still_draft "Gatekeeper refuses"
expect_no_call "gh release upload"

start "Gatekeeper accepts it, but not as notarized"
touch "$case_dir/gatekeeper-unnotarized"
run "$tag"
expect_still_draft "does not see"
expect_no_call "gh release upload"

start "a codesign that left the binaries as they were"
touch "$case_dir/codesign-changes-nothing"
printf '%s\n' "$bundle_id" > "$case_dir/unsigned-identifier"
run "$tag"
expect_still_draft "lacks Identifier=$bundle_id.uffs-analyze-diff"
expect_no_call "gh release upload"
expect_untouched

start "GitHub still shows a draft after publishing"
touch "$case_dir/publish-changes-nothing"
run "$tag"
expect_code 1
expect_out "GitHub still shows $tag as a draft"
expect_no_call "gh workflow run"

start "notarization refused, then the same command again"
printf '{"id": "sub-1", "status": "Invalid", "message": "Processing complete"}\n' > "$case_dir/notary-answer"
run "$tag"
expect_still_draft "the notary service answered 'Invalid' for submission sub-1"
expect_call "xcrun notarytool log sub-1"
expect_no_call "gh release upload"
expect_untouched
printf '{"id": "sub-2", "status": "Accepted", "message": "Processing complete"}\n' > "$case_dir/notary-answer"
run "$tag"
expect_published

start "publishing failed after the upload, then the same command again"
touch "$case_dir/refuse-publish"
run "$tag"
expect_code 1
expect_out "the release could not be published"
expect_call "gh release upload"
expect_no_call "gh workflow run"
rm "$case_dir/refuse-publish"
run "$tag"
expect_published

start "a draft that gained an asset between two runs"
touch "$case_dir/refuse-upload"
run "$tag"
expect_still_draft "the upload to the draft did not finish"
rm "$case_dir/refuse-upload"
printf 'new\n' > "$case_dir/release/uffs-extra.zip"
run "$tag"
expect_refused "the draft's assets are not the ones kept in"

start "the draft does not hold what was uploaded"
touch "$case_dir/upload-corrupts"
run "$tag"
expect_still_draft "the draft's CHECKSUMS.txt is not the file uploaded"

start "a fork publishes, and dispatches nothing"
printf 'someone/UltraFastFileSearch\n' > "$case_dir/repo"
run "$tag"
expect_code 0
expect_out "is published"
expect_out "is no repository of skyllc-ai"
expect_no_call "gh workflow run"

start "a draft changed by someone else between two runs"
touch "$case_dir/refuse-upload"
run "$tag"
expect_still_draft "the upload to the draft did not finish"
rm "$case_dir/refuse-upload"
printf 'someone else\n' >> "$case_dir/release/uffsd-macos-arm64"
run "$tag"
expect_refused "is neither the verified download kept in"

# ─── notes_signed_macos.py against the notes release.yml writes ───────
notes_script="$repo/scripts/release/notes_signed_macos.py"
workflow="$repo/.github/workflows/release.yml"

start "release.yml's notes hold both places notes_signed_macos.py rewrites"
code=0
out="$(python3 -B "$notes_script" --check-workflow "$workflow" 2>&1)" || code=$?
expect_code 0

start "a workflow whose notes lost the Gatekeeper sentence is refused"
sed 's/Gatekeeper warns because the bundle is unsigned/Gatekeeper may warn/' "$workflow" > "$case_dir/release.yml"
code=0
out="$(python3 -B "$notes_script" --check-workflow "$case_dir/release.yml" 2>&1)" || code=$?
expect_code 1
expect_out "the Gatekeeper sentence is in the notes 0 times, not once"

start "the notes of a signed release say so, and say how to verify a macOS file"
python3 -B - "$workflow" "$case_dir/notes.md" <<'PY'
import sys
from pathlib import Path

text = Path(sys.argv[1]).read_text(encoding="utf-8")
Path(sys.argv[2]).write_text("".join(line.lstrip(" ") for line in text.splitlines(keepends=True)), encoding="utf-8")
PY
code=0
out="$(python3 -B "$notes_script" "$case_dir/notes.md" 2>&1)" || code=$?
expect_code 0
out="$(cat "$case_dir/notes.md")"
expect_out "signed with the Developer ID of SKY, LLC. and notarized by Apple"
expect_out "**The macOS files are the exception.**"
expect_no_out "Gatekeeper warns because the bundle is unsigned"

if (( failed )); then
  printf '\n❌ the release scripts: a case failed (of %d)\n' "$count"
  exit 1
fi
printf '✅ sign_macos.sh, pack_zip.sh, checksums.sh, notes_signed_macos.py: %d cases pass\n' "$count"
