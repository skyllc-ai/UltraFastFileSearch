// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The flags of each `uffs-mft` subcommand, one struct per subcommand.
//!
//! [`super::Commands`] wraps each struct in its variant. Keeping the flags
//! out of the enum keeps clap's generated builder and parser to one
//! subcommand per function: with every flag inline, the single function
//! that built all of them needed more than 512 kB of stack in a debug
//! build.

use std::path::PathBuf;

use clap::Args;

use super::{MetafileKind, OutputFormat};

/// Flags of `uffs-mft read`.
#[derive(Args)]
pub(crate) struct ReadArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Output file path (Parquet format)
    #[arg(short, long)]
    pub(crate) output: PathBuf,

    /// Read mode: auto, parallel, streaming, prefetch
    /// - auto: Select based on drive type (SSD→parallel, HDD→prefetch)
    /// - parallel: Read all chunks then parse in parallel (best for SSD)
    /// - streaming: Sequential reads with immediate parsing (lower memory)
    /// - prefetch: Double-buffered reads for I/O overlap (best for HDD)
    #[arg(short, long, default_value = "auto", verbatim_doc_comment)]
    pub(crate) mode: String,

    /// Merge extension records for complete data (slower).
    /// By default, extension records (~1% of files with many hard
    /// links/ADS) are skipped for ~15-25% faster reads.
    #[arg(long)]
    pub(crate) full: bool,

    /// Output one row per unique FRS instead of expanding hard links.
    /// By default, hard links are expanded to separate rows (matching
    /// Explorer). Use this flag for power users who want to
    /// count unique files, not paths.
    #[arg(long)]
    pub(crate) unique: bool,

    /// Include forensic records (deleted, corrupt, extension records).
    /// Adds `is_deleted`, `is_corrupt`, `is_extension`, `base_frs` columns.
    /// WARNING: May significantly increase output size (10-50% more rows).
    #[arg(long)]
    pub(crate) forensic: bool,
}

/// Flags of `uffs-mft info`.
#[derive(Args)]
pub(crate) struct InfoArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Perform deep scan (reads all MFT records for detailed statistics)
    #[arg(long)]
    pub(crate) deep: bool,

    /// Disable bitmap optimization (read ALL records, not just in-use
    /// ones). Use this to debug if bitmap is causing records to be
    /// skipped incorrectly.
    #[arg(long)]
    pub(crate) no_bitmap: bool,

    /// Output one row per unique FRS instead of expanding hard links.
    /// By default, hard links are expanded to separate rows (matching
    /// Explorer). Use this flag for power users who want to
    /// count unique files, not paths.
    #[arg(long)]
    pub(crate) unique: bool,

    /// Output format: `human` (default), `table`, or `json`.
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub(crate) format: OutputFormat,
}

/// Flags of `uffs-mft drives`.
#[derive(Args)]
pub(crate) struct DrivesArgs {
    /// Output format: `human`/`table` (default table) or `json`.
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub(crate) format: OutputFormat,
}

/// Flags of `uffs-mft sysinfo`.
#[derive(Args)]
pub(crate) struct SysinfoArgs {
    /// Write the report to this file (also printed to stdout).
    #[arg(short, long)]
    pub(crate) out: Option<PathBuf>,

    /// Emit machine-readable JSON instead of the text report (Windows
    /// only).
    #[arg(long)]
    pub(crate) json: bool,
}

/// Flags of `uffs-mft metafile`.
#[derive(Args)]
pub(crate) struct MetafileArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Which metafile to capture
    #[arg(short, long, value_enum)]
    pub(crate) kind: MetafileKind,

    /// Output file path
    #[arg(short, long)]
    pub(crate) output: PathBuf,
}

/// Flags of `uffs-mft capture`.
#[derive(Args)]
pub(crate) struct CaptureArgs {
    /// Drive letter (e.g., C, D, E). Required unless `--all-drives` is set.
    #[arg(short, long)]
    pub(crate) drive: Option<uffs_mft::platform::DriveLetter>,

    /// Output directory (bundle written to `<out>/drive_<x>/`)
    #[arg(short, long)]
    pub(crate) out: PathBuf,

    /// Capture every eligible NTFS volume, each into its own
    /// `<out>/drive_<x>/` subfolder.
    #[arg(long)]
    pub(crate) all_drives: bool,

    /// Also pack each drive bundle into a `<dir>.tar.zst`
    /// (extract with `tar --zstd -xf`).
    #[arg(long)]
    pub(crate) zip: bool,

    /// With `--zip`, split the archive into parts of this many GiB
    /// (`<dir>.tar.zst.NNN`). 0 = no split.
    #[arg(long, default_value_t = 0, value_name = "GIB")]
    pub(crate) split_gib: u64,
}

