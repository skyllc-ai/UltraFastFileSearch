// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Client error types.

/// Errors that can occur when communicating with the daemon.
///
/// # `#[non_exhaustive]` decision (Phase 3b §3.6)
///
/// **Applied.**  The playbook explicitly calls error enums out as
/// canonical `#[non_exhaustive]` candidates, and the practical cost
/// here is zero: every external consumer in this workspace either
/// uses `if let Some(ClientError::Variant { … }) = …` (which is
/// already non-exhaustive by nature) or struct-literal-constructs a
/// specific variant (which `#[non_exhaustive]` on the **enum** does
/// not forbid — only on individual variants).  This unblocks adding
/// new error variants without a major-version bump once `uffs-client`
/// publishes.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Failed to connect to the daemon socket.
    #[error("connection failed: {0}")]
    ConnectionFailed(String),

    /// Failed to start the daemon process.
    #[error("daemon start failed: {0}")]
    DaemonStartFailed(String),

    /// Daemon is not running, the current process is not elevated, and
    /// the caller did not opt in to a UAC prompt.
    ///
    /// The CLI is expected to catch this variant and render a
    /// multi-option help message ("run as admin", "pass --elevate",
    /// "install broker service").  The embedded path is the daemon
    /// executable we would have spawned, included so downstream
    /// formatters can reproduce it verbatim.
    #[error(
        "daemon needs admin privileges to read NTFS Master File Tables \
         (would have spawned: {daemon_path})"
    )]
    DaemonNeedsElevation {
        /// Absolute path to the daemon executable that would have been
        /// spawned if elevation had been permitted.
        daemon_path: String,
    },

    /// I/O error during communication.
    #[error("I/O error: {0}")]
    Io(String),

    /// Protocol error (bad JSON, unexpected response format).
    #[error("protocol error: {0}")]
    Protocol(String),

    /// Response timeout.
    #[error("request timed out")]
    Timeout,

    /// Connection was closed by the daemon.
    #[error("connection closed")]
    ConnectionClosed,

    /// Daemon returned an RPC error.
    #[error("daemon error {code}: {message}")]
    DaemonError {
        /// JSON-RPC error code.
        code: i32,
        /// Error message.
        message: String,
    },
}

/// The code of a [`ClientError::DaemonError`] built from an answer that
/// declined in its result (`"ok": false`) instead of sending an error.
///
/// No released daemon answers that way; the check keeps such an answer
/// from reading as success.
pub const DECLINED_WITHOUT_CODE: i32 = 0;

/// Turn the daemon's answer to a request that returns nothing but "done"
/// into the caller's result.
///
/// Anything but an explicit `"ok": false` is an acknowledgement, so an
/// older daemon whose answer carries no `ok` field still reads as one.
///
/// # Errors
///
/// [`ClientError::DaemonError`] with the daemon's `message` when the
/// answer says `"ok": false`.
pub(crate) fn check_acknowledged(
    method: &str,
    result: &serde_json::Value,
) -> Result<(), ClientError> {
    if result.get("ok").and_then(serde_json::Value::as_bool) != Some(false) {
        return Ok(());
    }
    let message = result
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map_or_else(
            || format!("the daemon declined `{method}` and gave no reason"),
            ToOwned::to_owned,
        );
    Err(ClientError::DaemonError {
        code: DECLINED_WITHOUT_CODE,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::{ClientError, DECLINED_WITHOUT_CODE, check_acknowledged};

    /// `"ok": true`, and an answer from a daemon that sends no `ok` at
    /// all, are both an acknowledgement.
    #[test]
    fn an_answer_that_does_not_say_no_is_an_acknowledgement() {
        for answer in [
            serde_json::json!({"ok": true, "message": "refresh started"}),
            serde_json::json!({"ok": true}),
            serde_json::json!({}),
            serde_json::json!(null),
        ] {
            assert!(
                check_acknowledged("refresh", &answer).is_ok(),
                "not a refusal: {answer}"
            );
        }
    }

    /// `"ok": false` reaches the caller as an error that carries the
    /// daemon's own words.
    #[test]
    fn an_answer_that_says_no_is_an_error_with_the_reason() {
        let declined = serde_json::json!({"ok": false, "message": "a refresh is already running"});
        let Err(ClientError::DaemonError { code, message }) =
            check_acknowledged("refresh", &declined)
        else {
            panic!("an explicit no must be a daemon error");
        };
        assert_eq!(
            (code, message.as_str()),
            (DECLINED_WITHOUT_CODE, "a refresh is already running")
        );

        let silent = serde_json::json!({"ok": false});
        let Err(ClientError::DaemonError {
            message: stand_in, ..
        }) = check_acknowledged("keepalive", &silent)
        else {
            panic!("an explicit no must be a daemon error");
        };
        assert_eq!(
            stand_in,
            "the daemon declined `keepalive` and gave no reason"
        );
    }

    /// `DaemonNeedsElevation` Display output includes the daemon path
    /// verbatim so the CLI formatter and downstream tooling can rely
    /// on it.  Locks the public-facing error message in place.
    #[test]
    fn daemon_needs_elevation_display_includes_path() {
        let err = ClientError::DaemonNeedsElevation {
            daemon_path: r"C:\Program Files\uffs\uffsd.exe".to_owned(),
        };
        let rendered = err.to_string();
        assert!(
            rendered.contains(r"C:\Program Files\uffs\uffsd.exe"),
            "expected daemon path in Display output, got: {rendered}"
        );
        assert!(
            rendered.contains("admin"),
            "expected 'admin' in Display output for discoverability, got: {rendered}"
        );
    }

    /// Sanity-check that adjacent `ClientError` variants still format
    /// distinctly — guards against accidentally collapsing them under
    /// one `#[error]` attribute.
    #[test]
    fn client_error_variants_format_distinctly() {
        let connection = ClientError::ConnectionFailed("pipe closed".to_owned()).to_string();
        let needs_elev = ClientError::DaemonNeedsElevation {
            daemon_path: "uffsd".to_owned(),
        }
        .to_string();
        let start_failed = ClientError::DaemonStartFailed("boom".to_owned()).to_string();
        assert_ne!(connection, needs_elev);
        assert_ne!(connection, start_failed);
        assert_ne!(needs_elev, start_failed);
    }
}
