// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The examples `uffs-mft <subcommand> --help` prints after its options.
//!
//! They are plain strings handed to clap as `after_long_help`, and not part
//! of the subcommands' doc comments: clap joins the lines of a doc-comment
//! paragraph, so a fenced block there came out as one run-on line with the
//! fence markers in it.

/// Shown after `uffs-mft save --help`.
pub(super) const SAVE: &str = "\
Examples:
  uffs-mft save --drive C --output mft_c.mft
  uffs-mft save -d C -o mft_c.mft --no-compress
  uffs-mft save -d C -o mft_c.raw --raw  # Compatible with other MFT tools
  uffs-mft save --upcase                  # Boot drive → upcase.bin
  uffs-mft save --upcase -d D -o D_upcase.bin";

/// Shown after `uffs-mft load --help`.
pub(super) const LOAD: &str = "\
Examples:
  uffs-mft load mft_c.mft --info-only
  uffs-mft load mft_c.mft --output index.parquet
  uffs-mft load mft_c.mft -o index.csv
  uffs-mft load mft_c.mft --build-index  # Debug tree metrics
  uffs-mft load mft_c.raw --drive C -o output.csv  # Raw NTFS format
  uffs-mft load mft_c.iocp -o output.csv  # IOCP capture format";

/// Shown after `uffs-mft benchmark-mft --help`.
pub(super) const BENCHMARK_MFT: &str = "\
Examples:
  uffs-mft benchmark-mft --drive C
  uffs-mft benchmark-mft -d S";

/// Shown after `uffs-mft benchmark-index --help`.
pub(super) const BENCHMARK_INDEX: &str = "\
Examples:
  uffs-mft benchmark-index --drive C
  uffs-mft benchmark-index -d S";

/// Shown after `uffs-mft benchmark-index-lean --help`.
pub(super) const BENCHMARK_INDEX_LEAN: &str = "\
Examples:
  uffs-mft benchmark-index-lean --drive C
  uffs-mft benchmark-index-lean -d S
  uffs-mft benchmark-index-lean -d S --mode pipelined-parallel";

/// Shown after `uffs-mft benchmark-tree --help`.
pub(super) const BENCHMARK_TREE: &str = "\
Examples:
  uffs-mft benchmark-tree --drive C
  uffs-mft benchmark-tree -d C --iterations 5
  uffs-mft benchmark-tree -d C --no-cache";

/// Shown after `uffs-mft benchmark-multi-volume --help`.
pub(super) const BENCHMARK_MULTI_VOLUME: &str = "\
Examples:
  uffs-mft benchmark-multi-volume --drives C,D,S
  uffs-mft benchmark-multi-volume -d C,F";

/// Shown after `uffs-mft usn-info --help`.
pub(super) const USN_INFO: &str = "\
Examples:
  uffs-mft usn-info --drive C";

/// Shown after `uffs-mft usn-read --help`.
pub(super) const USN_READ: &str = "\
Examples:
  uffs-mft usn-read --drive C
  uffs-mft usn-read --drive C --start-usn 12345678
  uffs-mft usn-read --drive C --limit 100";

/// Shown after `uffs-mft index-save --help`.
pub(super) const INDEX_SAVE: &str = "\
Examples:
  uffs-mft index-save --drive C --output c_index.uffs";

/// Shown after `uffs-mft index-load --help`.
pub(super) const INDEX_LOAD: &str = "\
Examples:
  uffs-mft index-load --input c_index.uffs";

/// Shown after `uffs-mft cache-status --help`.
pub(super) const CACHE_STATUS: &str = "\
Examples:
  uffs-mft cache-status
  uffs-mft cache-status --clean
  uffs-mft cache-status --purge";

/// Shown after `uffs-mft cache-get --help`.
pub(super) const CACHE_GET: &str = "\
Examples:
  uffs-mft cache-get --drive C
  uffs-mft cache-get --drive C --force";

/// Shown after `uffs-mft cache-clear --help`.
pub(super) const CACHE_CLEAR: &str = "\
Examples:
  uffs-mft cache-clear --drive C
  uffs-mft cache-clear --all";

/// Shown after `uffs-mft index-update --help`.
pub(super) const INDEX_UPDATE: &str = "\
Examples:
  uffs-mft index-update --drive C
  uffs-mft index-update --drive C --force-full";

/// Shown after `uffs-mft index-all --help`.
pub(super) const INDEX_ALL: &str = "\
Examples:
  uffs-mft index-all
  uffs-mft index-all --drives C,D,E
  uffs-mft index-all --no-cache
  uffs-mft index-all --ttl 300";