/// Flags of `uffs-mft metafile-info`.
#[derive(Args)]
pub(crate) struct MetafileInfoArgs {
    /// Path to a captured metafile (from `metafile` or `capture`)
    #[arg(short, long)]
    pub(crate) input: PathBuf,
}

/// Flags of `uffs-mft extract-mft`.
#[derive(Args)]
pub(crate) struct ExtractMftArgs {
    /// Captured `.bin` (e.g. `C_mft.bin` from `capture`).
    #[arg(short, long)]
    pub(crate) input: PathBuf,

    /// Output path for the raw `$MFT`.
    #[arg(short, long)]
    pub(crate) output: PathBuf,
}

/// Flags of `uffs-mft verify`.
#[derive(Args)]
pub(crate) struct VerifyArgs {
    /// First CSV export.
    #[arg(short, long)]
    pub(crate) left: PathBuf,

    /// Second CSV export.
    #[arg(short, long)]
    pub(crate) right: PathBuf,

    /// Columns to compare (matched by header name; default: all columns of
    /// `--left`). Comma-separated, e.g. `frs,parent_frs,name,size`.
    #[arg(long, value_delimiter = ',')]
    pub(crate) columns: Vec<String>,
}

/// Flags of `uffs-mft bench`.
#[derive(Args)]
pub(crate) struct BenchArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Output results as JSON (for scripting)
    #[arg(long)]
    pub(crate) json: bool,

    /// Skip `DataFrame` building (measure I/O + parse only)
    #[arg(long)]
    pub(crate) no_df: bool,

    /// Number of runs for averaging (default: 1)
    #[arg(long, default_value = "1")]
    pub(crate) runs: u32,

    /// Read mode: auto, parallel, streaming, prefetch
    #[arg(short, long, default_value = "auto")]
    pub(crate) mode: String,

    /// Merge extension records for complete data (slower).
    /// By default, extension records (~1% of files) are skipped for faster
    /// reads.
    #[arg(long)]
    pub(crate) full: bool,
}

/// Flags of `uffs-mft bench-all`.
#[derive(Args)]
pub(crate) struct BenchAllArgs {
    /// Output file path (JSON format, default:
    /// `uffs_benchmark_YYYYMMDD_HHMMSS.json`)
    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,

    /// Skip `DataFrame` building (measure I/O + parse only)
    #[arg(long)]
    pub(crate) no_df: bool,

    /// Number of runs per drive for averaging (default: 1)
    #[arg(long, default_value = "1")]
    pub(crate) runs: u32,

    /// Merge extension records for complete data (slower).
    /// By default, extension records (~1% of files) are skipped for faster
    /// reads.
    #[arg(long)]
    pub(crate) full: bool,
}

/// Flags of `uffs-mft bitmap-diag`.
#[derive(Args)]
pub(crate) struct BitmapDiagArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Show sample of individual record states
    #[arg(long)]
    pub(crate) samples: bool,
}

/// Flags of `uffs-mft save`.
#[derive(Args)]
pub(crate) struct SaveArgs {
    /// Drive letter to read MFT from (e.g., C, D, E).
    /// Required for MFT save; defaults to boot drive for --upcase.
    #[arg(short, long, value_name = "LETTER")]
    pub(crate) drive: Option<uffs_mft::platform::DriveLetter>,

    /// Output file path.
    /// Required for MFT save; defaults to `upcase.bin` for --upcase.
    #[arg(short, long, value_name = "FILE")]
    pub(crate) output: Option<PathBuf>,

    /// Whether and how hard the saved file is compressed.
    #[command(flatten)]
    pub(crate) compression: CompressionArgs,

    /// What is saved, and in which container.
    #[command(flatten)]
    pub(crate) content: SaveContentArgs,
}

/// The compression flags of `uffs-mft save`.
#[derive(Args)]
pub(crate) struct CompressionArgs {
    /// Disable compression (default: compressed with zstd)
    #[arg(long)]
    pub(crate) no_compress: bool,

    /// Compression level (1-22, default 3)
    #[arg(long, default_value = "3")]
    pub(crate) compression_level: i32,
}

/// The flags of `uffs-mft save` that choose what is written: the MFT in the
/// UFFS container (none of them), `--raw`, `--iocp` or `--upcase`.
#[derive(Args)]
pub(crate) struct SaveContentArgs {
    /// Raw compatibility mode: output raw MFT bytes without header.
    /// This format is compatible with other MFT tools like analyzeMFT,
    /// MFT2CSV. Note: --raw implies --no-compress.
    #[arg(long)]
    pub(crate) raw: bool,

