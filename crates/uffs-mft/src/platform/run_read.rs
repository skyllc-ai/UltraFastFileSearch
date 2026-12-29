// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Reading a run list from a volume handle.
//!
//! A run list names where the clusters of a stream lie on the volume.  This
//! module turns one into reads: [`plan_run_reads`] decides, without touching
//! a handle, which bytes go where in the buffer and refuses what a corrupt
//! volume can claim (a negative cluster number, a length that overflows);
//! [`read_runs`] carries the plan out.  [`read_runs_sparse_compact`] is the
//! variant for a stream that is mostly hole.
//!
//! Every read carries its own offset (`read_handle_at`), so the functions
//! work on the Access Broker's overlapped handle and on a synchronous
//! handle alike.

use crate::error::{MftError, Result};

/// Byte length of `run`.
///
/// The run list comes from the volume, so the product is checked: a cluster
/// count that does not fit is a corrupt run, not a reason to wrap around.
fn run_len(run: &crate::ntfs::DataRun, bytes_per_cluster: u64) -> Result<usize> {
    run.cluster_count
        .checked_mul(bytes_per_cluster)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| {
            MftError::InvalidData(format!(
                "data run of {} clusters at VCN {} is larger than this system can address",
                run.cluster_count, run.vcn
            ))
        })
}

/// Byte offset on the volume where the allocated `run` starts.
///
/// A negative cluster number, or one whose byte offset does not fit, names
/// no place on the volume: the run list is corrupt.
fn run_disk_offset(run: &crate::ntfs::DataRun, bytes_per_cluster: u64) -> Result<u64> {
    u64::try_from(run.lcn.raw())
        .ok()
        .and_then(|lcn| lcn.checked_mul(bytes_per_cluster))
        .ok_or_else(|| {
            MftError::InvalidData(format!(
                "data run at VCN {} names cluster {}, which is not on the volume",
                run.vcn,
                run.lcn.raw()
            ))
        })
}

/// One read of a [`RunPlan`]: `len` bytes at `disk_offset` on the volume go
/// to `start..start + len` of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunRead {
    /// Byte offset on the volume; a whole number of clusters.
    disk_offset: u64,
    /// Where the bytes go in the stream buffer.
    start: usize,
    /// How many bytes to read; a whole number of clusters.
    len: usize,
}

/// How to assemble the first `data_len` bytes of a stream from its data
/// runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunPlan {
    /// Size of the buffer the reads go into: `data_len` rounded up to whole
    /// clusters, because a volume handle only serves whole sectors.
    buffer_len: usize,
    /// The reads, in stream order.  Sparse runs are not in the list; their
    /// part of the buffer stays zero.
    reads: Vec<RunRead>,
    /// Length of the stream; the buffer is cut to it after the reads.
    data_len: usize,
}

/// Plan the reads that assemble the first `data_size` bytes of the stream
/// described by `runs`.
///
/// Runs past `data_size` are not read.  A run list that covers less than
/// `data_size` leaves the rest of the stream zero.
///
/// # Errors
///
/// [`MftError::InvalidData`] for a zero cluster size, a stream too large to
/// address, and a run whose length or place on the volume does not fit.
fn plan_run_reads(
    runs: &[crate::ntfs::DataRun],
    bytes_per_cluster: u32,
    data_size: u64,
) -> Result<RunPlan> {
    let bpc = u64::from(bytes_per_cluster);
    if bpc == 0 {
        return Err(MftError::InvalidData(
            "volume reports a zero cluster size".to_owned(),
        ));
    }
    let too_large =
        || MftError::InvalidData(format!("stream of {data_size} bytes is too large to read"));
    let data_len = usize::try_from(data_size).map_err(|_err| too_large())?;
    let buffer_len = data_size
        .div_ceil(bpc)
        .checked_mul(bpc)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(too_large)?;

    let mut reads = Vec::new();
    let mut start: usize = 0;
    for run in runs {
        let remaining = buffer_len.saturating_sub(start);
        if remaining == 0 {
            break;
        }
        // Both are whole clusters, so the shorter one is too.
        let len = run_len(run, bpc)?.min(remaining);
        if !run.is_sparse() {
            reads.push(RunRead {
                disk_offset: run_disk_offset(run, bpc)?,
                start,
                len,
            });
        }
        start = start.saturating_add(len);
    }
    Ok(RunPlan {
        buffer_len,
        reads,
        data_len,
    })
}

/// Assemble the first `data_size` bytes of a stream from its data runs.
///
/// Reads go through `read_handle_at`, which carries the offset with each
/// read: that works on the Access Broker's overlapped handle and on a
/// synchronous handle alike.  Sparse runs stay zeroed.
///
/// # Errors
///
/// [`MftError::InvalidData`] for a run list [`plan_run_reads`] refuses or a
/// stream too large to hold in memory; [`MftError::Io`] if a read fails.
#[cfg(windows)]
pub(super) fn read_runs(
    handle: windows::Win32::Foundation::HANDLE,
    runs: &[crate::ntfs::DataRun],
    bytes_per_cluster: u32,
    data_size: u64,
) -> Result<Vec<u8>> {
    let plan = plan_run_reads(runs, bytes_per_cluster, data_size)?;
    let mut buf = alloc_zeroed(plan.buffer_len)?;
    for read in &plan.reads {
        let window = read
            .start
            .checked_add(read.len)
            .and_then(|end| buf.get_mut(read.start..end))
            .ok_or_else(|| {
                MftError::InvalidData(format!(
                    "run read at {} len {} exceeds buffer {}",
                    read.start, read.len, plan.buffer_len
                ))
            })?;
        super::volume::read_handle_at(handle, read.disk_offset, window)?;
    }
    buf.truncate(plan.data_len);
    Ok(buf)
}

