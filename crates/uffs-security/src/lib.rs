// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Security primitives for UFFS.
//!
//! This crate provides encryption, key management, and secure filesystem
//! operations. It has **no dependency** on MFT, search, or UI crates.
//!
//! # Modules
//!
//! - [`crypto`] — AES-256-GCM authenticated encryption (Phase S2)
//! - [`keystore`] — Platform-native key storage: DPAPI / Keychain / Secret
//!   Service (Phase S2)
//! - [`fs`] — Secure file operations: atomic write, secure delete, permissions,
//!   file locking
//! - [`process`] — Whether a process id names a running process: one probe for
//!   stale PID files, `--daemon kill` and the runtime-directory sweep
//! - [`runtime_dir`] — Daemon-private runtime tempfile lifecycle (Phase 2b
//!   memory tiering): owner-only file creation, orphan-pid sweep, read-only
//!   mmap behind a typed soundness wrapper
//! - [`log_dir`] — Shared per-platform native log-directory resolution for
//!   every UFFS binary (macOS `~/Library/Logs/uffs`, Windows
//!   `%LOCALAPPDATA%\uffs\logs`, Linux `$XDG_STATE_HOME/uffs/logs`)
//!
//! # Environment
//!
//! Env vars read by this crate (registry:
//! `docs/architecture/code-quality/build_codegen_policy.md` §5, playbook
//! §1049-1056):
//!
//! | Env var | Type | Default | Notes |
//! |---|---|---|---|
//! | `UFFS_DEV` | `bool` | `false` | macOS only: [`keystore`] keeps the cache key in a file (`key.bin` in the local data directory) instead of the Keychain, so a rebuilt binary does not prompt.  Ignored on Windows (DPAPI) and Linux (always a file).  INTERNAL semver class. |
//! | `UFFS_LOG_DIR` | path | (native per-OS dir) | Read by [`log_dir`] to override the log directory for every UFFS binary.  STANDARD semver class. |
//! | `XDG_STATE_HOME` | path | `~/.local/state` | Read by [`log_dir`] on Linux for the native log location (absolute paths only, per XDG spec).  STANDARD semver class. |

pub mod crypto;
pub mod fs;
pub mod keystore;
/// Shared per-platform log-directory resolution for all UFFS binaries.
pub mod log_dir;
pub mod process;
pub mod runtime_dir;

/// In-process Authenticode (`WinVerifyTrust`) signature verification —
/// shared by the Access Broker and the self-updater. Windows-only.
#[cfg(windows)]
#[path = "authenticode/win.rs"]
pub mod authenticode;

/// Test support: re-run one test in a child process with its own
/// environment.
#[cfg(test)]
mod test_child;

/// Windows test support: read access-control lists and file attributes back
/// from the system.
#[cfg(test)]
#[cfg(windows)]
mod test_win_acl;

/// Windows named-pipe security helpers (DACL, SID resolution, pipe naming).
///
/// Only compiled on Windows.  See [`pipe`] module docs for the security
/// model rationale.
#[cfg(windows)]
#[path = "pipe/win.rs"]
pub mod pipe;