    /// IOCP capture mode: save chunks in IOCP completion order.
    /// This captures the non-deterministic order in which Windows IOCP
    /// delivers completed reads, enabling realistic testing of parsers
    /// on non-Windows systems. Uses UFFS-IOCP format.
    #[arg(long)]
    pub(crate) iocp: bool,

    /// IOCP concurrency level (number of reads in flight).
    /// Only used with --iocp. Default: 8.
    #[arg(long, default_value = "8")]
    pub(crate) iocp_concurrency: usize,

    /// Save the 128 KB `$UpCase` table instead of the full MFT.
    ///
    /// Reads FRS 10 from the MFT on the live volume, parses its
    /// DATA attribute data runs, reads the referenced clusters,
    /// and saves the raw `[u16; 65_536]` table to the output file.
    #[arg(long)]
    pub(crate) upcase: bool,
}

/// Flags of `uffs-mft load`.
#[derive(Args)]
pub(crate) struct LoadArgs {
    /// Input raw MFT file path (created with 'save' command or other tools)
    #[arg(value_name = "FILE")]
    pub(crate) input: PathBuf,

    /// Output file path (.parquet or .csv based on extension)
    #[arg(short, long, value_name = "FILE")]
    pub(crate) output: Option<PathBuf>,

    /// What to show about the file instead of exporting it.
    #[command(flatten)]
    pub(crate) inspect: LoadInspectArgs,

    /// Volume letter for path resolution (e.g., C, D, E).
    /// Required for raw NTFS files that don't have this info in header.
    /// For UFFS-MFT format files, this overrides the stored volume letter.
    #[arg(short, long, value_name = "LETTER")]
    pub(crate) drive: Option<uffs_mft::platform::DriveLetter>,

    /// Include forensic records (deleted, corrupt, extension records).
    /// Adds `is_deleted`, `is_corrupt`, `is_extension`, `base_frs` columns.
    /// WARNING: May significantly increase output size (10-50% more rows).
    #[arg(long)]
    pub(crate) forensic: bool,
}

/// The flags of `uffs-mft load` that show something about the file; with
/// none of them set, `load` exports and needs `--output`.
#[derive(Args, Clone, Copy)]
pub(crate) struct LoadInspectArgs {
    /// Show info about the raw MFT file only (don't export)
    #[arg(long)]
    pub(crate) info_only: bool,

    /// Build `MftIndex` and show tree metrics (for debugging)
    #[arg(long)]
    pub(crate) build_index: bool,

    /// Debug tree metrics computation (detailed hardlink handling output)
    #[arg(long)]
    pub(crate) debug_tree: bool,
}

/// Flags of `uffs-mft benchmark-mft`.
#[derive(Args)]
pub(crate) struct BenchmarkMftArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,
}

/// Flags of `uffs-mft benchmark-index`.
#[derive(Args)]
pub(crate) struct BenchmarkIndexArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,
}

/// Flags of `uffs-mft benchmark-index-lean`.
#[derive(Args)]
pub(crate) struct BenchmarkIndexLeanArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Read mode: auto, parallel, streaming, prefetch, pipelined,
    /// pipelined-parallel
    /// - auto: Select based on drive type (SSD→parallel,
    ///   HDD→pipelined-parallel)
    /// - parallel: Read all chunks then parse in parallel (best for SSD)
    /// - streaming: Sequential reads with immediate parsing (lower memory)
    /// - prefetch: Double-buffered reads for I/O overlap
    /// - pipelined: I/O+CPU overlap with single-threaded parsing
    /// - pipelined-parallel: I/O+CPU overlap with multi-core parsing (best for
    ///   HDD)
    #[arg(short, long, default_value = "auto", verbatim_doc_comment)]
    pub(crate) mode: String,

    /// Disable MFT bitmap optimization (read entire MFT sequentially).
    /// Sequential reads may be faster than seeking to skip unused records
    /// on HDD.
    #[arg(long)]
    pub(crate) no_bitmap: bool,

    /// Disable placeholder creation for missing parent directories.
    /// Without placeholders, paths are resolved lazily. Disabling saves
    /// ~15% of CPU time.
    #[arg(long)]
    pub(crate) no_placeholders: bool,

    /// Number of concurrent I/O operations (reads in flight).
    /// Default: auto (2 for HDD, 8 for SSD, 32 for `NVMe`).
    /// Use this to experiment with I/O parallelism.
    #[arg(long)]
    pub(crate) concurrency: Option<usize>,

    /// I/O chunk size in KB (e.g., 1024 = 1MB, 2048 = 2MB, 4096 = 4MB).
    /// Default: auto (1MB for HDD, 2MB for SSD, 4MB for `NVMe`).
    /// Larger chunks reduce syscall overhead but increase latency per
    /// completion.
    #[arg(long)]
    pub(crate) io_size_kb: Option<usize>,

    /// Enable parallel parsing (M3 optimization).
    /// Uses worker threads to parse MFT records in parallel with I/O.
    /// Beneficial for `NVMe` drives where I/O is faster than parsing.
    /// Default: auto (enabled for `NVMe`, disabled for HDD/SSD).
    #[arg(long)]
    pub(crate) parallel_parse: bool,

    /// Number of parsing worker threads (only used with --parallel-parse).
    /// Default: number of CPU cores.
    #[arg(long)]
    pub(crate) parse_workers: Option<usize>,
}

