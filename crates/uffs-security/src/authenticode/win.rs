// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! In-process Authenticode (`WinVerifyTrust`) signature verification.
//!
//! The one place that calls `WinVerifyTrust`.  The Access Broker uses it to
//! look at the image of a client before it hands that client a volume
//! handle.
//!
//! [`signature_verdict`] says what the trust provider found:
//! [`SignatureVerdict::Valid`], [`SignatureVerdict::Unsigned`],
//! [`SignatureVerdict::Tampered`] or [`SignatureVerdict::NotTrusted`].  What
//! a caller accepts is its own decision, named by a [`SignaturePolicy`].
//!
//! The verdict is cached per `(image path, modification time)`, so repeated
//! checks of one image verify once and a replaced image (different
//! modification time) is verified again.  The key is the path and the
//! modification time, not the content: an image put at the same path with
//! the same modification time gets the cached verdict.  Setting that time
//! takes the same write access to the file as replacing it.

#![cfg(windows)]

use core::fmt;
use std::ffi::{OsStr, OsString};
use std::time::SystemTime;

/// What `WinVerifyTrust` found about the embedded signature of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureVerdict {
    /// The image carries a signature that matches its content and chains to
    /// a root this machine trusts.
    Valid,
    /// The image carries no signature (`TRUST_E_NOSIGNATURE`).
    Unsigned,
    /// The image carries a signature and was changed after it was signed
    /// (`TRUST_E_BAD_DIGEST`).
    Tampered,
    /// Every other answer, with the status `WinVerifyTrust` returned: a
    /// signer this machine does not trust, an expired certificate, a file
    /// that is no image or cannot be read.
    NotTrusted(i32),
}

impl SignatureVerdict {
    /// Name the verdict for a `WinVerifyTrust` return value.
    #[must_use]
    pub const fn from_status(status: i32) -> Self {
        use windows::Win32::Foundation::{S_OK, TRUST_E_BAD_DIGEST, TRUST_E_NOSIGNATURE};

        if status == S_OK.0 {
            Self::Valid
        } else if status == TRUST_E_NOSIGNATURE.0 {
            Self::Unsigned
        } else if status == TRUST_E_BAD_DIGEST.0 {
            Self::Tampered
        } else {
            Self::NotTrusted(status)
        }
    }

    /// Whether an image with this verdict is acceptable under `policy`.
    #[must_use]
    pub const fn satisfies(self, policy: SignaturePolicy) -> bool {
        match policy {
            SignaturePolicy::RejectTampered => !matches!(self, Self::Tampered),
            SignaturePolicy::RequireValid => matches!(self, Self::Valid),
        }
    }
}

impl fmt::Display for SignatureVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Valid => f.write_str("valid"),
            Self::Unsigned => f.write_str("unsigned"),
            Self::Tampered => f.write_str("tampered"),
            Self::NotTrusted(status) => write!(f, "not trusted ({status:#010X})"),
        }
    }
}

/// Which verdicts a caller accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignaturePolicy {
    /// Accept every image except a [`SignatureVerdict::Tampered`] one.
    ///
    /// An image without a signature passes, and so does one whose signer is
    /// not trusted.  This policy therefore stops only the change of a signed
    /// image; for an image that was never signed it stops nothing.  It is
    /// the policy for as long as the released binaries are unsigned.
    RejectTampered,
    /// Accept only a [`SignatureVerdict::Valid`] image.
    ///
    /// Usable once the released binaries are signed: it rejects the
    /// unsigned ones.
    RequireValid,
}

/// Map of image path → (image modification time, verdict) backing
/// [`AUTHENTICODE_CACHE`].
type AuthenticodeCache =
    std::collections::HashMap<OsString, (Option<SystemTime>, SignatureVerdict)>;

/// Per-image cache of verdicts, invalidated by the image's modification
/// time.
static AUTHENTICODE_CACHE: std::sync::OnceLock<std::sync::Mutex<AuthenticodeCache>> =
    std::sync::OnceLock::new();

/// Verify the embedded Authenticode signature of the image at `image`.
///
/// In-process `WinVerifyTrust`, without any dialog and without network
/// access.  The path is passed to Windows as it is, so the file that is
/// verified is the file the path names, also when the path is not valid
/// Unicode.  The verdict is cached per `(image, modification time)`.
#[must_use]
pub fn signature_verdict(image: &OsStr) -> SignatureVerdict {
    let mtime = std::fs::metadata(image)
        .and_then(|meta| meta.modified())
        .ok();
    if let Some(cached) = cached_verdict(image, mtime) {
        return cached;
    }
    let verdict = SignatureVerdict::from_status(trust_status(image));
    store_verdict(image, mtime, verdict);
    verdict
}

