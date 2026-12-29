<!--
SPDX-License-Identifier: MPL-2.0
Copyright (c) 2025-2026 SKY, LLC.

Owner checklist: Homebrew tap and macOS code signing
-->

# Homebrew and macOS code signing: owner checklist

Two repository variables switch two additions to the release on. Both are
unset by default, and with both unset `release.yml` builds and publishes a
release exactly as it did before they existed.

| Variable | When it is `true` |
|----------|-------------------|
| `LANE_BREW` | Each release updates the formula in the Homebrew tap, so `brew install skyllc-ai/uffs/uffs` installs it. |
| `LANE_CODESIGN` | `release.yml` leaves the release as a **draft**. You sign and notarize its macOS binaries on your Mac with one command, which then publishes the release. |

The two are independent. Windows binaries are not signed by either.

**No Apple certificate, key or password is ever stored in this repository or
in its Actions secrets.** The Developer ID stays in the keychain of the Mac
that signs. The only secret this adds to GitHub is a token that can write to
the tap repository and nothing else.

## 1. Homebrew: set up once

- [ ] **Create the tap repository**, public, named `homebrew-uffs`, in the
      `skyllc-ai` organization. Create it with a README so that it has a
      first commit and a default branch. Homebrew finds a tap by the
      `homebrew-` prefix: users write `skyllc-ai/uffs`.
- [ ] **Create a fine-grained personal access token**: resource owner
      `skyllc-ai`, repository access "Only select repositories" →
      `homebrew-uffs`, repository permission **Contents: Read and write**,
      nothing else.
- [ ] **Store it** as the Actions secret `HOMEBREW_TAP_TOKEN` of this
      repository:

      ```bash
      gh secret set HOMEBREW_TAP_TOKEN --repo skyllc-ai/UltraFastFileSearch
      ```

- [ ] Only if the tap has another name or owner, name it:

      ```bash
      gh variable set HOMEBREW_TAP --repo skyllc-ai/UltraFastFileSearch --body '<owner>/homebrew-<name>'
      ```

- [ ] **Switch the lane on**:

      ```bash
      gh variable set LANE_BREW --repo skyllc-ai/UltraFastFileSearch --body true
      ```

- [ ] **Publish the formula of the current release**, without waiting for
      the next one (`brew-publish.yml` must be on `main` first):

      ```bash
      gh workflow run brew-publish.yml --repo skyllc-ai/UltraFastFileSearch --ref main -f release-tag=v0.6.47
      ```

- [ ] **Try it** on a Mac with Apple silicon or on x86-64 Linux:

      ```bash
      brew install skyllc-ai/uffs/uffs
      brew test uffs
      ```

