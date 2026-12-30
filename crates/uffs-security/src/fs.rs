// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Secure filesystem operations: atomic writes, secure delete, permissions,
//! file locking.
//!
//! These primitives are used by `uffs-mft` (cache), `uffs-daemon` (socket dir,
//! PID file), and any other crate that needs secure file handling.
//!
//! # Platform Support
//!
//! | Function | macOS | Linux | Windows |
//! |----------|-------|-------|---------|
//! | `create_secure_dir` | 0700 | 0700 | full-control ACE for the user, added to the inherited ACL |
//! | `set_file_permissions_owner_only` | 0600 | 0600 | read-only cleared + the same ACE |
//! | `atomic_write` | rename | rename | rename (MoveFileExW) |
//! | `secure_remove` | zero+delete | zero+delete | zero+delete |
//! | `FileLock` | flock | flock | LockFileEx |

use std::io;
use std::path::Path;

/// Unix halves (macOS + Linux) of the cross-platform primitives below. Gated
/// so Windows builds skip it.
#[cfg(unix)]
#[path = "fs/unix.rs"]
mod unix;
#[cfg(unix)]
use unix as platform;

/// Windows-only security FFI helpers (attribute + ACL manipulation) backing
/// the cross-platform primitives below. Gated so non-Windows builds skip it.
#[cfg(windows)]
#[path = "fs/win.rs"]
mod win;
#[cfg(windows)]
use win as platform;

/// Size of the zero-fill buffer for secure wipe.
const ZERO_BUF_SIZE: usize = 64 * 1024;

// ────────────────────────────────────────────────────────────────────────────
// Directory & File Permissions (S1.2)
// ────────────────────────────────────────────────────────────────────────────

/// Create a brand-new file with owner-only permissions, failing if the
/// path already exists (including as a dangling symlink).
///
/// On Unix the file is born `0o600` via `O_CREAT | O_EXCL` + `mode()`, so
/// there is never a window where it is world-readable (cf.
/// `set_permissions`-after-create). On Windows `create_new` likewise refuses
/// to follow/replace an existing path; the owner-only ACL (see
/// [`create_secure_dir`]) is applied immediately after the file is created.
/// Until then the file has the access its directory passes down, so create it
/// in a directory made by [`create_secure_dir`].  A file that cannot be given
/// the ACL is removed again and the call fails.
///
/// The file is returned open for reading and writing, so the caller can
/// write it through a memory map.
///
/// # Errors
///
/// Returns [`std::io::ErrorKind::AlreadyExists`] if the path exists, or any
/// other error from the underlying open.
pub fn create_new_secure_file(path: &Path) -> io::Result<std::fs::File> {
    platform::create_new_secure_file(path)
}

