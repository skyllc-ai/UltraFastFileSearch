// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! In-process Authenticode (`WinVerifyTrust`) signature verification.
//!
//! The single shared implementation used by both the Access Broker
//! (verifying its client image) and the self-updater (verifying a
//! downloaded binary before it is allowed to replace anything).
//!
//! Consolidated here so the one piece of `WinVerifyTrust` FFI lives in a
//! single audited place rather than drifting across crates. Includes a
//! per-`(exe_path, mtime)` result cache so repeated checks of the same
//! image verify once; a replaced binary (different mtime) is a cache
//! **miss** and is re-verified.  The key is the path and the modification
//! time, not the content: an image put at the same path with the same
//! modification time gets the cached verdict.  Setting that time takes the
//! same write access to the file as replacing it.

#![cfg(windows)]

/// Map of `exe_path` → (image mtime, verdict) backing [`AUTHENTICODE_CACHE`].
type AuthenticodeCache = std::collections::HashMap<String, (Option<std::time::SystemTime>, bool)>;

/// Per-`exe_path` cache of verification results, invalidated by image mtime.
static AUTHENTICODE_CACHE: std::sync::OnceLock<std::sync::Mutex<AuthenticodeCache>> =
    std::sync::OnceLock::new();

/// Verify the Authenticode signature of the executable at `exe_path`.
///
/// In-process `WinVerifyTrust`. The result is cached per `(exe_path,
/// mtime)` so repeated checks of the same image verify only once.
///
/// **Policy:** reject only a **tampered** image (`TRUST_E_BAD_DIGEST` /
/// hash mismatch); accept `Valid`, `NotSigned` (unsigned dev builds),
/// and any other non-tamper state. Callers that require a *valid*
/// signature (not merely "untampered") must layer that on top — this
/// primitive matches the broker's long-standing "reject only tamper"
/// contract so the unsigned dev daemon still passes.
#[must_use]
pub fn verify_authenticode(exe_path: &str) -> bool {
    let mtime = std::fs::metadata(exe_path)
        .and_then(|meta| meta.modified())
        .ok();
    if let Some(cached) = cached_authenticode(exe_path, mtime) {
        return cached;
    }
    let trusted = win_verify_trust(exe_path);
    store_authenticode(exe_path, mtime, trusted);
    trusted
}

/// Read a cached verification for `exe_path`, valid only while the stored
/// mtime still matches the image's current mtime.
fn cached_authenticode(exe_path: &str, mtime: Option<std::time::SystemTime>) -> Option<bool> {
    let cache = AUTHENTICODE_CACHE.get()?;
    // Copy the entry out and release the lock before comparing.
    let (stored_mtime, result) = cache.lock().ok()?.get(exe_path).copied()?;
    (stored_mtime == mtime).then_some(result)
}

/// Store a verification result for `exe_path` keyed by its current mtime.
fn store_authenticode(exe_path: &str, mtime: Option<std::time::SystemTime>, result: bool) {
    let cache =
        AUTHENTICODE_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut guard) = cache.lock() {
        guard.insert(exe_path.to_owned(), (mtime, result));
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

/// In-process Authenticode verification of `exe_path` via `WinVerifyTrust`.
#[expect(unsafe_code, reason = "FFI: WinVerifyTrust signature verification")]
fn win_verify_trust(exe_path: &str) -> bool {
    use windows::Win32::Foundation::{HWND, TRUST_E_BAD_DIGEST};
    use windows::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WTD_STATEACTION_CLOSE, WinVerifyTrust,
    };

    let wide: Vec<u16> = exe_path.encode_utf16().chain(core::iter::once(0)).collect();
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
    tracing::trace!(exe_path, status, close_status, "WinVerifyTrust");

    status != TRUST_E_BAD_DIGEST.0
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
