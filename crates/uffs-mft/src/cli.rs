// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! CLI definitions for the `uffs-mft` binary.

use clap::{Parser, Subcommand, ValueEnum};

pub(crate) mod args;

/// Output format for the `info` and `drives` commands.
///
/// `Human` is the default rich view (unchanged behaviour). `Table` is a compact
/// aligned table; `Json` is a machine-readable object for tooling (e.g. the
/// benchmark report embeds `drives --format json`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum OutputFormat {
    /// Rich, human-readable view (the default).
    #[default]
    Human,
    /// Compact aligned table.
    Table,
    /// Machine-readable JSON.
    Json,
}

/// NTFS metafile selectable via `uffs-mft metafile --kind`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum MetafileKind {
    /// `$Boot` — volume boot record + BPB (geometry, volume serial).
    Boot,
    /// `$Bitmap` — volume cluster-allocation bitmap (free space).
    Bitmap,
    /// `$Secure:$SDS` — security-descriptor store (ACLs / owner).
    Secure,
    /// `$AttrDef` — NTFS attribute-type definitions.
    AttrDef,
    /// `$MFTMirr` — backup of the first four `$MFT` records.
    MftMirr,
    /// `$Volume` — the MFT record (volume name / version / flags).
    Volume,
    /// `$BadClus` — the MFT record (bad-cluster run list).
    BadClus,
    /// `$LogFile` — the NTFS metadata transaction log.
    LogFile,
    /// `$UsnJrnl:$J` — the change journal (resolved via `$Extend`).
    UsnJrnl,
}

/// `uffs-mft`: Low-level NTFS MFT reading tool.
#[derive(Parser)]
#[command(name = "uffs-mft")]
#[command(author, version, about, long_about = None)]
pub(crate) struct Cli {
    /// Enable verbose output.
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// The subcommand to execute.
    #[command(subcommand)]
    pub command: Commands,
}

