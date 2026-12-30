// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Windows half of [`super::process_state`].
//!
//! Being able to open a process is not the answer: Windows keeps an exited
//! process openable for as long as any handle to it is open (its parent's,
//! a monitoring tool's).  The probe opens the process for `SYNCHRONIZE`
//! (the one right the check needs) and asks whether its handle is
//! signalled, which it is from the moment the process has exited.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use super::ProcessState;

/// See [`super::process_state`].
///
/// [`ProcessState::Gone`] is a signalled handle, or an open refused with
/// `ERROR_INVALID_PARAMETER`, which is how Windows says no process has that
/// pid.  A process that may not be opened (`ERROR_ACCESS_DENIED` —
/// protected, or another user's), an open that fails for want of memory or
/// handles, and a wait that fails are all [`ProcessState::Inaccessible`].
pub(super) fn process_state(pid: u32) -> ProcessState {
    // SAFETY: `OpenProcess` is a well-defined Win32 API.  `pid`
    // is an integer; the kernel validates it.  On failure the
    // function returns `Err`, never a dangling handle.
    #[expect(unsafe_code, reason = "Win32 OpenProcess FFI for the process probe")]
    let result = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) };
    match result {
        Ok(handle) => {
            // SAFETY: `handle` was just returned by `OpenProcess` with
            // `SYNCHRONIZE` access and is still open.  A zero timeout
            // makes the call a poll: it never blocks.
            #[expect(unsafe_code, reason = "Win32 WaitForSingleObject FFI, zero timeout")]
            let wait = unsafe { WaitForSingleObject(handle, 0) };
            // SAFETY: `handle` was returned by `OpenProcess` above
            // and is not aliased.  Closing balances the open.
            #[expect(unsafe_code, reason = "CloseHandle balances OpenProcess above")]
            let close_result = unsafe { CloseHandle(handle) };
            if let Err(err) = close_result {
                tracing::debug!(pid, err = ?err, "process_state: CloseHandle failed");
            }
            if wait == WAIT_OBJECT_0 {
                // Signalled = exited.
                ProcessState::Gone
            } else if wait == WAIT_TIMEOUT {
                ProcessState::Running
            } else {
                // The wait itself failed: nothing is known.
                ProcessState::Inaccessible
            }
        }
        Err(err) => {
            // `ERROR_INVALID_PARAMETER` is the one failure that says "no
            // such process".  `code()` is an HRESULT (`0x80070057`), so
            // the comparison is against the HRESULT form.  Every other
            // failure leaves the question open.
            if err.code() == ERROR_INVALID_PARAMETER.to_hresult() {
                ProcessState::Gone
            } else {
                ProcessState::Inaccessible
            }
        }
    }
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;
