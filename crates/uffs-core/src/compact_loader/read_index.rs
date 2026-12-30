// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Getting the `MftIndex` a compact index is built from: out of the `.uffs`
//! index cache, or by reading the source (a capture file, a live volume, a
//! snapshot device).
//!
//! [`CacheUse`] says which of the two a load may do. It replaced a bare
//! `no_cache: bool`, which could say "use the caches" and "leave them
//! alone" but not the third thing a reload needs: read the source again
//! *and* put what was read into the caches.

use uffs_mft::index::MftIndex;

use crate::compact::INDEX_TTL_SECONDS;

/// The age below which a live volume's index cache is served on a
/// [`CacheUse::Renew`]: zero seconds, which no cache is younger than.
#[cfg(windows)]
const RENEW_TTL_SECONDS: u64 = 0;

/// What a load takes from the on-disk index caches, and what it leaves
/// in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CacheUse {
    /// Serve a cache that is young enough; after a read, write the caches.
    Reuse,
    /// Read the source again whatever the caches hold, then write them.
    Renew,
    /// Read the source again and write no compact cache.
    Bypass,
}

impl CacheUse {
    /// The two modes the public `no_cache` flag of a first load can ask for.
    pub(super) const fn for_load(no_cache: bool) -> Self {
        if no_cache { Self::Bypass } else { Self::Reuse }
    }

    /// The two modes a reload can ask for: it never serves a cache.
    pub(super) const fn for_reload(no_cache: bool) -> Self {
        if no_cache { Self::Bypass } else { Self::Renew }
    }

    /// Whether a cached index that is young enough stands in for a read.
    pub(super) const fn serves_cached_index(self) -> bool {
        matches!(self, Self::Reuse)
    }

    /// Whether the compact cache is written from what this load built.
    pub(super) const fn writes_compact_cache(self) -> bool {
        matches!(self, Self::Reuse | Self::Renew)
    }
}

/// Parse a `.uffs` MFT file into `MftIndex`, choosing the parser that
/// matches the file format.
///
/// IOCP captures must use `load_iocp_to_index` (unified `process_record`
/// path) which mirrors the Windows LIVE inline parser exactly.  The
/// generic `load_raw_to_index_with_options` dispatches IOCP to
/// `load_iocp_capture_to_index` (`MftRecordMerger` multi-pass path) which
/// produces different `total_stream_count` values and therefore
/// different tree metrics (descendants, treesize) — a known parity
/// divergence that we avoid by picking the right parser up front.
fn parse_mft_file_to_index(
    mft_path: &std::path::Path,
    drive_letter: uffs_mft::platform::DriveLetter,
) -> anyhow::Result<MftIndex> {
    // `?` performs the `MftError → anyhow::Error` conversion via
    // `From<MftError> for anyhow::Error`, matching the original
    // inline call site's behaviour.
    let is_iocp = uffs_mft::is_iocp_capture(mft_path).unwrap_or(false);
    if is_iocp {
        tracing::info!(
            drive = %drive_letter,
            "📼 IOCP capture detected — using unified process_record parser for parity"
        );
        return Ok(uffs_mft::load_iocp_to_index(mft_path)?);
    }
    let options = uffs_mft::raw::LoadRawOptions {
        header_only: false,
        volume_letter: Some(drive_letter),
        forensic: false,
    };
    Ok(uffs_mft::MftReader::load_raw_to_index_direct(
        mft_path, &options,
    )?)
}

/// Kick off the post-parse background cache save and emit a matching
/// tracing line for success or failure.
fn spawn_mft_cache_save(index: &MftIndex, drive_letter: uffs_mft::platform::DriveLetter) {
    match uffs_mft::cache::save_to_cache_background(
        index,
        drive_letter,
        0,
        0,
        uffs_mft::usn::Usn::ZERO,
    ) {
        Ok(()) => {
            tracing::info!(drive = %drive_letter, "💾 MFT cache save started (background)");
        }
        Err(err) => {
            tracing::warn!(
                drive = %drive_letter,
                error = %err,
                "Failed to start .uffs cache save"
            );
        }
    }
}

/// Load `MftIndex` from an offline file (cache → cold parse).
///
/// A parse always starts a save of the `.uffs` index cache, under every
/// [`CacheUse`]: that save is also what drops a compact cache built from
/// the file's earlier contents.
pub(super) fn load_mft_index_from_file(
    mft_path: &std::path::Path,
    drive_letter: uffs_mft::platform::DriveLetter,
    cache_use: CacheUse,
) -> anyhow::Result<MftIndex> {
    let cached = cache_use
        .serves_cached_index()
        .then(|| uffs_mft::cache::load_cached_index(drive_letter, INDEX_TTL_SECONDS))
        .flatten();
    if let Some((cached_index, _header)) = cached {
        tracing::info!(
            drive = %drive_letter,
            records = cached_index.records.len(),
            "📦 Cache hit — loaded .uffs cache"
        );
        return Ok(cached_index);
    }

    tracing::info!(
        drive = %drive_letter,
        path = %mft_path.display(),
        "📖 Parsing MFT file (delegating to uffs-mft)"
    );
    let parsed = parse_mft_file_to_index(mft_path, drive_letter)?;
    spawn_mft_cache_save(&parsed, drive_letter);
    Ok(parsed)
}