/// Create a brand-new file at a **user-chosen output path**, failing if the
/// path already exists (including as a symlink/pre-planted target).
///
/// Unlike [`create_new_secure_file`], this does **not** apply an owner-only
/// ACL (Windows) or `0o600` mode (Unix). The destination is a path the user
/// explicitly asked us to write (e.g. `--out=<path>`), so the file should
/// adopt the normal permissions of the directory the user chose rather than
/// being locked to the daemon's owner — forcing owner-only here is both
/// surprising (e.g. exporting into a shared folder) and, on Windows, costly:
/// the owner-only ACL path historically shelled out to `icacls.exe`, adding a
/// process-spawn (~tens of ms) to **every** query that writes results.
///
/// The exclusive `create_new(true)` open still closes the TOCTOU /
/// symlink-swap window, which is the only hardening that matters for a
/// throwaway temp file that is `rename`d into place. Callers that write a
/// *secret* (cache key, daemon state) must use [`create_new_secure_file`]
/// instead.
///
/// # Errors
///
/// Returns [`std::io::ErrorKind::AlreadyExists`] if the path exists, or any
/// other error from the underlying open.
pub fn create_new_file_exclusive(path: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// Write `data` to a **new** secret file born with owner-only permissions.
///
/// Refuses to overwrite an existing path; callers that intend to replace an
/// existing secret must remove it first (so a symlink cannot be followed).
///
/// # Errors
///
/// Returns an error if creation, writing, or syncing fails.
pub fn write_secret_file(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut file = create_new_secure_file(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

/// Creates a directory (and parents) with owner-only permissions.
///
/// - **Unix** (macOS + Linux): each component we create is **born** `0700`
///   (`drwx------`) via `DirBuilderExt::mode`, so there is no window where the
///   dir exists at default perms. `recursive(true)` makes the call succeed if
///   the dir already exists; components that already existed keep their current
///   perms (we only guarantee birth perms for what we create).
/// - **Windows**: creates the directory and replaces its DACL by a protected
///   one with a single entry, full control for the process user.  Nothing is
///   inherited from the parent directory any more, so the directory is private
///   wherever it is; files and directories in it inherit the user's entry.  A
///   directory that existed before the call gets the same DACL. Parents the
///   call creates on the way keep the access they inherit.
///
/// # Errors
///
/// Returns an error if directory creation or permission setting fails.
pub fn create_secure_dir(path: &Path) -> io::Result<()> {
    platform::create_secure_dir(path)
}

/// Sets a file's permissions to owner-only (read+write).
///
/// - **Unix** (macOS + Linux): mode `0600` (`-rw-------`)
/// - **Windows**: clears the read-only attribute and replaces the DACL by a
///   protected one with a single entry, full control for the process user (see
///   [`create_secure_dir`]).
///
/// # Errors
///
/// Returns an error if permission setting fails; `NotFound` for a path that
/// does not exist, on every platform.
pub fn set_file_permissions_owner_only(path: &Path) -> io::Result<()> {
    platform::set_file_permissions_owner_only(path)
}

// ────────────────────────────────────────────────────────────────────────────
// Atomic Writes (S1.3)
// ────────────────────────────────────────────────────────────────────────────

/// Writes data atomically: write to a **randomised** temp in the same
/// directory, `sync_all()`, rename over the target.
///
/// If the process is killed mid-write, the original file remains intact.
/// Stale temp files are cleaned up on the next `cache_dir()` call.
///
/// The temp file is **born** `0600` via [`create_new_secure_file`] and carries
/// a random suffix, so there is no perms-after-create window and no
/// predictable name an attacker could pre-plant as a symlink (`create_new`
/// refuses to follow it).
///
/// Works on all platforms: POSIX `rename` is atomic on the same filesystem;
/// on Windows `std::fs::rename` uses `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
///
/// # Errors
///
/// Returns an error if writing, syncing, or renaming fails.
pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    use rand::Rng as _;

    // Unique temp name in the SAME directory as `path` (same-FS rename stays
    // atomic). `unwrap_or_default` here is on `Option`, not `Result`.
    // Use `fill_bytes` (the API the keystore/crypto already use) for the
    // random suffix rather than the version-sensitive `random()` helper.
    let mut suffix_bytes = [0_u8; 8];
    rand::rng().fill_bytes(&mut suffix_bytes);
    let suffix = u64::from_le_bytes(suffix_bytes);
    let file_name = path.file_name().unwrap_or_default();
    let tmp_name = format!("{}.{:016x}.uffs.tmp", file_name.to_string_lossy(), suffix);
    let tmp_path = path.with_file_name(tmp_name);

    let write_result = (|| -> io::Result<()> {
        let mut file = create_new_secure_file(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)
    })();

    if write_result.is_err() {
        // Best-effort cleanup of the temp on any failure before rename. The
        // write error is what the caller acts on; a temp that could not be
        // removed (typically: it was never created) is only logged.
        if let Err(cleanup_err) = std::fs::remove_file(&tmp_path) {
            tracing::debug!(
                path = %tmp_path.display(),
                error = %cleanup_err,
                "atomic_write: temp file not removed after a failed write"
            );
        }
    }
    write_result
}

// ────────────────────────────────────────────────────────────────────────────
// Secure Wipe (S3.1) — fully cross-platform
// ────────────────────────────────────────────────────────────────────────────

/// Securely removes a file: zero-overwrite, `sync_all()`, then delete.
///
/// On HDD this overwrites the data sectors with zeros before unlinking.
/// On SSD the overwrite is best-effort (wear-leveling may retain old data),
/// but combined with encryption (S2) the plaintext is unrecoverable.
///
/// Does nothing if the file doesn't exist.
/// Works identically on macOS, Linux, and Windows.
///
/// # Errors
///
/// Returns an error if overwriting, syncing, or removal fails.
pub fn secure_remove(path: &Path) -> io::Result<()> {
    use std::io::{Seek as _, SeekFrom};

    // On Windows, ensure the file isn't read-only before we try to open it
    // for write. This is a path-based attribute clear that necessarily
    // precedes the fd anchor below — acceptable because it only toggles an
    // attribute, not content. See `win_clear_readonly` docs for why we don't
    // use `std::fs::Permissions::set_readonly(false)` here.
    #[cfg(windows)]
    win::win_clear_readonly(path)?;

    // Anchor on a single fd: open once, then read the length from the OPEN
    // file (not a separate `std::fs::metadata(path)` stat). This closes the
    // TOCTOU window where the path could be re-pointed between the size we
    // overwrite and the bytes we write. NotFound is a no-op, as before.
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .read(true)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let file_len = file.metadata()?.len();

    file.seek(SeekFrom::Start(0))?;
    write_zeros(&mut file, file_len)?;

    file.sync_all()?;
    drop(file);

    std::fs::remove_file(path)
}

/// Write exactly `len` zero bytes to `sink`, in chunks of [`ZERO_BUF_SIZE`]
/// (the last chunk carries the remainder).
///
/// The source is a zero stream cut off at `len`, read through a
/// [`ZERO_BUF_SIZE`] buffer: the number of bytes written is bounded by the
/// stream itself, so there is no running counter to keep in step with the
/// writes.
///
/// # Errors
///
/// Returns the first error `sink` reports.
fn write_zeros<Sink: io::Write>(sink: &mut Sink, len: u64) -> io::Result<()> {
    use std::io::{BufRead as _, Read as _};

    let mut zeros = io::BufReader::with_capacity(ZERO_BUF_SIZE, io::repeat(0).take(len));
    loop {
        let chunk = zeros.fill_buf()?;
        if chunk.is_empty() {
            return Ok(());
        }
        sink.write_all(chunk)?;
        let written = chunk.len();
        zeros.consume(written);
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Path identity (Category 3)
// ────────────────────────────────────────────────────────────────────────────

/// Answer "are these two paths the **same file**?" by filesystem identity,
/// not by string comparison.
///
/// String equality on paths is not filesystem identity: two different
/// strings can name the same file (hardlink, symlink, `.`/`..`, case-fold,
/// trailing separators), and two equal strings can name different files
/// across mounts. Where a *safety/scoping* decision turns on "same file",
/// compare the OS identity instead:
///
/// - **Unix:** `(st_dev, st_ino)` from `MetadataExt`.
/// - **Windows:** the volume serial + file index from
///   `BY_HANDLE_FILE_INFORMATION`, read with `GetFileInformationByHandle` from
///   a handle on each path.  The index is 64 bits; a file system with 128-bit
///   file IDs (`ReFS`) does not promise it is unique.
///
/// This **follows symlinks** (Unix: `metadata`, not `symlink_metadata`;
/// Windows: the handle is opened without `FILE_FLAG_OPEN_REPARSE_POINT`):
/// it answers "do these resolve to the same file", which is the question a
/// scoping/identity check actually has.
///
/// # Errors
///
/// Returns an error if either path cannot be `stat`'d (e.g. missing).
pub fn paths_identical(first: &Path, second: &Path) -> io::Result<bool> {
    platform::paths_identical(first, second)
}

// ────────────────────────────────────────────────────────────────────────────
// File Locking (S3.2)
// ────────────────────────────────────────────────────────────────────────────

/// Advisory file lock type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockKind {
    /// Shared (read) lock — multiple readers allowed.
    Shared,
    /// Exclusive (write) lock — single writer, no readers.
    Exclusive,
}

/// An advisory file lock backed by a `.lock` file.
///
/// The lock is released when this struct is dropped (closing the fd/handle
/// releases the flock/`LockFileEx` lock automatically).
///
/// Works on all platforms: `flock` (macOS + Linux), `LockFileEx` (Windows),
/// both through [`std::fs::File::try_lock`].
pub struct FileLock {
    /// Kept open for the lifetime of the lock.
    _file: std::fs::File,
}

impl FileLock {
    /// Acquires an advisory lock on `lock_path`.
    ///
    /// Creates the lock file if it doesn't exist. Blocks up to `timeout`
    /// with a spin-sleep retry loop.
    ///
    /// The lock itself is [`std::fs::File::try_lock`] /
    /// [`std::fs::File::try_lock_shared`]: a non-blocking `flock` on Unix and
    /// a fail-immediately whole-file `LockFileEx` on Windows, both of which
    /// report a lock held elsewhere as [`std::fs::TryLockError::WouldBlock`].
    ///
    /// # Errors
    ///
    /// Returns `io::ErrorKind::TimedOut` if the lock cannot be acquired
    /// within the timeout, or any other `io::Error` raised by opening the
    /// lock file or by the lock call itself.
    pub fn acquire(
        lock_path: &Path,
        kind: LockKind,
        timeout: core::time::Duration,
    ) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .read(true)
            .open(lock_path)?;

        let deadline = std::time::Instant::now() + timeout;
        let sleep_step = core::time::Duration::from_millis(50);

        loop {
            let attempt = match kind {
                LockKind::Shared => file.try_lock_shared(),
                LockKind::Exclusive => file.try_lock(),
            };
            match attempt {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::Error(lock_err)) => return Err(lock_err),
                Err(std::fs::TryLockError::WouldBlock) => {}
            }

            if std::time::Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "could not acquire {kind:?} lock on {} within {}s",
                        lock_path.display(),
                        timeout.as_secs()
                    ),
                ));
            }
            std::thread::sleep(sleep_step);
        }
    }
}

/// Runs a closure while holding an advisory file lock.
///
/// Creates a `.lock` file at `lock_path`, acquires the lock, runs `func`,
/// then releases the lock when the guard drops.
///
/// # Errors
///
/// Returns an error if the lock cannot be acquired within `timeout`, or if
/// `func` returns an error.
pub fn with_file_lock<F, T>(
    lock_path: &Path,
    kind: LockKind,
    timeout: core::time::Duration,
    func: F,
) -> io::Result<T>
where
    F: FnOnce() -> io::Result<T>,
{
    let _guard = FileLock::acquire(lock_path, kind, timeout)?;
    func()
}

#[cfg(test)]
#[path = "fs/lock_tests.rs"]
mod lock_tests;
#[cfg(test)]
#[path = "fs/tests.rs"]
mod tests;
