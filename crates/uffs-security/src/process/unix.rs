// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Unix half of [`super::process_state`].
//!
//! `kill(pid, 0)` alone does not answer the question.  It succeeds for a
//! process that has exited and whose parent has not yet collected its exit
//! status (a zombie): the entry in the process table is still there, the
//! program is not.  A daemon started by a long-running program (the MCP
//! server) stays in that state for as long as the program runs, so the
//! probe asks the system for the state of the process as well.

use std::io;

use super::ProcessState;

/// See [`super::process_state`].
pub(super) fn process_state(pid: u32) -> ProcessState {
    // A pid that does not fit `pid_t` names no process.  It must not wrap
    // to a negative number, which `kill` reads as a process group or as
    // "every process".
    let Ok(target_pid) = libc::pid_t::try_from(pid) else {
        return ProcessState::Gone;
    };
    // SAFETY: `kill(pid, 0)` is the POSIX existence check.  It sends no
    // signal — only the kernel's permission / existence check runs.
    #[expect(unsafe_code, reason = "libc::kill FFI for the existence check")]
    let ret = unsafe { libc::kill(target_pid, 0_i32) };
    if ret == 0_i32 {
        return if has_exited(target_pid) {
            ProcessState::Gone
        } else {
            ProcessState::Running
        };
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => ProcessState::Gone,
        // `EPERM`: the process exists and belongs to another user.  Any
        // other failure says nothing about the process.
        _ => ProcessState::Inaccessible,
    }
}

/// Whether the process `pid`, which `kill(pid, 0)` has just found, has
/// exited and is only waiting for its parent to collect its exit status.
///
/// Linux: the state field of `/proc/<pid>/stat`.  A system without `/proc`
/// gives no answer, which reads as "has not exited".
#[cfg(target_os = "linux")]
fn has_exited(pid: libc::pid_t) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| stat_says_exited(&stat))
}

/// Whether the line of `/proc/<pid>/stat` in `stat` names a process that
/// has exited: state `Z` (zombie) or `X` (dead).
///
/// The line is `pid (comm) state ...`.  The command name may hold spaces and
/// parentheses, so the state is the first field after the *last* `)`.
#[cfg(any(target_os = "linux", test))]
fn stat_says_exited(stat: &str) -> bool {
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|state| matches!(state, "Z" | "X" | "x"))
}

/// Whether the process `pid`, which `kill(pid, 0)` has just found, has
/// exited and is only waiting for its parent to collect its exit status.
///
/// macOS: `proc_pidinfo` describes every process of this user that runs.
/// For one that has exited it fails with `ESRCH`, although `kill` still
/// finds the process; a system that describes such a process instead says
/// so in `pbi_status`.
#[cfg(target_os = "macos")]
fn has_exited(pid: libc::pid_t) -> bool {
    let mut info = core::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let Ok(size) = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()) else {
        return false;
    };
    // SAFETY: `info` is a writable buffer of exactly `size` bytes, the size
    // `PROC_PIDTBSDINFO` asks for; the call writes at most that many.
    #[expect(unsafe_code, reason = "libc::proc_pidinfo FFI for the process state")]
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written < size {
        return io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    // SAFETY: the call reported that it wrote the whole structure, and the
    // buffer was zeroed before, so every field holds a value.
    #[expect(unsafe_code, reason = "read the structure proc_pidinfo filled")]
    let described = unsafe { info.assume_init() };
    described.pbi_status == libc::SZOMB
}

/// Whether the process `pid` has exited without being collected.
///
/// Other Unix systems: not asked; the answer of `kill(pid, 0)` stands.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn has_exited(_pid: libc::pid_t) -> bool {
    false
}

#[cfg(test)]
#[path = "unix_tests.rs"]
mod tests;
