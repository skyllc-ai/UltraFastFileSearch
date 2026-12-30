// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Command dispatch for the `uffs-mft` binary.

use anyhow::Result;

use crate::cli::{Commands, args};

mod clock;
mod extract_mft;
mod load;
mod metafile_info;
mod sysinfo;
mod verify;
#[cfg(windows)]
mod windows;

/// Dispatches parsed CLI commands to their handlers.
#[expect(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "single match arm per CLI subcommand keeps the dispatch table flat and easy to audit; splitting fragments the routing surface"
)]
#[cfg(windows)]
pub(crate) async fn dispatch_command(command: Commands) -> Result<()> {
    match command {
        Commands::Read(args::ReadArgs {
            drive,
            output,
            mode,
            full,
            unique,
            forensic,
        }) => windows::cmd_read(drive, output, &mode, full, unique, forensic).await,
        Commands::Info(args::InfoArgs {
            drive,
            deep,
            no_bitmap,
            unique,
            format,
        }) => windows::cmd_info(drive, deep, no_bitmap, unique, format).await,
        Commands::Drives(args::DrivesArgs { format }) => windows::cmd_drives(format).await,
        Commands::Sysinfo(args::SysinfoArgs { out, json }) => sysinfo::run(out.as_deref(), json),
        Commands::Metafile(args::MetafileArgs {
            drive,
            kind,
            output,
        }) => windows::cmd_metafile(drive, kind, &output).await,
        Commands::Capture(args::CaptureArgs {
            drive,
            out,
            all_drives,
            zip,
            split_gib,
        }) => windows::cmd_capture(drive, &out, all_drives, zip, split_gib).await,
        Commands::MetafileInfo(args::MetafileInfoArgs { input }) => {
            metafile_info::cmd_metafile_info(&input)
        }
        Commands::ExtractMft(args::ExtractMftArgs { input, output }) => {
            extract_mft::cmd_extract_mft(&input, &output)
        }
        Commands::Verify(args::VerifyArgs {
            left,
            right,
            columns,
        }) => verify::cmd_verify(&left, &right, &columns),
        Commands::Bench(args::BenchArgs {
            drive,
            json,
            no_df,
            runs,
            mode,
            full,
        }) => windows::cmd_bench(drive, json, no_df, runs, &mode, full).await,
        Commands::BenchAll(args::BenchAllArgs {
            output,
            no_df,
            runs,
            full,
        }) => windows::cmd_bench_all(output, no_df, runs, full).await,
        Commands::BitmapDiag(args::BitmapDiagArgs { drive, samples }) => {
            windows::cmd_bitmap_diag(drive, samples).await
        }
        Commands::Save(args::SaveArgs {
            drive,
            output,
            compression,
            content,
        }) => {
            let mode = windows::SaveMode::from(&content);
            // Resolve defaults: --upcase defaults to boot drive + "upcase.bin";
            // MFT save requires both --drive and --output.
            let (resolved_drive, resolved_output) = if matches!(mode, windows::SaveMode::UpCase) {
                let drive_letter = drive.unwrap_or_else(uffs_mft::platform::detect_boot_drive);
                let output_path = output.unwrap_or_else(|| std::path::PathBuf::from("upcase.bin"));
                (drive_letter, output_path)
            } else {
                let drive_letter = drive.ok_or_else(|| {
                    anyhow::anyhow!("--drive is required for MFT save (e.g. --drive C)")
                })?;
                let output_path = output.ok_or_else(|| {
                    anyhow::anyhow!("--output is required for MFT save (e.g. --output mft.bin)")
                })?;
                (drive_letter, output_path)
            };
            windows::cmd_save(
                resolved_drive,
                &resolved_output,
                windows::Compression::from(&compression),
                mode,
            )
            .await
        }
        Commands::Load(args::LoadArgs {
            input,
            output,
            inspect,
            drive,
            forensic,
        }) => load::cmd_load(&input, output.as_deref(), inspect, drive, forensic),
        Commands::BenchmarkMft(args::BenchmarkMftArgs { drive }) => {
            windows::cmd_benchmark_mft(drive).await
        }
        Commands::BenchmarkIndex(args::BenchmarkIndexArgs { drive }) => {
            windows::cmd_benchmark_index(drive).await
        }
        Commands::BenchmarkIndexLean(args::BenchmarkIndexLeanArgs {
            drive,
            mode,
            no_bitmap,
            no_placeholders,
            concurrency,
            io_size_kb,
            parallel_parse,
            parse_workers,
        }) => {
            windows::cmd_benchmark_index_lean(drive, &mode, windows::BenchmarkIndexLeanOptions {
                no_bitmap,
                no_placeholders,
                concurrency,
                io_size_kb,
                parallel_parse,
                parse_workers,
            })
            .await
        }
        Commands::BenchmarkTree(args::BenchmarkTreeArgs {
            drive,
            iterations,
            no_cache,
        }) => windows::cmd_benchmark_tree(drive, iterations, no_cache).await,
        Commands::BenchmarkMultiVolume(args::BenchmarkMultiVolumeArgs { drives }) => {
            windows::cmd_benchmark_multi_volume(drives).await
        }
        Commands::UsnInfo(args::UsnInfoArgs { drive }) => windows::cmd_usn_info(drive).await,
        Commands::UsnRead(args::UsnReadArgs {
            drive,
            start_usn,
            limit,
        }) => windows::cmd_usn_read(drive, start_usn, limit).await,
        Commands::IndexSave(args::IndexSaveArgs { drive, output }) => {
            windows::cmd_index_save(drive, &output).await
        }
        Commands::IndexLoad(args::IndexLoadArgs { input }) => windows::cmd_index_load(&input).await,
        Commands::CacheStatus(args::CacheStatusArgs { clean, purge }) => {
            windows::cmd_cache_status(clean, purge).await
        }
        Commands::CacheGet(args::CacheGetArgs { drive, force, ttl }) => {
            windows::cmd_cache_get(drive, force, ttl).await
        }
        Commands::CacheClear(args::CacheClearArgs { drive, all }) => {
            windows::cmd_cache_clear(drive, all).await
        }
        Commands::IndexUpdate(args::IndexUpdateArgs {
            drive,
            force_full,
            ttl,
        }) => windows::cmd_index_update(drive, force_full, ttl).await,
        Commands::IndexAll(args::IndexAllArgs {
            drives,
            no_cache,
            ttl,
        }) => windows::cmd_index_all(drives, no_cache, ttl).await,
    }
}

