// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Reading a drive's source again, for the `refresh` RPC.
//!
//! [`crate::index::IndexManager::refresh`] hands each drive it holds in
//! memory to a [`DriveReloader`] and swaps in what comes back. The
//! production reloader, [`SourceDriveReloader`], works out where the drive
//! came from (a snapshot device, a live volume, a capture file) and reads
//! that again through [`uffs_core::compact::reload_drive`], which serves no
//! cache. Tests inject reloaders that answer from memory, so no test reads
//! a volume or writes the machine's cache directory.

use uffs_core::compact::{DriveCompactIndex, IndexSource, LoadTiming, MftSource};

/// One drive to read again.
pub(crate) struct ReloadRequest {
    /// The drive.
    pub(crate) letter: uffs_mft::platform::DriveLetter,
    /// Where the index the daemon holds for it was built from.
    pub(crate) source: IndexSource,
    /// The snapshot device it was read from, when it was not the live
    /// volume of that letter (`--device PATH=LETTER`).
    pub(crate) device_path: Option<String>,
    /// Leave the on-disk caches as they are (the daemon runs `--no-cache`).
    pub(crate) no_cache: bool,
}

/// Source of a fresh index for a drive the daemon already holds.
///
/// Synchronous, like [`super::body_loader::BodyLoader`]: the caller runs it
/// on the blocking pool.
pub(crate) trait DriveReloader: Send + Sync + 'static {
    /// Read the drive's source again and build its index.
    ///
    /// # Errors
    ///
    /// Returns an error when the source cannot be read on this machine or
    /// its contents cannot be parsed. The caller keeps the index it has.
    fn reload(&self, request: &ReloadRequest) -> anyhow::Result<(DriveCompactIndex, LoadTiming)>;
}

/// Production reloader: the drive's own source, read again.
pub(crate) struct SourceDriveReloader;

impl DriveReloader for SourceDriveReloader {
    fn reload(&self, request: &ReloadRequest) -> anyhow::Result<(DriveCompactIndex, LoadTiming)> {
        let IndexSource::MftFile(path) = &request.source;
        let reads_a_volume = request.device_path.is_some() || is_live_drive_marker(path);
        if reads_a_volume && !volume_reads_supported() {
            anyhow::bail!(
                "drive {} was read from a volume, and only Windows can read one again",
                request.letter
            );
        }
        let source = mft_source_for(request, path);
        uffs_core::compact::reload_drive(&source, request.no_cache)
    }
}

/// Where to read `request`'s drive from.
///
/// A snapshot device comes first: its drive letter names the live volume
/// the snapshot was taken *from*, and reading that volume instead would
/// swap live data into an index that is meant to be a point in time. Then
/// the live-volume marker (see [`is_live_drive_marker`]); anything else is
/// a capture file on disk.
///
/// The caller has already refused a volume read where
/// [`volume_reads_supported`] is false, so on such a machine this only
/// ever sees a capture file.
fn mft_source_for(request: &ReloadRequest, path: &std::path::Path) -> MftSource {
    #[cfg(windows)]
    {
        if let Some(device_path) = &request.device_path {
            return MftSource::Device(device_path.clone(), request.letter);
        }
        if is_live_drive_marker(path) {
            return MftSource::Live(request.letter);
        }
    }
    MftSource::File(path.to_path_buf(), Some(request.letter))
}

/// Path-shape test: a recorded source of at most two characters (`"C:"`)
/// stands for the live volume of that letter, not for a file on disk.
pub(crate) fn is_live_drive_marker(mft_path: &std::path::Path) -> bool {
    mft_path.to_string_lossy().len() <= 2
}

/// Whether this build can read a volume (live or snapshot device). Raw
/// volume access is Windows'; everywhere else only capture files load.
const fn volume_reads_supported() -> bool {
    cfg!(windows)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use uffs_core::compact::IndexSource;

    use super::{DriveReloader as _, ReloadRequest, SourceDriveReloader, is_live_drive_marker};

    /// The threshold is `len <= 2`, so a trailing backslash already makes
    /// a path a real one.
    #[test]
    fn the_live_marker_is_a_bare_drive() {
        assert!(is_live_drive_marker(Path::new("C:")));
        assert!(is_live_drive_marker(Path::new("d:")));
        assert!(is_live_drive_marker(Path::new("D")));

        assert!(!is_live_drive_marker(Path::new("C:\\")));
        assert!(!is_live_drive_marker(Path::new("C:\\snap\\C_mft.iocp")));
        assert!(!is_live_drive_marker(Path::new("./C_mft.iocp")));
    }

    /// Off Windows a drive that came from a volume is refused in words,
    /// before anything is opened: neither as the live volume nor as a
    /// file named `C:`.
    #[cfg(not(windows))]
    #[test]
    fn a_volume_is_not_read_again_where_volumes_cannot_be_read() {
        let live = ReloadRequest {
            letter: uffs_mft::platform::DriveLetter::C,
            source: IndexSource::MftFile("C:".into()),
            device_path: None,
            no_cache: true,
        };
        let snapshot = ReloadRequest {
            letter: uffs_mft::platform::DriveLetter::D,
            source: IndexSource::MftFile("/captures/D_mft.iocp".into()),
            device_path: Some(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy7".to_owned()),
            no_cache: true,
        };

        for request in [live, snapshot] {
            let refused = SourceDriveReloader.reload(&request).map(|_loaded| ());
            let reason = refused
                .expect_err("a volume cannot be read here")
                .to_string();
            assert!(
                reason.contains("only Windows"),
                "the refusal must say why: {reason}"
            );
        }
    }

    /// A capture file that is gone fails the reload: the file is opened,
    /// whatever a cache for that letter may hold.
    #[test]
    fn a_capture_file_is_opened_again() {
        let request = ReloadRequest {
            letter: uffs_mft::platform::DriveLetter::G,
            source: IndexSource::MftFile("/nonexistent/uffs-reload-test/G_mft.iocp".into()),
            device_path: None,
            no_cache: true,
        };
        let outcome = SourceDriveReloader.reload(&request).map(|_loaded| ());
        assert!(
            outcome.is_err(),
            "a missing capture file must fail the reload, not be answered from a cache"
        );
    }
}
