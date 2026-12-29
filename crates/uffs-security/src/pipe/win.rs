// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

#![cfg(windows)]

//! Windows named-pipe security helpers.
//!
//! UFFS uses a Windows named pipe (`\\.\pipe\uffs-<hash>`) as the IPC
//! transport between the unelevated client CLI and the elevated daemon.
//! This replaces the earlier AF_UNIX socket on Windows, which pulled in
//! `ws2_32.dll` (13 imports, +54 ms launch overhead).
//!
//! # Security model
//!
//! **Goal:** match the Unix `0600` semantics — only the user who launched
//! the daemon can open the pipe.
//!
//! **Non-trivial subtlety:** when the daemon runs elevated, the current
//! process token's *owner* is `BUILTIN\Administrators`, **not** the human
//! user who clicked "Yes" on the UAC prompt.  If we used `OW` ("owner
//! rights") in the DACL, we would silently grant pipe access to every
//! local admin, not just the user.
//!
//! **Fix:** resolve the user SID via `TokenLinkedToken` — which returns the
//! *unelevated* sibling token of a UAC-elevated process — and inject its
//! user SID into the DACL explicitly:
//!
//! ```text
//! D:(A;;GA;;;<user-sid>)
//! ```
//!
//! When `TokenLinkedToken` fails (e.g. the user is logged in as
//! Administrator with no UAC split), we fall back to the current token's
//! `TokenUser`.  In that case the owner and user are identical anyway.
//!
//! # API surface
//!
//! * [`crate::pipe::PipeName`] — validated newtype wrapping a Windows
//!   named-pipe path of the form `\\.\pipe\<name>`.  The canonical constructor
//!   [`crate::pipe::PipeName::for_current_user`] computes the deterministic
//!   per-user pipe path; [`crate::pipe::PipeName::parse`] validates an
//!   arbitrary string.
//! * `current_user_sid_string` — linked-or-current token user SID as a Win32
//!   SDDL-compatible string (`"S-1-5-21-..."`).
//! * [`crate::pipe::OwnerOnlySd`] — RAII wrapper for a `SECURITY_DESCRIPTOR`
//!   granting `GENERIC_ALL` to a single user SID.  Pass
//!   `as_security_attributes()` to
//!   `ServerOptions::create_with_security_attributes_raw`.
//!
//! Every unsafe Win32 call in the UFFS named-pipe stack lives in this
//! file.  Keep it that way.

use core::fmt;
use std::io;
use std::os::windows::io::{AsRawHandle as _, HandleOrNull, OwnedHandle};

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE,
    TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER, TokenLinkedToken, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{PCWSTR, PWSTR};

/// SDDL revision 1 — the only revision Windows supports.
const SDDL_REVISION_1: u32 = 1;

// ── Public API ──────────────────────────────────────────────────────────

/// A validated Windows named-pipe path of the form `\\.\pipe\<name>`.
///
/// Centralises the producer + consumer surface for the per-user UFFS
/// daemon pipe so every call site is statically guaranteed to be talking
/// about *a* validated pipe path — not an arbitrary `String`.  Eliminates
/// the swap risk between pipe names and the many other strings that flow
/// through the IPC layer (executable paths, user SIDs, JSON-RPC payloads,
/// drive letters cast to strings, …).
///
/// # Invariants
///
/// Every `PipeName` value upholds, by construction:
///
/// 1. Starts with the Win32 named-pipe prefix `\\.\pipe\`.
/// 2. Has at least one character after the prefix (the pipe's *name*).
/// 3. Total length is within the Win32 named-pipe-path limit
///    ([`PipeName::MAX_TOTAL_LEN`]).
///
/// # Construction
///
/// * [`PipeName::for_current_user`] — the canonical per-user UFFS daemon pipe
///   path (`\\.\pipe\uffs-<fnv1a64-of-user-sid>`), computed deterministically
///   so client and daemon agree without shared state.
/// * [`PipeName::parse`] — validate an arbitrary owned-or-borrowed string
///   (useful for test fixtures and reading a peer-supplied path).
///
/// `PipeName` deliberately does **not** implement `From<String>` /
/// `From<&str>`: the only ways in are the two validated constructors
/// above, which is what makes the type a real correctness improvement.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PipeName(String);