/// Command dispatcher for non-Windows platforms (limited functionality).
///
/// Only the `load` command works on non-Windows platforms.
#[cfg(not(windows))]
#[expect(
    clippy::unused_async,
    reason = "async for api parity with windows implementation"
)]
#[expect(
    clippy::single_call_fn,
    reason = "logical separation of command dispatch"
)]
pub(crate) async fn dispatch_command(command: Commands) -> Result<()> {
    match command {
        Commands::Load(args::LoadArgs {
            input,
            output,
            inspect,
            drive,
            forensic,
        }) => load::cmd_load(&input, output.as_deref(), inspect, drive, forensic),
        Commands::Sysinfo(args::SysinfoArgs { out, json }) => sysinfo::run(out.as_deref(), json),
        Commands::MetafileInfo(args::MetafileInfoArgs { input }) => {
            metafile_info::cmd_metafile_info(&input)
        }
        Commands::ExtractMft(args::ExtractMftArgs { input, output }) => {
            extract_mft::cmd_extract_mft(&input, &output)
        }
        Commands::Verify(args::VerifyArgs {
            left,
            right,
            columns,
        }) => verify::cmd_verify(&left, &right, &columns),
        Commands::Metafile(..)
        | Commands::Capture(..)
        | Commands::Read(..)
        | Commands::Info(..)
        | Commands::Drives(..)
        | Commands::Bench(..)
        | Commands::BenchAll(..)
        | Commands::BitmapDiag(..)
        | Commands::Save(..)
        | Commands::BenchmarkMft(..)
        | Commands::BenchmarkIndex(..)
        | Commands::BenchmarkIndexLean(..)
        | Commands::BenchmarkTree(..)
        | Commands::BenchmarkMultiVolume(..)
        | Commands::UsnInfo(..)
        | Commands::UsnRead(..)
        | Commands::IndexSave(..)
        | Commands::IndexLoad(..)
        | Commands::CacheStatus(..)
        | Commands::CacheGet(..)
        | Commands::CacheClear(..)
        | Commands::IndexUpdate(..)
        | Commands::IndexAll(..) => {
            anyhow::bail!(
                "This command reads a live NTFS volume and needs Windows.\n\
                 On macOS and Linux, uffs-mft works on saved files: load, metafile-info, \
                 extract-mft, verify and sysinfo."
            );
        }
    }
}
