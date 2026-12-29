// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Multi-drive reader orchestration and cache/update helpers.

use uffs_polars::DataFrame;

use crate::error::MftError;
#[cfg(not(windows))]
use crate::error::Result;
#[cfg(not(windows))]
use crate::reader::MftProgress;

/// `DataFrame`-backed multi-drive read helpers.
#[cfg(windows)]
mod dataframe;
/// Lean-index multi-drive read helpers.
#[cfg(windows)]
mod index;

/// Maximum number of drive-level reader tasks to run at once.
#[cfg(any(windows, test))]
pub(super) const MAX_CONCURRENT_DRIVE_READERS: usize = 4;

/// Returns the bounded drive-level task budget for multi-drive orchestration.
#[cfg(any(windows, test))]
pub(super) fn drive_reader_budget(total_drives: usize) -> usize {
    if total_drives == 0 {
        return 0;
    }

    let hardware_budget = std::thread::available_parallelism()
        .map_or(MAX_CONCURRENT_DRIVE_READERS, core::num::NonZeroUsize::get);

    total_drives
        .min(hardware_budget.max(1))
        .min(MAX_CONCURRENT_DRIVE_READERS)
}

/// Result from reading a single drive.
#[derive(Debug)]
pub struct DriveReadResult {
    /// The drive letter.
    pub drive: crate::platform::DriveLetter,
    /// The `DataFrame` (if successful).
    pub dataframe: Option<DataFrame>,
    /// The error (if failed).
    pub error: Option<MftError>,
}

/// Reads MFTs from multiple drives concurrently.
///
/// This struct orchestrates parallel reading of MFTs from multiple NTFS
/// volumes, merging the results into a single `DataFrame` with a `drive` column
/// to distinguish the source of each record.
///
/// # Example
///
/// ```rust,ignore
/// use uffs_mft::MultiDriveMftReader;
/// use uffs_mft::platform::DriveLetter;
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn core::error::Error>> {
///     let reader = MultiDriveMftReader::new(vec![
///         DriveLetter::C,
///         DriveLetter::D,
///         DriveLetter::E,
///     ]);
///     let df = reader.read_all().await?;
///     println!("Found {} files across all drives", df.height());
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone)]
pub struct MultiDriveMftReader {
    /// The drive letters to read from.
    drives: Vec<crate::platform::DriveLetter>,
}

impl MultiDriveMftReader {
    /// Creates a new multi-drive reader.
    ///
    /// # Arguments
    ///
    /// * `drives` - List of drive letters to read (e.g., `vec![DriveLetter::C,
    ///   DriveLetter::D, DriveLetter::E]`). Already validated and canonicalised
    ///   to uppercase by the [`crate::platform::DriveLetter`] newtype.
    #[must_use]
    pub const fn new(drives: Vec<crate::platform::DriveLetter>) -> Self {
        Self { drives }
    }

    /// Returns the list of drives this reader will process.
    #[must_use]
    pub fn drives(&self) -> &[crate::platform::DriveLetter] {
        &self.drives
    }

    /// Read MFTs from all drives (non-Windows stub).
    ///
    /// # Errors
    ///
    /// Always returns `MftError::PlatformNotSupported` on non-Windows
    /// platforms.
    #[cfg(not(windows))]
    #[expect(
        clippy::unused_async,
        reason = "async signature mirrors the Windows impl for cross-cfg API parity"
    )]
    pub async fn read_all(&self) -> Result<DataFrame> {
        Err(MftError::PlatformNotSupported)
    }

    /// Read MFTs with progress (non-Windows stub).
    ///
    /// # Errors
    ///
    /// Always returns `MftError::PlatformNotSupported` on non-Windows
    /// platforms.
    #[cfg(not(windows))]
    #[expect(
        clippy::unused_async,
        reason = "async signature and by-value callback mirror the Windows impl for cross-cfg API parity"
    )]
    pub async fn read_with_progress<F>(&self, _callback: F) -> Result<DataFrame>
    where
        F: Fn(crate::platform::DriveLetter, MftProgress) + Send + Sync + Clone + 'static,
    {
        Err(MftError::PlatformNotSupported)
    }

    /// Read all drives detailed (non-Windows stub).
    ///
    /// # Errors
    ///
    /// Always returns `MftError::PlatformNotSupported` on non-Windows
    /// platforms.
    #[cfg(not(windows))]
    #[expect(
        clippy::unused_async,
        reason = "async signature mirrors the Windows impl for cross-cfg API parity"
    )]
    pub async fn read_all_detailed(&self) -> Result<Vec<DriveReadResult>> {
        Err(MftError::PlatformNotSupported)
    }

    /// Read MFTs from all drives into lean index (non-Windows stub).
    ///
    /// # Errors
    ///
    /// Always returns `MftError::PlatformNotSupported` on non-Windows
    /// platforms.
    #[cfg(not(windows))]
    #[expect(
        clippy::unused_async,
        reason = "async signature mirrors the Windows impl for cross-cfg API parity"
    )]
    pub async fn read_all_index(&self) -> Result<Vec<crate::index::MftIndex>> {
        Err(MftError::PlatformNotSupported)
    }

    /// Read MFTs with progress into lean index (non-Windows stub).
    ///
    /// # Errors
    ///
    /// Always returns `MftError::PlatformNotSupported` on non-Windows
    /// platforms.
    #[cfg(not(windows))]
    #[expect(
        clippy::unused_async,
        reason = "async signature and by-value callback mirror the Windows impl for cross-cfg API parity"
    )]
    pub async fn read_all_index_with_progress<F>(
        &self,
        _callback: F,
    ) -> Result<Vec<crate::index::MftIndex>>
    where
        F: Fn(crate::platform::DriveLetter, MftProgress) + Send + Sync + Clone + 'static,
    {
        Err(MftError::PlatformNotSupported)
    }

    /// Read MFTs with cache support (non-Windows stub).
    ///
    /// # Errors
    ///
    /// Always returns `MftError::PlatformNotSupported` on non-Windows
    /// platforms.
    #[cfg(not(windows))]
    #[expect(
        clippy::unused_async,
        reason = "async signature mirrors the Windows impl for cross-cfg API parity"
    )]
    pub async fn read_all_index_cached(
        &self,
        _ttl_seconds: u64,
    ) -> Result<Vec<crate::index::MftIndex>> {
        Err(MftError::PlatformNotSupported)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_CONCURRENT_DRIVE_READERS, drive_reader_budget};

    #[test]
    fn drive_reader_budget_handles_empty_input() {
        assert_eq!(drive_reader_budget(0), 0);
    }

    #[test]
    fn drive_reader_budget_never_exceeds_drive_count() {
        assert_eq!(drive_reader_budget(1), 1);
        assert!(drive_reader_budget(3) <= 3);
    }

    #[test]
    fn drive_reader_budget_caps_drive_fan_out() {
        assert!(
            drive_reader_budget(MAX_CONCURRENT_DRIVE_READERS + 8) <= MAX_CONCURRENT_DRIVE_READERS
        );
    }
}