/// Error returned by [`PipeName::parse`] when the input is not a valid
/// Windows named-pipe path.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PipeNameError {
    /// The input did not start with the required `\\.\pipe\` prefix.
    BadPrefix {
        /// The original (now-rejected) input, captured verbatim so the
        /// error message can quote it for the operator.
        raw: String,
    },
    /// The input had the prefix but nothing after it — a pipe path
    /// without a name is not a valid Win32 pipe identifier.
    Empty,
    /// The input exceeded [`PipeName::MAX_TOTAL_LEN`]; Win32 would
    /// refuse to create or open it anyway.
    TooLong {
        /// Length of the rejected input, in `char`s (`s.chars().count()`).
        len: usize,
    },
}

impl fmt::Display for PipeNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadPrefix { raw } => write!(
                f,
                "Windows named-pipe path must start with `\\\\.\\pipe\\` (got: `{raw}`)",
            ),
            Self::Empty => f.write_str(
                "Windows named-pipe path must have at least one character after `\\\\.\\pipe\\`",
            ),
            Self::TooLong { len } => write!(
                f,
                "Windows named-pipe path is {len} chars; Win32 limit is {} chars",
                PipeName::MAX_TOTAL_LEN,
            ),
        }
    }
}

impl core::error::Error for PipeNameError {}

impl PipeName {
    /// Required Win32 named-pipe path prefix (local machine, `pipe`
    /// device namespace).
    pub const PREFIX: &'static str = r"\\.\pipe\";

    /// Maximum total path length Win32 will accept for a named pipe.
    /// Documented by the `CreateNamedPipeW` MSDN reference as 256 chars
    /// including the prefix.
    pub const MAX_TOTAL_LEN: usize = 256;

    /// Compute the canonical per-user UFFS daemon pipe path.
    ///
    /// The result is deterministic per user: both daemon and client,
    /// running as the same Windows user, produce the same path without
    /// any shared state.  The FNV-1a hash is used purely for short,
    /// collision-resistant naming — **security comes from the DACL**,
    /// not from the name.
    ///
    /// # Errors
    ///
    /// Returns [`std::io::Error`] if the user SID cannot be resolved.  This
    /// should not happen on a normally functioning Windows session; if
    /// it does, the caller should log and exit rather than fall back to
    /// an insecure name.
    pub fn for_current_user() -> io::Result<Self> {
        let sid = current_user_sid_string()?;
        let hash = fnv1a_64(sid.as_bytes());
        Ok(Self(format!(r"\\.\pipe\uffs-{hash:016x}")))
    }

    /// Validate `input` and wrap it as a [`PipeName`].
    ///
    /// # Errors
    ///
    /// Returns [`PipeNameError`] when any of the [`PipeName`]
    /// invariants does not hold.
    pub fn parse<Input: Into<String>>(input: Input) -> Result<Self, PipeNameError> {
        let raw: String = input.into();
        if !raw.starts_with(Self::PREFIX) {
            return Err(PipeNameError::BadPrefix { raw });
        }
        if raw.len() == Self::PREFIX.len() {
            return Err(PipeNameError::Empty);
        }
        let len = raw.chars().count();
        if len > Self::MAX_TOTAL_LEN {
            return Err(PipeNameError::TooLong { len });
        }
        Ok(Self(raw))
    }

    /// Borrow the pipe path as a `&str` — for passing to Win32 FFI
    /// (`ServerOptions::create_with_security_attributes_raw`,
    /// `ClientOptions::open`, `tracing` fields, …).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for PipeName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PipeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Resolve the user SID of the interactive human user, as an SDDL string.
///
/// Returns the SID in the canonical string form, e.g.
/// `"S-1-5-21-3623811015-3361044348-30300820-1013"`.
///
/// Resolution order:
/// 1. `TokenLinkedToken` on the current process token — this yields the
///    *unelevated* sibling token when the process is UAC-elevated. Its
///    `TokenUser` is the real human user.
/// 2. If step 1 fails (no linked token, e.g. the user is a primary
///    Administrator), fall back to the current process token's `TokenUser`.
///
/// # Errors
///
/// Returns [`std::io::Error`] if both resolution paths fail — typically only
/// in very broken token scenarios.
pub(crate) fn current_user_sid_string() -> io::Result<String> {
    // Try the linked-token path first.
    match linked_token_user_sid() {
        Ok(sid) => Ok(sid),
        Err(primary_err) => {
            tracing::debug!(
                error = %primary_err,
                "TokenLinkedToken unavailable, falling back to current token user"
            );
            current_token_user_sid().map_err(|fallback_err| {
                io::Error::other(format!(
                    "failed to resolve user SID: linked-token: {primary_err}; \
                     current-token fallback: {fallback_err}"
                ))
            })
        }
    }
}

/// RAII wrapper around a `SECURITY_DESCRIPTOR` granting `GENERIC_ALL` to a
/// single user SID.
///
/// Construct with [`OwnerOnlySd::for_current_user`]; borrow with
/// [`OwnerOnlySd::as_security_attributes`].  The descriptor is allocated
/// by `ConvertStringSecurityDescriptorToSecurityDescriptorW` (backed by
/// `LocalAlloc`) and freed with `LocalFree` on drop.
pub struct OwnerOnlySd {
    /// Pointer returned by
    /// `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
    /// Owned — freed in `Drop`.
    sd: PSECURITY_DESCRIPTOR,
}

impl OwnerOnlySd {
    /// Build a DACL granting `GENERIC_ALL` to the current user (resolved
    /// via `current_user_sid_string`).
    ///
    /// # Errors
    ///
    /// Returns [`std::io::Error`] if SID resolution or SDDL conversion fails.
    pub fn for_current_user() -> io::Result<Self> {
        let sid = current_user_sid_string()?;
        Self::for_sid_string(&sid)
    }

