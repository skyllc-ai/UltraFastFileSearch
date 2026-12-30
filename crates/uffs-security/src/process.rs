// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Whether a process id names a running process.
//!
//! One probe for every place that reads a pid from a file and has to decide
//! whether its process is still there: the stale-PID-file checks of the
//! daemon and the clients, `uffs --daemon kill`, and the sweep of runtime
//! directories left behind by daemons that are gone.
//!
//! The answer is a [`ProcessState`], not a `bool`, because the callers
//! disagree about a process they are not allowed to look at: the sweep must
//! leave its directory alone, the daemon looking for its own earlier
//! instance knows it cannot be that one.
//!
//! | State | Unix | Windows |
//! |---|---|---|
//! | [`ProcessState::Running`] | `kill(pid, 0)` succeeds and the process has not exited | the process handle is not signalled |
//! | [`ProcessState::Inaccessible`] | `kill(pid, 0)` fails with `EPERM` | the process cannot be opened or polled, for any reason but "no such process" |
//! | [`ProcessState::Gone`] | `ESRCH`, or the process has exited and waits for its parent to collect it (a zombie) | no process has the pid, or its handle is signalled |

/// Unix probe: `kill(pid, 0)`, then a look at whether the process has
/// exited.
#[cfg(unix)]
#[path = "process/unix.rs"]
mod unix;
#[cfg(unix)]
use unix as platform;

/// Windows probe: open the process and poll its handle.
#[cfg(windows)]
#[path = "process/win.rs"]
mod win;
#[cfg(windows)]
use win as platform;

/// What a look at a process id found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    /// A process with this id is running, and this process may query it.
    Running,
    /// A process with this id exists, or may exist: this process is not
    /// allowed to look at it (another user's, a protected one), or the look
    /// failed for a reason that says nothing about the process.
    Inaccessible,
    /// No running process has this id.  It never existed, has exited, or
    /// has exited and is only still listed until its parent collects its
    /// exit status.
    Gone,
}

impl ProcessState {
    /// The process is running and this process may query it.
    ///
    /// The question of a caller that looks for a process of its own user: a
    /// pid it may not look at is not that process.
    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    /// The process is not known to be gone.
    ///
    /// The question of a caller that is about to delete or overwrite what
    /// belongs to the process: whatever could not be decided counts as
    /// running.
    #[must_use]
    pub const fn may_be_running(self) -> bool {
        !matches!(self, Self::Gone)
    }
}

/// Look at the process with id `pid`.
///
/// A pid is only a number: the system gives the pid of a process that is
/// gone to a later one.  A caller that needs to know *which* program runs
/// under the pid checks its image as well.
#[must_use]
pub fn process_state(pid: u32) -> ProcessState {
    platform::process_state(pid)
}