/// Flags of `uffs-mft benchmark-tree`.
#[derive(Args)]
pub(crate) struct BenchmarkTreeArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Number of iterations to run (for averaging).
    /// Default: 3
    #[arg(short, long, default_value = "3")]
    pub(crate) iterations: usize,

    /// Skip cache and build fresh index from disk.
    /// By default, uses cached index if available.
    #[arg(long)]
    pub(crate) no_cache: bool,
}

/// Flags of `uffs-mft benchmark-multi-volume`.
#[derive(Args)]
pub(crate) struct BenchmarkMultiVolumeArgs {
    /// Comma-separated list of drive letters (e.g., C,D,S)
    #[arg(short, long, value_delimiter = ',')]
    pub(crate) drives: Vec<uffs_mft::platform::DriveLetter>,
}

/// Flags of `uffs-mft usn-info`.
#[derive(Args)]
pub(crate) struct UsnInfoArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,
}

/// Flags of `uffs-mft usn-read`.
#[derive(Args)]
pub(crate) struct UsnReadArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Starting USN (default: read from journal start)
    #[arg(long)]
    pub(crate) start_usn: Option<i64>,

    /// Maximum number of records to display (default: 50)
    #[arg(long, default_value = "50")]
    pub(crate) limit: usize,
}

/// Flags of `uffs-mft index-save`.
#[derive(Args)]
pub(crate) struct IndexSaveArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Output file path
    #[arg(short, long)]
    pub(crate) output: PathBuf,
}

/// Flags of `uffs-mft index-load`.
#[derive(Args)]
pub(crate) struct IndexLoadArgs {
    /// Input file path
    #[arg(short, long)]
    pub(crate) input: PathBuf,
}

/// Flags of `uffs-mft cache-status`.
#[derive(Args)]
pub(crate) struct CacheStatusArgs {
    /// Remove expired cache files
    #[arg(long)]
    pub(crate) clean: bool,

    /// Remove ALL cache files
    #[arg(long)]
    pub(crate) purge: bool,
}

/// Flags of `uffs-mft cache-get`.
#[derive(Args)]
pub(crate) struct CacheGetArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Force rebuild even if cache is fresh
    #[arg(long)]
    pub(crate) force: bool,

    /// Custom TTL in seconds (default: 600 = 10 minutes)
    #[arg(long)]
    pub(crate) ttl: Option<u64>,
}

/// Flags of `uffs-mft cache-clear`.
#[derive(Args)]
pub(crate) struct CacheClearArgs {
    /// Drive letter to clear (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: Option<uffs_mft::platform::DriveLetter>,

    /// Clear ALL cached indices
    #[arg(long)]
    pub(crate) all: bool,
}

/// Flags of `uffs-mft index-update`.
#[derive(Args)]
pub(crate) struct IndexUpdateArgs {
    /// Drive letter (e.g., C, D, E)
    #[arg(short, long)]
    pub(crate) drive: uffs_mft::platform::DriveLetter,

    /// Force full MFT scan instead of incremental update
    #[arg(long)]
    pub(crate) force_full: bool,

    /// Custom TTL in seconds (default: 600 = 10 minutes)
    #[arg(long)]
    pub(crate) ttl: Option<u64>,
}

/// Flags of `uffs-mft index-all`.
#[derive(Args)]
pub(crate) struct IndexAllArgs {
    /// Comma-separated list of drive letters (default: all NTFS drives)
    #[arg(short, long, value_delimiter = ',')]
    pub(crate) drives: Option<Vec<uffs_mft::platform::DriveLetter>>,

    /// Skip cache (always read fresh from disk, still saves to cache)
    #[arg(long)]
    pub(crate) no_cache: bool,

    /// Cache TTL in seconds (default: 600 = 10 minutes)
    #[arg(long, default_value = "600")]
    pub(crate) ttl: u64,
}