    /// Build a DACL granting `GENERIC_ALL` to the given user SID string.
    ///
    /// The SID must be in canonical SDDL form (e.g. `"S-1-5-21-..."`).
    ///
    /// # Errors
    ///
    /// Returns [`std::io::Error`] if the SDDL conversion fails.
    pub(crate) fn for_sid_string(sid: &str) -> io::Result<Self> {
        // SDDL: DACL with one ACE — Allow, GenericAll, to <sid>.
        let sddl = format!("D:(A;;GA;;;{sid})");
        let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(core::iter::once(0)).collect();

        let mut sd = PSECURITY_DESCRIPTOR::default();

        // SAFETY: `ConvertStringSecurityDescriptorToSecurityDescriptorW`
        // parses the null-terminated UTF-16 SDDL string and allocates a
        // new SECURITY_DESCRIPTOR (via LocalAlloc).  We own the allocation
        // and free it in `Drop`.
        #[expect(unsafe_code, reason = "Win32 FFI — SDDL parse + SD allocation")]
        let result = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl_wide.as_ptr()),
                SDDL_REVISION_1,
                core::ptr::from_mut(&mut sd),
                None,
            )
        };

        result.map_err(|win_err| {
            io::Error::other(format!("SDDL '{sddl}' conversion failed: {win_err}"))
        })?;

        Ok(Self { sd })
    }

    /// Borrow as a `SECURITY_ATTRIBUTES` struct for passing to Win32
    /// `CreateNamedPipeW` / tokio
    /// `ServerOptions::create_with_security_attributes_raw`.
    ///
    /// The returned `SECURITY_ATTRIBUTES` borrows this descriptor; it must
    /// not outlive `self`.
    #[must_use]
    pub fn as_security_attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
            lpSecurityDescriptor: self.sd.0,
            bInheritHandle: false.into(),
        }
    }

    /// Raw pointer to the `SECURITY_ATTRIBUTES` — kept alive by `self`.
    ///
    /// Prefer [`OwnerOnlySd::as_security_attributes`] unless the target API
    /// takes a raw `*mut c_void`.
    #[must_use]
    pub const fn raw_security_descriptor(&self) -> *mut core::ffi::c_void {
        self.sd.0
    }
}

#[expect(
    unsafe_code,
    reason = "PSECURITY_DESCRIPTOR is *mut c_void but the allocation is owned exclusively"
)]
// SAFETY: `OwnerOnlySd` owns its `PSECURITY_DESCRIPTOR` allocation
// exclusively — the pointer is private, never aliased, and freed in
// `Drop`.  Moving the struct to another thread therefore moves the
// whole allocation with it, which is sound.  We do not implement `Sync`
// because two threads reading `self.sd.0` and passing it to Win32 APIs
// simultaneously has no documented guarantee in the Windows SDK.
unsafe impl Send for OwnerOnlySd {}

impl Drop for OwnerOnlySd {
    fn drop(&mut self) {
        // SAFETY: `self.sd` was allocated by
        // `ConvertStringSecurityDescriptorToSecurityDescriptorW` (the only
        // constructor stores the pointer of a successful conversion, so it
        // is never null) and the only deallocator Win32 guarantees for it is
        // `LocalFree`.  This is `drop`: nothing can use the pointer
        // afterwards.
        #[expect(unsafe_code, reason = "LocalFree required for LocalAlloc'd SD")]
        let leftover = unsafe { LocalFree(Some(HLOCAL(self.sd.0))) };
        if let Err(err) = local_free_outcome(leftover) {
            tracing::warn!(error = %err, "LocalFree refused a security descriptor; it stays allocated");
        }
    }
}