/// Load `MftIndex` from a live Windows volume (cache → cold read via IOCP).
///
/// Extracted from `load_drive` for readability; the workspace allows
/// `clippy::single_call_fn` so this remains a one-call helper rather
/// than being inlined.
///
/// [`CacheUse::Renew`] asks the reader for a cache no older than zero
/// seconds. No cache is, so the reader takes the path it takes for an
/// expired one: read the MFT, write the `.uffs` cache, drop the compact
/// cache built from the old one. A read-only volume is the exception:
/// the reader serves its cache at any age, because nothing on such a
/// volume can have changed.
#[cfg(windows)]
pub(super) fn load_mft_index_live(
    drive_letter: uffs_mft::platform::DriveLetter,
    cache_use: CacheUse,
) -> anyhow::Result<MftIndex> {
    use anyhow::Context as _;

    let read_index = async {
        let reader = uffs_mft::MftReader::open(drive_letter)
            .with_context(|| format!("Failed to open drive {drive_letter}:"))?;
        match cache_use {
            CacheUse::Bypass => reader
                .read_all_index()
                .await
                .with_context(|| format!("Failed to read MFT fresh for drive {drive_letter}:")),
            CacheUse::Reuse => reader
                .read_index_cached(INDEX_TTL_SECONDS)
                .await
                .with_context(|| format!("Failed to read MFT for drive {drive_letter}:")),
            CacheUse::Renew => reader
                .read_index_cached(RENEW_TTL_SECONDS)
                .await
                .with_context(|| format!("Failed to read MFT again for drive {drive_letter}:")),
        }
    };

    // Run the async MFT read synchronously.
    //
    // This function is called from multiple contexts:
    //   - Tokio worker threads (CLI `#[tokio::main]`)
    //   - Tokio blocking threads (daemon `JoinSet::spawn_blocking`)
    //   - No runtime at all (standalone tests)
    //
    // A dedicated current-thread runtime is always safe regardless of the
    // calling context.  The ~50µs overhead is negligible against seconds of
    // MFT I/O.  This avoids `block_in_place` (panics on blocking threads)
    // and `handle.block_on` (panics inside a runtime context).
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(read_index)
}

/// Load `MftIndex` fresh from a VSS snapshot device path.
///
/// Always a fresh read — deliberately never consults or populates the
/// drive-letter-keyed `.uffs` index cache (unlike
/// [`load_mft_index_live`]/[`load_mft_index_from_file`]). See
/// [`super::MftSource::is_ephemeral_device`] for why sharing that cache key
/// would be a correctness bug, not just a missed optimization.
#[cfg(windows)]
pub(super) fn load_mft_index_from_device(
    device_path: &str,
    drive_letter: uffs_mft::platform::DriveLetter,
) -> anyhow::Result<MftIndex> {
    use anyhow::Context as _;

    let read_index = async {
        let reader = uffs_mft::MftReader::open_device_path(device_path, drive_letter)
            .with_context(|| format!("Failed to open snapshot device {device_path}"))?;
        reader
            .read_all_index()
            .await
            .with_context(|| format!("Failed to read MFT from snapshot device {device_path}"))
    };

    // See `load_mft_index_live`'s matching comment: a dedicated
    // current-thread runtime is always safe regardless of the calling
    // context (Tokio worker thread, blocking thread, or no runtime).
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(read_index)
}

#[cfg(test)]
mod tests {
    use super::CacheUse;

    /// A first load keeps the meaning `no_cache` always had.
    #[test]
    fn a_first_load_reuses_the_caches_unless_told_not_to() {
        assert_eq!(CacheUse::for_load(false), CacheUse::Reuse);
        assert_eq!(CacheUse::for_load(true), CacheUse::Bypass);
    }

    /// A reload never answers from a cache: that is what makes it one.
    #[test]
    fn a_reload_never_serves_a_cached_index() {
        for no_cache in [false, true] {
            assert!(
                !CacheUse::for_reload(no_cache).serves_cached_index(),
                "a reload with no_cache={no_cache} must read the source"
            );
        }
        assert!(CacheUse::for_load(false).serves_cached_index());
    }

    /// What a reload read reaches the compact cache unless the caller asked
    /// for the caches to be left alone.
    #[test]
    fn a_reload_writes_the_compact_cache_unless_told_not_to() {
        assert!(CacheUse::for_reload(false).writes_compact_cache());
        assert!(!CacheUse::for_reload(true).writes_compact_cache());
        assert!(CacheUse::for_load(false).writes_compact_cache());
        assert!(!CacheUse::for_load(true).writes_compact_cache());
    }
}
