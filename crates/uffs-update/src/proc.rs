// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Process identity: "is this PID still the program we recorded?".
//!
//! A PID alone never answers that: once its process is gone the OS hands the
//! number to an unrelated one. Every question asked here therefore names the
//! program it expects to find behind the PID.

use std::path::Path;

use sysinfo::{
    Pid, Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind,
};

/// `true` if `pid` is a live process whose image name starts with `stem`.
///
/// A prefix, not the exact file name: the name carries `.exe` on Windows, and
/// an updater that replaced its own image runs from `uffs-update.exe.bak`
/// (§19.7). A process that has exited but was not reaped yet is not running.
pub(crate) fn is_running(pid: u32, stem: &str) -> bool {
    let target = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[target]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system
        .process(target)
        .is_some_and(|process| runs(process, stem))
}

/// `true` if any live process runs `stem` from `image` (from anywhere when the
/// image path is not known).
pub(crate) fn is_image_running(stem: &str, image: Option<&Path>) -> bool {
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    system.processes().values().any(|process| {
        runs(process, stem) && image.is_none_or(|wanted| process.exe() == Some(wanted))
    })
}

/// `true` if `process` is live and its image name starts with `stem`.
fn runs(process: &Process, stem: &str) -> bool {
    !matches!(
        process.status(),
        ProcessStatus::Zombie | ProcessStatus::Dead
    ) && process
        .name()
        .to_ascii_lowercase()
        .as_encoded_bytes()
        .starts_with(stem.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{is_image_running, is_running};

    /// Image stem of this test binary (`uffs_update-<hash>`).
    const TEST_STEM: &str = "uffs_update";

    #[test]
    fn current_process_is_running_under_its_own_name() {
        assert!(is_running(std::process::id(), TEST_STEM));
    }

    #[test]
    fn a_live_pid_of_another_program_is_not_the_one_we_recorded() {
        assert!(!is_running(std::process::id(), "uffs-watchdog"));
    }

    #[test]
    fn a_running_image_is_found_by_its_path() {
        let exe = std::env::current_exe().expect("self");
        assert!(is_image_running(TEST_STEM, Some(&exe)));
        assert!(is_image_running(TEST_STEM, None));
        assert!(!is_image_running(
            TEST_STEM,
            Some(Path::new("/nowhere/uffs_update"))
        ));
    }

    #[test]
    fn improbable_pid_is_not_running() {
        assert!(!is_running(u32::MAX, TEST_STEM));
    }

    #[test]
    fn an_exited_child_that_was_not_reaped_is_not_running() {
        let mut child = std::process::Command::new(std::env::current_exe().expect("self"))
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        let gone = crate::quiesce::wait_until(core::time::Duration::from_secs(20), || {
            !is_running(pid, TEST_STEM)
        });
        child.wait().expect("reap");
        assert!(gone, "an exited child must not count as running");
    }
}