/// What a `LocalFree` call said: it returns null when the block was freed
/// and the block's own handle when Windows refused it.
///
/// Call it straight after `LocalFree`, with what that returned: the error
/// is the thread's last OS error.
///
/// # Errors
///
/// The system error behind a refused block, which is then still allocated.
pub(crate) fn local_free_outcome(leftover: HLOCAL) -> io::Result<()> {
    if leftover.0.is_null() {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// ── Internals ───────────────────────────────────────────────────────────

/// Resolve the linked (unelevated) token's user SID.
///
/// Fails with `ERROR_NO_SUCH_LOGON_SESSION` or similar when the current
/// token has no linked sibling (e.g. user logged in as a primary
/// Administrator).
fn linked_token_user_sid() -> io::Result<String> {
    let proc_token = open_current_process_token()?;
    let linked = query_linked_token(&proc_token)?;
    token_user_sid_string(&linked)
}

/// Resolve the current process token's user SID (no linked-token lookup).
fn current_token_user_sid() -> io::Result<String> {
    let token = open_current_process_token()?;
    token_user_sid_string(&token)
}

/// Take ownership of a token handle a Win32 call has just returned.
///
/// A null handle is refused (`NotFound`), so the returned value always owns
/// a real handle; it is closed when the value is dropped.
///
/// # Safety
///
/// `raw` must be null or an open handle that nothing else owns or closes.
#[expect(unsafe_code, reason = "adopt a raw Win32 handle")]
unsafe fn own_handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    // SAFETY: the caller guarantees `raw` is null or an open handle that is
    // owned by nobody else, which is exactly `HandleOrNull`'s contract.
    let maybe_null = unsafe { HandleOrNull::from_raw_handle(raw.0) };
    OwnedHandle::try_from(maybe_null)
        .map_err(|null_handle| io::Error::new(io::ErrorKind::NotFound, null_handle))
}

/// Open the current process's access token for queries (`TOKEN_QUERY`, the
/// only access right any caller in this crate needs).
pub(crate) fn open_current_process_token() -> io::Result<OwnedHandle> {
    let mut handle = HANDLE::default();
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that does not
    // need to be closed.
    #[expect(unsafe_code, reason = "Win32 pseudo-handle accessor")]
    let current_proc = unsafe { GetCurrentProcess() };
    // SAFETY: `OpenProcessToken` writes a token handle into `&mut handle`
    // on success.  `current_proc` is a valid pseudo-handle.
    #[expect(unsafe_code, reason = "Win32 token FFI")]
    let result =
        unsafe { OpenProcessToken(current_proc, TOKEN_QUERY, core::ptr::from_mut(&mut handle)) };
    result.map_err(|win_err| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("OpenProcessToken failed: {win_err}"),
        )
    })?;
    // SAFETY: `handle` was just returned by a successful `OpenProcessToken`
    // and is owned by nothing else.
    #[expect(unsafe_code, reason = "adopt the token handle")]
    unsafe {
        own_handle(handle)
    }
}

/// Call `GetTokenInformation(TokenLinkedToken)` and return the linked
/// token handle.
fn query_linked_token(token: &OwnedHandle) -> io::Result<OwnedHandle> {
    let mut linked = TOKEN_LINKED_TOKEN {
        LinkedToken: HANDLE::default(),
    };
    let mut returned_len = 0_u32;

    // SAFETY: `GetTokenInformation` with `TokenLinkedToken` writes a
    // `TOKEN_LINKED_TOKEN` struct (single HANDLE).  Out-pointer is valid.
    #[expect(unsafe_code, reason = "Win32 token FFI")]
    let result = unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenLinkedToken,
            Some(core::ptr::from_mut(&mut linked).cast()),
            u32::try_from(size_of::<TOKEN_LINKED_TOKEN>()).unwrap_or(0),
            core::ptr::from_mut(&mut returned_len),
        )
    };
    result.map_err(|win_err| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("TokenLinkedToken unavailable: {win_err}"),
        )
    })?;

    // SAFETY: on success `LinkedToken` is a new handle that this process
    // owns; a null one is refused by `own_handle`.
    #[expect(unsafe_code, reason = "adopt the linked token handle")]
    unsafe {
        own_handle(linked.LinkedToken)
    }
}

