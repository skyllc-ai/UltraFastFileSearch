// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Unix (macOS + Linux) halves of [`super`]'s cross-platform filesystem
//! primitives.
//!
//! Each function here is the body the public function of the same name in
//! `fs.rs` runs on Unix; the public documentation, including the per-platform
//! contract, lives on that public function. The whole module is gated behind
//! `#[cfg(unix)]` at the `mod` declaration, so the individual items need no
//! per-item `cfg`.
//!
//! The Windows counterparts live in `fs/win.rs`. Keeping one platform per
//! file lets every platform's mutation-test run leave out the files it does
//! not compile.

use std::io;
use std::path::Path;

/// Unix: create a brand-new file born `0o600` via `O_CREAT | O_EXCL` +
/// `mode()`, so there is never a window where it is world-readable.
pub(super) fn create_new_secure_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Unix: create `path` and its missing parents, each born `0o700` via
/// `DirBuilderExt::mode`. Components that already existed keep their
/// current permissions.
pub(super) fn create_secure_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Unix: set mode `0o600` (`-rw-------`) on `path`.
pub(super) fn set_file_permissions_owner_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// Unix: same file when `(st_dev, st_ino)` match, following symlinks.
pub(super) fn paths_identical(first: &Path, second: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let meta_a = std::fs::metadata(first)?;
    let meta_b = std::fs::metadata(second)?;
    Ok(meta_a.dev() == meta_b.dev() && meta_a.ino() == meta_b.ino())
}