- [ ] **Then tell users** ([section 5](#5-user-documentation-to-add-once-the-tap-works)).

From then on every release dispatches `brew-publish.yml`: `release.yml`
does it, or the signing command of section 3 when `LANE_CODESIGN` is on.
The workflow fails, visibly, when the token is missing or expired; the
release itself is not affected, and the workflow can be run again by hand
with the command above.

The formula installs the normal tier (`uffs-macos-arm64.zip`,
`uffs-linux-x64.zip`): `uffs`, `uffsd`, `uffsmcp`, `uffs-mft`, `uffs-update`
and the bundled `uffs-tui` demo. Its template is
[`packaging/homebrew/uffs.rb`](../packaging/homebrew/uffs.rb); change the
formula there, never in the tap, which is overwritten at each release.

A Homebrew install is updated with `brew upgrade uffs`. `uffs --update`
recognises it (the programs are links into Homebrew's `Cellar`), leaves it
untouched and says so; `uffs --uninstall` leaves its programs for
`brew uninstall uffs`.

## 2. Code signing: set up once, on the Mac that signs

- [ ] **The certificate.** The login keychain holds the Developer ID
      Application certificate of Sky, LLC. with its private key:

      ```bash
      security find-identity -v -p codesigning
      ```

      shows one line `Developer ID Application: Sky, LLC. (<team id>)`.
- [ ] Only if that command shows **more than one** Developer ID Application
      identity, say which one signs releases, by its SHA-1 (the 40
      characters at the start of its line):

      ```bash
      gopass insert keys/apple/signing-identity
      ```

- [ ] **The notary credentials**, stored in the keychain under a profile
      name. With an App Store Connect API key:

      ```bash
      xcrun notarytool store-credentials uffs-notary \
        --key ~/path/to/AuthKey_<KEY_ID>.p8 --key-id <KEY_ID> --issuer <ISSUER_UUID>
      ```

      or with the Apple ID and an app-specific password:

      ```bash
      xcrun notarytool store-credentials uffs-notary \
        --apple-id <apple id> --team-id <team id> --password <app-specific password>
      ```

      Check it: `xcrun notarytool history --keychain-profile uffs-notary`.
      A profile belongs to the Apple team, not to a project: one that is
      already in the keychain for another project of the same team works
      too, named as the third argument of the command in section 3.
- [ ] **`gh`** is signed in as an account that may read this repository's
      variables and edit its releases: `gh auth status`.
- [ ] **Switch the lane on.** Do this before a release is built, never
      between its build and its signing: the build packs the macOS archives
      differently when the lane is on, and the signing step refuses
      archives that were packed the other way.

      ```bash
      gh variable set LANE_CODESIGN --repo skyllc-ai/UltraFastFileSearch --body true
      ```

- [ ] When the first signed release is out, correct the statement in the
      user manual that it makes untrue ([section 5](#5-user-documentation-to-add-once-the-tap-works)).

## 3. Each release, with `LANE_CODESIGN` on

1. Release as always. The `release.yml` run ends green, and its summary
   says that `vX.Y.Z` is a draft waiting for the macOS signature. No
   package manager has been told yet, and `uffs --update` and `install.sh`
   still see the previous release.
2. On the Mac:

   ```bash
   just release-sign-macos vX.Y.Z
   ```

   With another gopass prefix or notary profile:
   `just release-sign-macos vX.Y.Z keys/apple <profile>`.
3. Read the last line. `✅ vX.Y.Z: macOS binaries signed by … and
   notarized; the release is published.` means the release is public and
   Homebrew (if `LANE_BREW` is on), WinGet and crates.io have been
   dispatched.

Do not leave a draft unsigned for long: until step 2 succeeds there is no
release.

What the command does, in order. It stops at the first step that fails, and
until the last one the release stays a draft:

1. **Refuses** unless the tag names a commit on `main`, the release is a
   draft, `LANE_CODESIGN` is on, exactly one Developer ID identity
   qualifies and the notary profile signs in.
2. **Verifies the draft** before signing anything: every asset is listed in
   `CHECKSUMS.txt` with its SHA-256, and every asset carries the build
   provenance of `release.yml` in this repository for that commit
   (`gh attestation verify`). Each macOS archive must be byte for byte what
   [`scripts/release/pack_zip.sh`](../scripts/release/pack_zip.sh) packs
   from its own files, and every copy of a binary must equal its raw asset.
3. **Signs** every macOS executable with the hardened runtime and an Apple
   time stamp: the five raw `*-macos-arm64` binaries, the same binaries in
   the three archives, the diagnostic tools of the full tier, the bundled
   `uffs-tui` demo, and `UFFS.app` as a bundle.
4. **Notarizes** all of them in one submission, asks Gatekeeper (`spctl`)
   about each, and staples the ticket to `UFFS.app`.
5. **Packs the three archives again** and writes `CHECKSUMS.txt` and
   `SHA256SUMS` again, with the scripts `release.yml` uses, and checks that
   only the signed files and their lines changed.
6. **Replaces ten assets** on the draft (five binaries, three archives, two
   lists), reads them back, **publishes** the release and dispatches the
   package-manager workflows.

If it stops, fix what it names and run the same command again. It keeps the
verified downloads in `target/release-sign/vX.Y.Z/` and starts from them. If
it says the draft's assets are not the ones it kept, delete that folder,
then the draft and its tag (`gh release delete vX.Y.Z --cleanup-tag --yes`),
and release again: `release.yml` refuses a version whose tag exists.

`uffs-tui` is built in another repository (`uffs-demo`) and arrives in the
archives ad-hoc signed. Step 3 signs it with the Sky, LLC. identity like
everything else in the archive, because Gatekeeper judges every executable a
user unpacks. If the demo should not carry that signature, it has to leave
the macOS archives.

The first signed release is also the first time this command meets the real
`codesign`, notary service and `stapler`: its tests
(`just test-release-scripts`) run it against stand-ins for them. Expect to
watch that first run.

## 4. What a signed release means for verification

`release.yml` attests every file it builds. Signing a binary changes its
bytes, so on a signed release these ten files no longer match the
attestation, and `gh attestation verify` fails for them:

- `uffs-macos-arm64`, `uffsd-macos-arm64`, `uffsmcp-macos-arm64`,
  `uffs-mft-macos-arm64`, `uffs-update-macos-arm64`
- `uffs-macos-arm64-min.zip`, `uffs-macos-arm64.zip`,
  `uffs-macos-arm64-full.zip`
- `CHECKSUMS.txt`, `SHA256SUMS`

Every other asset (Windows, Linux, the SBOMs, the user manual PDF) is the
attested file, untouched.

For the macOS files the chain is: built and attested by `release.yml`;
verified against that attestation on your Mac before signing; then signed
with the Developer ID and notarized by Apple. A user checks them with
`codesign --verify --strict` and `spctl --assess`, and the release notes of a
signed release say so. `uffs --update` and `install.sh` verify a download
against `SHA256SUMS` only, and the rewritten list names the signed files, so
both keep working.

## 5. User documentation to add once the tap works

These lines are not in the repository yet, because they would be untrue
until the steps above are done.

Once `brew install skyllc-ai/uffs/uffs` works:

- `README.md`, next to the WinGet quick-install, and
  `docs/user-manual/installation.md`, in "Fastest path per platform":

  ```bash
  # macOS (Apple silicon) / Linux (x86-64), with Homebrew
  brew install skyllc-ai/uffs/uffs
  ```

- `docs/user-manual/updating.md`, beside the WinGet note:

  > **Homebrew installs:** update with `brew upgrade uffs`. `uffs --update`
  > recognises a Homebrew install, leaves it as it is and tells you so.

Once the first signed release is out:

- `docs/user-manual/installation.md`, "Verify a download": the sentence
  "Every release file also carries signed SLSA build provenance" holds for
  the Windows and Linux files only. Say that the macOS files are signed with
  the Developer ID of Sky, LLC. and notarized by Apple instead, and give
  `codesign --verify --strict --verbose=2 <file>`.

The release notes need no edit: on a signed release `release.yml` writes
them without the Gatekeeper warning and with this exception.

## 6. Switching a lane off

```bash
gh variable delete LANE_CODESIGN --repo skyllc-ai/UltraFastFileSearch
gh variable delete LANE_BREW --repo skyllc-ai/UltraFastFileSearch
```

The next release is built and published by `release.yml` alone, with ad-hoc
signed macOS binaries, as before. Without `LANE_BREW` the tap keeps the
formula of the last release it was given.