/// Allocate a zeroed buffer, failing cleanly (not aborting) when a sparse
/// stream's span is too large to materialize.
#[cfg(windows)]
fn alloc_zeroed(capacity: usize) -> Result<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(capacity).map_err(|_err| {
        MftError::InvalidData(format!(
            "metafile stream too large to materialize: {capacity} bytes"
        ))
    })?;
    buf.resize(capacity, 0);
    Ok(buf)
}

/// Read only the non-sparse (allocated) runs of a stream, concatenated.
///
/// `$UsnJrnl:$J` is a sparse file whose logical size can reach hundreds of GB
/// while the live journal is a tiny allocated tail (the purged prefix is a hole
/// carrying no data). So this captures just the allocated bytes — each USN
/// record is self-describing, so dropping the leading hole loses no data.
#[cfg(windows)]
pub(super) fn read_runs_sparse_compact(
    handle: windows::Win32::Foundation::HANDLE,
    runs: &[crate::ntfs::DataRun],
    bytes_per_cluster: u32,
) -> Result<Vec<u8>> {
    let bpc = u64::from(bytes_per_cluster);
    let mut capacity: usize = 0;
    for run in runs.iter().filter(|run| !run.is_sparse()) {
        capacity = capacity.checked_add(run_len(run, bpc)?).ok_or_else(|| {
            MftError::InvalidData("metafile stream size exceeds usize::MAX".to_owned())
        })?;
    }
    let mut buf = alloc_zeroed(capacity)?;
    let mut offset: usize = 0;
    for run in runs.iter().filter(|run| !run.is_sparse()) {
        let run_bytes = run_len(run, bpc)?;
        // Cluster-aligned offset + length → sector-aligned raw read.
        let disk_offset = run_disk_offset(run, bpc)?;
        let window = offset
            .checked_add(run_bytes)
            .and_then(|end| buf.get_mut(offset..end))
            .ok_or_else(|| {
                MftError::InvalidData(format!(
                    "metafile run at offset {offset} len {run_bytes} exceeds buffer {capacity}"
                ))
            })?;
        super::volume::read_handle_at(handle, disk_offset, window)?;
        offset = offset.saturating_add(run_bytes);
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::{RunPlan, RunRead, plan_run_reads};
    use crate::error::MftError;
    use crate::ntfs::DataRun;
    use crate::platform::Lcn;

    /// 4 KiB clusters, as on nearly every NTFS volume.
    const BPC: u32 = 4096;

    /// A run of `cluster_count` clusters at cluster `lcn` (`0` = sparse).
    fn run(vcn: i64, cluster_count: u64, lcn: i64) -> DataRun {
        DataRun {
            vcn,
            cluster_count,
            lcn: Lcn::new(lcn),
        }
    }

    /// The message of the `InvalidData` error `plan_run_reads` gives.
    fn refusal(runs: &[DataRun], bytes_per_cluster: u32, data_size: u64) -> String {
        match plan_run_reads(runs, bytes_per_cluster, data_size) {
            Err(MftError::InvalidData(message)) => message,
            other => panic!("expected InvalidData, got {other:?}"),
        }
    }

    /// The first record of `$MFT` on `volume`, as a one-cluster data run
    /// and the record length.
    #[cfg(windows)]
    fn first_mft_record(volume: &crate::platform::VolumeHandle) -> (DataRun, u64) {
        let data = volume.volume_data();
        let lcn = i64::try_from(data.mft_start_lcn).expect("the $MFT start cluster fits i64");
        let clusters = u64::from(data.bytes_per_file_record_segment)
            .div_ceil(u64::from(data.bytes_per_cluster));
        (
            run(0, clusters, lcn),
            u64::from(data.bytes_per_file_record_segment),
        )
    }

    /// Live volume, opened the way the daemon opens it: directly when
    /// elevated, through the Access Broker's overlapped handle otherwise.
    #[test]
    #[ignore = "requires Windows with an openable C: volume (elevated or brokered)"]
    #[cfg(windows)]
    fn read_runs_reads_the_first_mft_record_live() {
        let volume =
            crate::platform::VolumeHandle::open(crate::platform::DriveLetter::C).expect("open C:");
        let (mft, record_len) = first_mft_record(&volume);

        let bytes = volume.read_runs(&[mft], record_len).expect("read_runs");

        assert_eq!(u64::try_from(bytes.len()).ok(), Some(record_len));
        assert_eq!(bytes.get(..4), Some(b"FILE".as_slice()), "an MFT record");
    }

    /// Live volume through a device path: the synchronous handle a VSS
    /// snapshot device is read with.
    #[test]
    #[ignore = "requires Windows and an elevated process (opens \\\\.\\C: directly)"]
    #[cfg(windows)]
    fn read_runs_reads_the_first_mft_record_through_a_device_path_live() {
        let volume = crate::platform::VolumeHandle::open_device_path(
            r"\\.\C:",
            crate::platform::DriveLetter::C,
        )
        .expect("open the C: device");
        let (mft, record_len) = first_mft_record(&volume);

        let bytes = volume.read_runs(&[mft], record_len).expect("read_runs");
        let again = volume
            .read_runs(&[mft], record_len)
            .expect("read_runs again");

        assert_eq!(u64::try_from(bytes.len()).ok(), Some(record_len));
        assert_eq!(bytes.get(..4), Some(b"FILE".as_slice()), "an MFT record");
        assert_eq!(bytes, again, "a second read gives the same bytes");
    }

    #[test]
    fn plan_reads_every_allocated_run_at_its_place() {
        let runs = [run(0, 2, 100), run(2, 1, 50)];

        let plan = plan_run_reads(&runs, BPC, 3 * 4096).expect("plan");

        assert_eq!(plan, RunPlan {
            buffer_len: 3 * 4096,
            reads: vec![
                RunRead {
                    disk_offset: 100 * 4096,
                    start: 0,
                    len: 2 * 4096,
                },
                RunRead {
                    disk_offset: 50 * 4096,
                    start: 2 * 4096,
                    len: 4096,
                },
            ],
            data_len: 3 * 4096,
        });
    }

    #[test]
    fn plan_rounds_the_buffer_up_to_whole_clusters_and_keeps_the_stream_length() {
        let runs = [run(0, 4, 100)];

        let plan = plan_run_reads(&runs, BPC, 4097).expect("plan");

        assert_eq!(plan.data_len, 4097, "the stream is cut to its size");
        assert_eq!(plan.buffer_len, 2 * 4096, "reads are whole clusters");
        assert_eq!(
            plan.reads,
            vec![RunRead {
                disk_offset: 100 * 4096,
                start: 0,
                len: 2 * 4096,
            }],
            "only the clusters that hold the stream are read, not all four"
        );
    }

    #[test]
    fn plan_stops_at_the_stream_size() {
        let runs = [run(0, 1, 100), run(1, 1, 200), run(2, 1, 300)];

        let plan = plan_run_reads(&runs, BPC, 4096).expect("plan");

        assert_eq!(plan.reads.len(), 1, "the runs past the size are not read");
        assert_eq!(plan.buffer_len, 4096);
    }

    #[test]
    fn plan_leaves_a_sparse_run_unread_and_keeps_its_place() {
        let runs = [run(0, 1, 100), run(1, 2, 0), run(3, 1, 300)];

        let plan = plan_run_reads(&runs, BPC, 4 * 4096).expect("plan");

        assert_eq!(
            plan.reads,
            vec![
                RunRead {
                    disk_offset: 100 * 4096,
                    start: 0,
                    len: 4096,
                },
                RunRead {
                    disk_offset: 300 * 4096,
                    start: 3 * 4096,
                    len: 4096,
                },
            ],
            "the run after the hole lands two clusters further on"
        );
    }

    #[test]
    fn plan_for_runs_shorter_than_the_stream_leaves_the_rest_zero() {
        let runs = [run(0, 1, 100)];

        let plan = plan_run_reads(&runs, BPC, 3 * 4096).expect("plan");

        assert_eq!(plan.buffer_len, 3 * 4096);
        assert_eq!(plan.data_len, 3 * 4096);
        assert_eq!(plan.reads.len(), 1);
    }

    #[test]
    fn plan_for_an_empty_stream_reads_nothing() {
        let plan = plan_run_reads(&[run(0, 1, 100)], BPC, 0).expect("plan");

        assert_eq!(plan, RunPlan {
            buffer_len: 0,
            reads: Vec::new(),
            data_len: 0,
        });
    }

    #[test]
    fn plan_refuses_what_a_corrupt_volume_can_claim() {
        assert_eq!(
            refusal(&[run(0, 1, 100)], 0, 4096),
            "volume reports a zero cluster size"
        );
        assert_eq!(
            refusal(&[run(7, 1, -5)], BPC, 4096),
            "data run at VCN 7 names cluster -5, which is not on the volume"
        );
        assert_eq!(
            refusal(&[run(7, 1, i64::MAX)], BPC, 4096),
            format!(
                "data run at VCN 7 names cluster {}, which is not on the volume",
                i64::MAX
            )
        );
        assert_eq!(
            refusal(&[run(7, u64::MAX, 100)], BPC, 4096),
            format!(
                "data run of {} clusters at VCN 7 is larger than this system can address",
                u64::MAX
            )
        );
        assert_eq!(
            refusal(&[run(0, 1, 100)], BPC, u64::MAX),
            format!("stream of {} bytes is too large to read", u64::MAX)
        );
    }
}
