# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
#
# UFFS's Homebrew formula. brew-publish.yml writes it for each release
# from the template packaging/homebrew/uffs.rb in
# skyllc-ai/UltraFastFileSearch, with the release's URLs and SHA-256s,
# and pushes it to the tap: change it there, not in the tap. The version
# is read from the URLs (`vX.Y.Z`).
#
# It installs the normal tier, the one WinGet ships: the five programs
# `uffs --update` knows as an installation (uffs, uffsd, uffsmcp,
# uffs-mft, uffs-update) and the bundled `uffs-tui` demo, without the
# diagnostic tools of the full tier.
class Uffs < Formula
  desc "Search NTFS MFT captures at speed; live volume indexing needs Windows"
  homepage "https://github.com/skyllc-ai/UltraFastFileSearch"
  # Two releases are built: macOS for Apple silicon, Linux for x86-64.
  # The macOS archive is the formula's own URL and Linux replaces it, so
  # every system has one; each system then requires the processor its
  # archive was built for. On an Intel Mac or on ARM Linux Homebrew
  # therefore says which architecture is required, instead of refusing
  # the formula as one without a URL.
  url "@BASE@/uffs-macos-arm64.zip"
  sha256 "@MACOS_ARM_SHA@"
  # The engine is MPL-2.0. The bundled `uffs-tui` is a free, closed-source
  # demo under the terms of DEMO-LICENSE.txt, which no SPDX id names.
  license all_of: ["MPL-2.0", :cannot_represent]

  on_macos do
    depends_on arch: :arm64
  end

  on_linux do
    depends_on arch: :x86_64

    on_intel do
      url "@BASE@/uffs-linux-x64.zip"
      sha256 "@LINUX_X64_SHA@"
    end
  end

  def install
    # The ZIP's single root directory holds the programs beside LICENSE,
    # DEMO-LICENSE.txt, README, CHANGELOG and the platform's packaging
    # files (release.yml's stage_bundle). Every program it holds is
    # installed; the demo is in the archive only when its own release
    # could be fetched at build time.
    bin.install "uffs", "uffsd", "uffsmcp", "uffs-mft", "uffs-update"
    bin.install "uffs-tui" if File.exist?("uffs-tui")
    prefix.install "DEMO-LICENSE.txt" if File.exist?("DEMO-LICENSE.txt")
    prefix.install "TRADEMARK.md"
  end

  def caveats
    <<~EOS
      On macOS and Linux, UFFS searches NTFS MFT captures saved on a
      Windows machine; it does not index this computer's own drives.
      Reading a live NTFS volume needs Windows.

      Homebrew owns these files: update with `brew upgrade uffs`, not
      with `uffs --update`.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/uffs --version")
    assert_match version.to_s, shell_output("#{bin}/uffsd --version")
  end
end