/// Read a cached verdict for `image`, valid only while the stored
/// modification time still matches the image's current one.
fn cached_verdict(image: &OsStr, mtime: Option<SystemTime>) -> Option<SignatureVerdict> {
    let cache = AUTHENTICODE_CACHE.get()?;
    // Copy the entry out and release the lock before comparing.
    let (stored_mtime, verdict) = cache.lock().ok()?.get(image).copied()?;
    (stored_mtime == mtime).then_some(verdict)
}

/// Store a verdict for `image` under its current modification time.
fn store_verdict(image: &OsStr, mtime: Option<SystemTime>, verdict: SignatureVerdict) {
    let cache =
        AUTHENTICODE_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut guard) = cache.lock() {
        guard.insert(image.to_owned(), (mtime, verdict));
    }
}

/// Describe the file `WinVerifyTrust` is to verify: the image at the
/// null-terminated UTF-16 path `wide_path`, opened by the trust provider
/// itself (no caller-supplied handle, no known subject).
///
/// The returned struct borrows `wide_path` through a raw pointer; the caller
/// keeps the buffer alive for as long as the struct is in use.
fn trust_file_info(wide_path: &[u16]) -> windows::Win32::Security::WinTrust::WINTRUST_FILE_INFO {
    use windows::Win32::Security::WinTrust::WINTRUST_FILE_INFO;
    use windows::core::PCWSTR;

    WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(size_of::<WINTRUST_FILE_INFO>()).unwrap_or(0),
        pcwszFilePath: PCWSTR(wide_path.as_ptr()),
        ..Default::default()
    }
}

/// Build the `WinVerifyTrust` request for the file described by `file_info`.
///
/// The request is what makes the check safe to run unattended inside a
/// service:
///
/// * `WTD_UI_NONE` — never show a dialog, whatever the verdict.
/// * `WTD_REVOKE_NONE` — no revocation check, so no network I/O. This is the
///   zero default of `fdwRevocationChecks`, which is therefore left to
///   `Default`; the tests pin the value.
/// * `WTD_CHOICE_FILE` — verify the file itself (its embedded signature).
/// * `WTD_STATEACTION_VERIFY` — keep the provider state until the caller's
///   `WTD_STATEACTION_CLOSE` call releases it.
///
/// The returned struct borrows `file_info` through a raw pointer; the caller
/// keeps it alive for as long as the request is in use.
fn trust_request(
    file_info: &mut windows::Win32::Security::WinTrust::WINTRUST_FILE_INFO,
) -> windows::Win32::Security::WinTrust::WINTRUST_DATA {
    use windows::Win32::Security::WinTrust::{
        WINTRUST_DATA, WINTRUST_DATA_0, WTD_CHOICE_FILE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    WINTRUST_DATA {
        cbStruct: u32::try_from(size_of::<WINTRUST_DATA>()).unwrap_or(0),
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: core::ptr::from_mut(file_info),
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    }
}

/// The status `WinVerifyTrust` returns for the image at `image`.
#[expect(unsafe_code, reason = "FFI: WinVerifyTrust signature verification")]
fn trust_status(image: &OsStr) -> i32 {
    use std::os::windows::ffi::OsStrExt as _;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WTD_STATEACTION_CLOSE, WinVerifyTrust,
    };

    let wide: Vec<u16> = image.encode_wide().chain(core::iter::once(0)).collect();
    let mut file_info = trust_file_info(&wide);
    let mut data = trust_request(&mut file_info);
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;

    // SAFETY: `data` / `file_info` / `wide` / `action` outlive both calls; the
    // payload is a valid `*mut WINTRUST_DATA` reinterpreted as the documented
    // `*mut c_void`.  `WinVerifyTrust` takes the action GUID by `*mut` but does
    // not mutate it.
    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            core::ptr::from_mut(&mut action),
            core::ptr::from_mut(&mut data).cast(),
        )
    };

    // Always release the trust state, whatever the verdict.
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: same `data` / `action` from the VERIFY call; CLOSE frees its
    // state.
    let close_status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            core::ptr::from_mut(&mut action),
            core::ptr::from_mut(&mut data).cast(),
        )
    };
    // The verdict is `status`; the CLOSE call only releases state. Its own
    // status is recorded, not acted on: there is nothing left to release.
    tracing::trace!(
        image = %std::path::Path::new(image).display(),
        status,
        close_status,
        "WinVerifyTrust"
    );

    status
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
