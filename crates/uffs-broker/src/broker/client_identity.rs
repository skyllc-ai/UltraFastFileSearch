// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Who a broker client is.
//!
//! A client is accepted when the image of the process on the other end of
//! the pipe is named like the daemon and its signature meets
//! [`CLIENT_SIGNATURE_POLICY`].  Both are read from the process handle the
//! grant will duplicate into, so the process that is checked is the process
//! that is served.

use uffs_security::authenticode::{SignaturePolicy, SignatureVerdict, signature_verdict};

use super::audit_log;
use super::process_handle::{OwnedProcessHandle, verify_client_handle};

/// The signature the image of a broker client must carry.
///
/// The released binaries are not signed, so the broker can only refuse an
/// image that was signed and then changed.  An unsigned image named like the
/// daemon passes; the audit log records `signature=unsigned` for it.  Change
/// this to [`SignaturePolicy::RequireValid`] in the release whose binaries
/// are signed.
pub(super) const CLIENT_SIGNATURE_POLICY: SignaturePolicy = SignaturePolicy::RejectTampered;

/// The process on the other end of the pipe, as the identity checks and the
/// audit log name it.
#[derive(Clone, Copy)]
pub(super) struct ClientImage<'path> {
    /// Process id of the client.
    pub(super) pid: u32,
    /// Its image path exactly as Windows reports it, if it could be read.
    pub(super) image: Option<&'path std::ffi::OsStr>,
    /// The same path for the audit log, lossily decoded.
    pub(super) display: Option<&'path str>,
}

/// Verify the client's identity (`verify_client_handle` name allowlist +
/// Authenticode signature check).  Emits the appropriate REJECTED audit log on
/// failure.
///
/// Takes the already-open `client_process` handle (WI-8.1) and verifies the
/// image name read from **that** handle — the same handle the grant will
/// duplicate into — rather than re-resolving the PID.
///
/// Returns the verdict on the image's signature when the identity is
/// confirmed, `None` when the client is rejected.
pub(super) fn check_client_identity(
    client_process: &OwnedProcessHandle,
    client: ClientImage<'_>,
) -> Option<SignatureVerdict> {
    let ClientImage {
        pid,
        image: image_path,
        display: exe,
    } = client;
    if !verify_client_handle(client_process.raw()) {
        audit_log(
            "REJECTED",
            pid,
            exe,
            None,
            None,
            "identity verification failed",
        );
        tracing::warn!(pid, "Rejected broker client — not uffsd");
        return None;
    }

    // The name check above read the image path from this handle, so a
    // missing path here means the process went away in between.
    let Some(image) = image_path else {
        audit_log(
            "REJECTED",
            pid,
            exe,
            None,
            None,
            "could not read client image path",
        );
        tracing::warn!(pid, "Rejected broker client — image path unreadable");
        return None;
    };

    let signature = signature_verdict(image);
    if !signature.satisfies(CLIENT_SIGNATURE_POLICY) {
        audit_log(
            "REJECTED",
            pid,
            exe,
            None,
            Some(signature),
            "Authenticode verification failed",
        );
        tracing::warn!(pid, exe, %signature, "Rejected: Authenticode signature");
        return None;
    }

    tracing::debug!(pid, %signature, "Broker client verified");
    Some(signature)
}
