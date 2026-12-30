# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.

# UFFS packaging recipes: platform-native bundles + installers.
#
# These recipes wrap the thin shell scripts under `packaging/` with the
# build-release step and the status output the rest of the justfile uses.
# The heavy lifting (plist templating, freedesktop install layout) lives
# in packaging/*/ so the scripts also work outside `just`.

# Build a macOS .app bundle wrapping the release uffs binary.
#
# Output: dist/UFFS.app (dist/ is gitignored — ephemeral build output).
dist-macos:
    @printf "\033[0;34m📦 Building macOS .app bundle...\033[0m\n"
    cargo build --release -p uffs-cli
    ./packaging/macos/bundle.sh target/release/uffs dist/UFFS.app
    @printf "\033[0;32m✅ Bundle ready: dist/UFFS.app\033[0m\n"

# Install UFFS on Linux with desktop integration (requires sudo).
#
# Installs to /usr/local by default; override with `PREFIX=... just install-linux`.
install-linux:
    @printf "\033[0;34m📦 Installing UFFS + desktop integration (sudo required)...\033[0m\n"
    cargo build --release -p uffs-cli
    sudo ./packaging/linux/install.sh target/release/uffs
    @printf "\033[0;32m✅ Install complete\033[0m\n"

# The user manual as one file, in three forms: the chapters of
# docs/user-manual, joined in the order its README lists them and rendered
# by md2html to one HTML page (styles, search, images and diagrams inside
# it), and from that page a PDF and an EPUB.
#
#   just manual            # links point at main
#   just manual v0.6.49    # links point at the tag
#
# Needs md2html (`brew install githubrobbi/md2html/md2html`) and, for the
# PDF, Chrome, which md2html prints through. `epubcheck` judges the EPUB
# when it is installed (`brew install epubcheck`). Links to other files of
# the repository point at REF on GitHub: pass the release tag for a
# release's manual. SOURCE_DATE_EPOCH, when set, is the day the manual
# shows.
#
# Output: dist/manual/UFFS-User-Manual.html, .pdf and .epub, or
# UFFS-User-Manual-<REF>.html, .pdf and .epub when REF is given (dist/ is
# gitignored). The three keep one name: the page's download menu offers
# the PDF and the EPUB by it.
#
# Build the user manual as one HTML page, a PDF and an EPUB (needs md2html and Chrome).
manual REF="main":
    @python3 -B scripts/docs/build_manual.py --self-test --out dist/manual --html --pdf --epub --ref {{ REF }}

# Build the user manual as one HTML page only (needs md2html, no browser).
manual-html REF="main":
    @python3 -B scripts/docs/build_manual.py --self-test --out dist/manual --html --ref {{ REF }}

# Build the user manual as one HTML page and a PDF (needs md2html and Chrome).
manual-pdf REF="main":
    @python3 -B scripts/docs/build_manual.py --self-test --out dist/manual --pdf --ref {{ REF }}

# Prep a WDSI Defender false-positive submission for a release's winget binaries.
#
# Use when a SkyLLC.UFFS winget-pkgs PR trips `Validation-Defender-Error`.
# Downloads the release's uffs-windows-x64.zip, builds a password-protected
# archive of the exact binaries winget ships, and prints the WDSI URL + the
# form values to paste. The submission itself is a manual web form (no dev API).
#
#   just winget-av-submit v0.6.27          # prep only
#   just winget-av-submit v0.6.27 --open   # also open the WDSI form
#   ZIP_PW=infected REPO=owner/repo just winget-av-submit v0.6.27
winget-av-submit *ARGS:
    @printf "\033[0;34m🛡️  Preparing WinGet/Defender false-positive submission...\033[0m\n"
    @bash packaging/winget/av-submit.sh {{ ARGS }}

# The second stage of a release when the LANE_CODESIGN repository
# variable is `true`, on the owner's Mac: release.yml left vX.Y.Z as a
# draft; this verifies its assets (the checksum lists and release.yml's
# build provenance), signs every macOS executable of the draft with the
# Developer ID Application identity of the login keychain, has Apple
# notarize them with the keychain profile PROFILE, packs the three macOS
# archives again, writes CHECKSUMS.txt and SHA256SUMS again, replaces
# those assets, publishes the release and dispatches Homebrew (when
# LANE_BREW is on), WinGet and crates.io.  The identity is the one
# gopass PREFIX/signing-identity names (its name or SHA-1), or the
# keychain's only Developer ID Application identity.  No Apple key or
# credential goes to GitHub.  Run again after a failure: the draft stays
# a draft until every step has passed (scripts/release/sign_macos.sh;
# docs/release-signing-and-homebrew.md).
#
#   just release-sign-macos v0.6.48

# Sign and notarize the macOS binaries of the draft vX.Y.Z, then publish it (LANE_CODESIGN).
release-sign-macos tag prefix="keys/apple" profile="uffs-notary" identifier="com.skyllc.uffs":
    bash scripts/release/sign_macos.sh {{ quote(tag) }} --prefix {{ quote(prefix) }} --profile {{ quote(profile) }} --identifier {{ quote(identifier) }}

# The tests of the release scripts (scripts/release/): the archive packer,
# the checksum lists, and `release-sign-macos` against stand-ins for gh,
# codesign, notarytool, stapler and Gatekeeper.  Touches no keychain and
# nothing on GitHub.  About a minute.

# Test scripts/release/ (pack_zip.sh, checksums.sh, sign_macos.sh) against stand-ins.
test-release-scripts:
    bash scripts/release/test_sign_macos.sh