/// Available subcommands for the `uffs-mft` CLI.
///
/// Each subcommand's flags live in a struct of their own (`cli::args`), so
/// clap builds and parses one subcommand per function.
#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Read MFT from a drive and export to Parquet
    Read(args::ReadArgs),

    /// Show MFT information for a drive
    Info(args::InfoArgs),

    /// List all available NTFS drives
    Drives(args::DrivesArgs),

    /// Probe the capture host: OS class (client/server), elevation, VSS
    /// availability, and per-drive media/geometry. Runs before a capture and
    /// records the machine the capture was taken on.
    Sysinfo(args::SysinfoArgs),

    /// Save an NTFS metafile ($Boot, ...) for offline analysis
    Metafile(args::MetafileArgs),

    /// Capture all NTFS metafiles for a drive into a hashed, manifested bundle
    Capture(args::CaptureArgs),

    /// Inspect a captured NTFS metafile offline (header + $Boot geometry, ...)
    MetafileInfo(args::MetafileInfoArgs),

    /// Extract the raw `$MFT` from a captured `.bin` (decompress + strip
    /// header) into a byte-exact `$MFT` other tools (analyzeMFT, MFT2CSV,
    /// ntfstool) can read. Cross-platform.
    ExtractMft(args::ExtractMftArgs),

    /// Compare two MFT CSV exports (from `load`) for parity — e.g. Rust on
    /// Windows vs macOS, or Rust vs a C++ golden. Exits non-zero on mismatch.
    Verify(args::VerifyArgs),

    /// Benchmark MFT reading with detailed phase timing
    Bench(args::BenchArgs),

    /// Benchmark ALL NTFS drives and save results to a file
    BenchAll(args::BenchAllArgs),

    /// Diagnose MFT bitmap to investigate record skipping
    BitmapDiag(args::BitmapDiagArgs),

    /// Save MFT bytes to a file for offline analysis
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft save --drive C --output mft_c.mft
    /// uffs-mft save -d C -o mft_c.mft --no-compress
    /// uffs-mft save -d C -o mft_c.raw --raw  # Compatible with other MFT tools
    /// uffs-mft save --upcase                  # Boot drive → upcase.bin
    /// uffs-mft save --upcase -d D -o D_upcase.bin
    /// ```
    Save(args::SaveArgs),

    /// Load MFT from a saved file and export to parquet/csv
    ///
    /// Supports three formats:
    /// - UFFS-MFT: Standard compressed format with header
    /// - UFFS-IOCP: IOCP capture format (chunks in completion order)
    /// - Raw NTFS: Compatible with other MFT tools (requires --drive)
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft load mft_c.mft --info-only
    /// uffs-mft load mft_c.mft --output index.parquet
    /// uffs-mft load mft_c.mft -o index.csv
    /// uffs-mft load mft_c.mft --build-index  # Debug tree metrics
    /// uffs-mft load mft_c.raw --drive C -o output.csv  # Raw NTFS format
    /// uffs-mft load mft_c.iocp -o output.csv  # IOCP capture format
    /// ```
    Load(args::LoadArgs),

    /// Raw MFT read benchmark (aligned with the reference `--benchmark-mft`
    /// output)
    ///
    /// Measures pure disk I/O throughput by reading the entire MFT with
    /// synchronous 1MB reads. Does NOT parse records or build `DataFrame`s.
    /// Use this to measure raw disk I/O throughput in isolation.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft benchmark-mft --drive C
    /// uffs-mft benchmark-mft -d S
    /// ```
    BenchmarkMft(args::BenchmarkMftArgs),

    /// Full index build benchmark (aligned with the reference
    /// `--benchmark-index` output)
    ///
    /// Measures the complete UFFS indexing pipeline: async I/O + parsing +
    /// `DataFrame` building. This is what users experience when indexing.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft benchmark-index --drive C
    /// uffs-mft benchmark-index -d S
    /// ```
    BenchmarkIndex(args::BenchmarkIndexArgs),

    /// Lean index build benchmark (no `DataFrame` overhead)
    ///
    /// Measures the UFFS indexing pipeline with lean `MftIndex` instead of
    /// Polars `DataFrame`. This should be significantly faster (~2x) because
    /// it avoids `DataFrame` building overhead.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft benchmark-index-lean --drive C
    /// uffs-mft benchmark-index-lean -d S
    /// uffs-mft benchmark-index-lean -d S --mode pipelined-parallel
    /// ```
    BenchmarkIndexLean(args::BenchmarkIndexLeanArgs),

    /// Benchmark tree metrics computation in isolation.
    ///
    /// This command measures ONLY the tree metrics computation phase
    /// (descendants, treesize, `tree_allocated`), which corresponds to
    /// the "preprocessing" phase in `--benchmark-index`.
    ///
    /// Use this for direct apples-to-apples comparison of tree algorithm
    /// performance between Rust and the reference benchmark.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft benchmark-tree --drive C
    /// uffs-mft benchmark-tree -d C --iterations 5
    /// uffs-mft benchmark-tree -d C --no-cache
    /// ```
    BenchmarkTree(args::BenchmarkTreeArgs),

    /// Benchmark multi-volume indexing using single IOCP (M4 optimization).
    ///
    /// Reads MFTs from multiple drives simultaneously using a single I/O
    /// Completion Port. This allows the OS to optimize I/O scheduling across
    /// all drives.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft benchmark-multi-volume --drives C,D,S
    /// uffs-mft benchmark-multi-volume -d C,F
    /// ```
    BenchmarkMultiVolume(args::BenchmarkMultiVolumeArgs),

    /// Query USN Journal information for a drive (M5 optimization).
    ///
    /// Shows the USN Journal ID, first/next USN, and other metadata.
    /// This is useful for checking if incremental updates are possible.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft usn-info --drive C
    /// ```
    UsnInfo(args::UsnInfoArgs),

    /// Read recent USN Journal changes for a drive (M5 optimization).
    ///
    /// Reads changes from the USN Journal since a given USN. If no start USN
    /// is provided, reads from the beginning of the journal.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft usn-read --drive C
    /// uffs-mft usn-read --drive C --start-usn 12345678
    /// uffs-mft usn-read --drive C --limit 100
    /// ```
    UsnRead(args::UsnReadArgs),

    /// Save index to disk for incremental updates (M5 optimization).
    ///
    /// Saves the current MFT index to a binary file along with USN Journal
    /// checkpoint. This allows fast incremental updates later.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft index-save --drive C --output c_index.uffs
    /// ```
    IndexSave(args::IndexSaveArgs),

    /// Load index from disk and show info (M5 optimization).
    ///
    /// Loads a previously saved index and displays its metadata.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft index-load --input c_index.uffs
    /// ```
    IndexLoad(args::IndexLoadArgs),

    /// Show cache status and manage cached indices (M5 optimization).
    ///
    /// Shows the status of cached indices in the system temp directory.
    /// Use --clean to remove expired caches, --purge to remove all.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft cache-status
    /// uffs-mft cache-status --clean
    /// uffs-mft cache-status --purge
    /// ```
    CacheStatus(args::CacheStatusArgs),

    /// Get or refresh a cached index for a drive (M5 optimization).
    ///
    /// Loads the cached index if fresh, otherwise rebuilds and caches it.
    /// Uses the default TTL of 10 minutes.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft cache-get --drive C
    /// uffs-mft cache-get --drive C --force
    /// ```
    CacheGet(args::CacheGetArgs),

    /// Clear cached indices (M5 optimization).
    ///
    /// Removes cached indices to force a fresh re-read on next access.
    /// Use --drive to clear a specific drive, or --all to clear everything.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft cache-clear --drive C
    /// uffs-mft cache-clear --all
    /// ```
    CacheClear(args::CacheClearArgs),

    /// Incremental index update using USN Journal (M5 optimization).
    ///
    /// Loads a cached index and applies USN Journal changes since the last
    /// checkpoint. Much faster than a full MFT scan for typical workloads.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft index-update --drive C
    /// uffs-mft index-update --drive C --force-full
    /// ```
    IndexUpdate(args::IndexUpdateArgs),

    /// Index ALL NTFS drives in parallel (optimized lean index path).
    ///
    /// Reads MFTs from all detected NTFS drives simultaneously using the
    /// optimized `SlidingIocpInline` path with parallel parsing. Returns
    /// lean `MftIndex` structures (no `DataFrame` overhead).
    ///
    /// By default, uses cache: loads fresh indices from cache, rebuilds and
    /// saves stale/missing ones. Use `--no-cache` to force fresh reads.
    ///
    /// # Examples
    ///
    /// ```text
    /// uffs-mft index-all
    /// uffs-mft index-all --drives C,D,E
    /// uffs-mft index-all --no-cache
    /// uffs-mft index-all --ttl 300
    /// ```
    IndexAll(args::IndexAllArgs),
}