/// Bytes a `GetTokenInformation(TokenUser)` answer can need: a
/// [`TOKEN_USER`] header followed by the largest SID Windows can produce.
///
/// Laid out as one `repr(C)` value so the buffer is big enough and aligned
/// for the header by construction — no size probe, no length arithmetic.
#[repr(C)]
struct TokenUserBuffer {
    /// The header Win32 writes first; its `User.Sid` points into
    /// `sid_room`.
    header: TOKEN_USER,
    /// Room for the SID the header points to.
    sid_room: [u8; SECURITY_MAX_SID_SIZE as usize],
}

/// The user a token was issued to, as read by
/// `GetTokenInformation(TokenUser)`.
pub(crate) struct TokenUserInfo {
    /// What Win32 wrote.  Boxed because the header points into the same
    /// value: the heap block stays where it is when this struct moves.
    buffer: Box<TokenUserBuffer>,
}

impl TokenUserInfo {
    /// Read the user of `token` (a token opened with `TOKEN_QUERY`).
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] when `GetTokenInformation` refuses the query.
    pub(crate) fn of(token: &OwnedHandle) -> io::Result<Self> {
        let mut buffer = Box::new(TokenUserBuffer {
            header: TOKEN_USER::default(),
            sid_room: [0; SECURITY_MAX_SID_SIZE as usize],
        });
        let mut written = 0_u32;
        // SAFETY: the pointer / length pair describe the whole of `buffer`,
        // which is valid for writes and aligned for `TOKEN_USER`;
        // `&raw mut written` is a valid out-pointer.
        #[expect(unsafe_code, reason = "Win32 token FFI")]
        let result = unsafe {
            GetTokenInformation(
                HANDLE(token.as_raw_handle()),
                TokenUser,
                Some(core::ptr::from_mut(&mut *buffer).cast()),
                u32::try_from(size_of::<TokenUserBuffer>()).unwrap_or(0),
                &raw mut written,
            )
        };
        result.map_err(|win_err| {
            io::Error::other(format!("GetTokenInformation(TokenUser) failed: {win_err}"))
        })?;
        Ok(Self { buffer })
    }

    /// The user's SID.  The pointer is valid for as long as `self` is.
    pub(crate) fn sid(&self) -> PSID {
        self.buffer.header.User.Sid
    }
}

/// Extract the user SID from a token and convert to SDDL string form.
fn token_user_sid_string(token: &OwnedHandle) -> io::Result<String> {
    let user = TokenUserInfo::of(token)?;

    // Convert the SID to SDDL string form.
    let mut sid_wide = PWSTR::null();
    // SAFETY: `user.sid()` points into `user`, alive for the whole call;
    // `ConvertSidToStringSidW` allocates the string via `LocalAlloc` and we
    // free it with `LocalFree` below.
    #[expect(unsafe_code, reason = "Win32 SID conversion")]
    let conv_result =
        unsafe { ConvertSidToStringSidW(user.sid(), core::ptr::from_mut(&mut sid_wide)) };
    conv_result
        .map_err(|win_err| io::Error::other(format!("ConvertSidToStringSidW failed: {win_err}")))?;

    // SAFETY: `sid_wide` is a non-null, null-terminated UTF-16 string
    // allocated by the successful `ConvertSidToStringSidW` above — valid
    // until we `LocalFree` it.
    #[expect(unsafe_code, reason = "read null-terminated UTF-16 from Win32")]
    let decoded = unsafe { sid_wide.to_string() };

    // SAFETY: `ConvertSidToStringSidW` documents `LocalFree` as the
    // required deallocator for `sid_wide`, which is not used after this
    // call.
    #[expect(unsafe_code, reason = "LocalFree for LocalAlloc'd SID string")]
    let leftover = unsafe { LocalFree(Some(HLOCAL(sid_wide.0.cast()))) };
    if let Err(err) = local_free_outcome(leftover) {
        tracing::warn!(error = %err, "LocalFree refused a SID string; it stays allocated");
    }

    // A SID string is pure ASCII (`S-1-5-21-...`); anything that is not
    // even valid UTF-16 is an error, never something to patch up.
    decoded.map_err(|utf16_err| {
        io::Error::other(format!(
            "ConvertSidToStringSidW returned invalid UTF-16: {utf16_err}"
        ))
    })
}

/// FNV-1a 64-bit hash.  Not cryptographic — used only for short,
/// collision-resistant pipe names.  Security comes from the DACL.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    /// FNV-1a 64-bit offset basis.
    const OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
    /// FNV-1a 64-bit prime.
    const PRIME: u64 = 0x100_0000_01B3;

    bytes.iter().fold(OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    })
}

// ── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
