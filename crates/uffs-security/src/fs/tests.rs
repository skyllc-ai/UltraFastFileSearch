// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for secure filesystem operations (split out of `fs.rs` to
//! keep that file under the 800-line policy ceiling; re-attached via
//! `#[path = "fs/tests.rs"] mod tests;`).

use super::*;

#[cfg(unix)]
#[test]
fn create_new_secure_file_is_0600() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret.bin");
    let file = create_new_secure_file(&path).unwrap();
    let mode = file.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "file must be born 0600, got {mode:o}");
}

#[test]
fn create_new_secure_file_is_open_for_reading_and_writing() {
    use std::io::{Read as _, Seek as _, Write as _};
    let dir = tempfile::tempdir().unwrap();
    let mut file = create_new_secure_file(&dir.path().join("secret.bin")).unwrap();
    file.write_all(b"written").unwrap();
    file.rewind().unwrap();
    let mut back = [0_u8; 7];
    file.read_exact(&mut back).unwrap();
    assert_eq!(&back, b"written", "the handle that wrote the file reads it");
}

#[test]
fn create_new_secure_file_rejects_existing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("exists.bin");
    std::fs::write(&path, b"pre-existing").unwrap();
    let err = create_new_secure_file(&path).expect_err("must refuse existing path");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
}

#[cfg(unix)]
#[test]
fn create_new_secure_file_rejects_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.bin");
    std::fs::write(&target, b"sentinel").unwrap();
    let link = dir.path().join("link.bin");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    // create_new must refuse to follow/replace the symlink.
    let err = create_new_secure_file(&link).expect_err("must refuse symlink");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    // The symlink's target content is untouched.
    assert_eq!(std::fs::read(&target).unwrap(), b"sentinel");
}

#[cfg(unix)]
#[test]
fn write_secret_file_is_0600_with_content() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key.bin");
    write_secret_file(&path, b"deadbeef").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(std::fs::read(&path).unwrap(), b"deadbeef");
}

#[cfg(unix)]
#[test]
fn create_secure_dir_births_0700() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("a").join("b").join("c");
    create_secure_dir(&nested).unwrap();
    // Each component WE created is born 0700.
    for comp in [dir.path().join("a"), dir.path().join("a").join("b"), nested] {
        let mode = std::fs::metadata(&comp).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{} mode {mode:o} != 0700", comp.display());
    }
}

#[test]
fn create_secure_dir_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("x").join("y");
    create_secure_dir(&target).unwrap();
    assert!(target.is_dir(), "the directory and its parents are created");
    // Second call on an existing dir must still succeed.
    create_secure_dir(&target).unwrap();
    assert!(target.is_dir());
}

#[test]
fn write_secret_file_stores_exactly_the_given_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key.bin");
    write_secret_file(&path, b"deadbeef").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"deadbeef");
}

#[test]
fn write_secret_file_refuses_to_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key.bin");
    std::fs::write(&path, b"first").unwrap();
    let err = write_secret_file(&path, b"second").expect_err("must refuse existing path");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&path).unwrap(), b"first", "content untouched");
}

#[cfg(unix)]
#[test]
fn set_file_permissions_owner_only_narrows_to_0600() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wide.bin");
    std::fs::write(&path, b"data").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    set_file_permissions_owner_only(&path).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "got {mode:o}");
}

#[cfg(unix)]
#[test]
fn set_file_permissions_owner_only_reports_a_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("absent.bin");
    let err = set_file_permissions_owner_only(&path).expect_err("nothing to chmod");
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(!path.exists(), "the call must not create the file");
}

#[cfg(unix)]
#[test]
fn atomic_write_sets_0600() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.bin");
    atomic_write(&path, b"payload").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o600,
        "atomic_write final file must be 0600, got {mode:o}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"payload");
}

#[test]
fn atomic_write_overwrites_existing_target() {
    // The TARGET may pre-exist (rename replaces it); only the randomised
    // TEMP uses create_new. Confirms we didn't break replace semantics.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.bin");
    atomic_write(&path, b"first").unwrap();
    atomic_write(&path, b"second").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"second");
}

#[test]
fn atomic_write_concurrent_no_collision() {
    // `tempdir` outlives the threads because we join all of them before
    // it drops at end-of-scope — so each thread can take an owned
    // `PathBuf` clone without needing `Arc`.
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path().join("shared.bin");

    let handles: Vec<_> = (0_u8..8)
        .map(|writer_id| {
            let thread_target = target.clone();
            std::thread::spawn(move || {
                let payload = vec![writer_id; 256];
                atomic_write(&thread_target, &payload).unwrap();
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }

    // Final content must be exactly one writer's payload (256 equal bytes),
    // never an interleaving of two writers (randomised temps must not
    // collide).
    let final_bytes = std::fs::read(&target).unwrap();
    assert_eq!(final_bytes.len(), 256);
    let first = final_bytes.first().copied().unwrap();
    assert!(
        final_bytes.iter().all(|&byte| byte == first),
        "final file must be one writer's payload, not interleaved"
    );

    // No leftover temp files in the dir.
    let leftover = std::fs::read_dir(tempdir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".uffs.tmp"))
        .count();
    assert_eq!(leftover, 0, "no temp files should remain");
}

#[test]
fn secure_remove_zeroes_then_unlinks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("victim.bin");
    std::fs::write(&path, vec![0xFF_u8; 4096]).unwrap();
    secure_remove(&path).unwrap();
    assert!(!path.exists(), "file must be unlinked after secure_remove");
}

/// A sink that records the size of every `write` call and keeps the bytes,
/// so the chunking of [`write_zeros`] is observable.
#[derive(Default)]
struct RecordingSink {
    /// Length of each `write` call, in call order.
    chunks: Vec<usize>,
    /// Everything written, concatenated.
    bytes: Vec<u8>,
}

impl io::Write for RecordingSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.chunks.push(buf.len());
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn write_zeros_writes_full_chunks_then_the_remainder() {
    let mut sink = RecordingSink::default();
    let len = 3 * ZERO_BUF_SIZE + 5;
    write_zeros(&mut sink, u64::try_from(len).unwrap()).unwrap();

    assert_eq!(ZERO_BUF_SIZE, 65_536, "the wipe buffer is 64 KiB");
    assert_eq!(
        sink.chunks,
        [ZERO_BUF_SIZE, ZERO_BUF_SIZE, ZERO_BUF_SIZE, 5],
        "64 KiB writes, then the tail"
    );
    assert_eq!(sink.bytes.len(), len);
    assert!(sink.bytes.iter().all(|&byte| byte == 0), "only zeros");
}

#[test]
fn write_zeros_of_nothing_writes_nothing() {
    let mut sink = RecordingSink::default();
    write_zeros(&mut sink, 0).unwrap();
    assert!(sink.chunks.is_empty(), "no write call for an empty wipe");
}

#[test]
fn write_zeros_stops_at_the_first_sink_error() {
    /// A sink that accepts nothing.
    struct FullDisk;
    impl io::Write for FullDisk {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::StorageFull))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let err = write_zeros(&mut FullDisk, 10).expect_err("the sink error must surface");
    assert_eq!(err.kind(), io::ErrorKind::StorageFull);
}

#[test]
fn secure_remove_overwrites_every_byte_before_unlinking() {
    // A second hard link keeps the file's data blocks reachable after
    // `secure_remove` unlinks its own name, so the overwrite is observable:
    // same length, every byte zero.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("victim.bin");
    let witness = dir.path().join("witness.bin");
    let len = 2 * ZERO_BUF_SIZE + 1234;
    std::fs::write(&path, vec![0xA5_u8; len]).unwrap();
    std::fs::hard_link(&path, &witness).unwrap();

    secure_remove(&path).unwrap();

    assert!(!path.exists(), "the removed name is gone");
    let remains = std::fs::read(&witness).unwrap();
    assert_eq!(
        remains.len(),
        len,
        "the wipe covers the whole file, no more"
    );
    assert!(
        remains.iter().all(|&byte| byte == 0),
        "every byte must be overwritten with zero before the unlink"
    );
}

#[test]
fn secure_remove_of_an_empty_file_unlinks_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.bin");
    std::fs::write(&path, b"").unwrap();
    secure_remove(&path).unwrap();
    assert!(!path.exists());
}

#[test]
fn secure_remove_reports_a_path_it_cannot_open() {
    // A directory cannot be opened for writing. That is not "absent": the
    // error must surface rather than be reported as a successful wipe.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("a-directory");
    std::fs::create_dir(&target).unwrap();

    let err = secure_remove(&target).expect_err("a directory is not wipeable");
    assert_ne!(err.kind(), io::ErrorKind::NotFound);
    assert!(target.is_dir(), "the directory is left alone");
}

#[test]
fn secure_remove_absent_is_ok() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("does-not-exist.bin");
    // Removing a missing path is a no-op success.
    secure_remove(&path).unwrap();
}

#[test]
fn paths_identical_true_for_hardlink() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("orig.bin");
    std::fs::write(&original, b"data").unwrap();
    let hardlink = dir.path().join("hard.bin");
    std::fs::hard_link(&original, &hardlink).unwrap();
    assert!(
        paths_identical(&original, &hardlink).unwrap(),
        "hardlink names the same file"
    );
}

#[cfg(unix)]
#[test]
fn paths_identical_true_for_symlink_target() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.bin");
    std::fs::write(&target, b"data").unwrap();
    let link = dir.path().join("link.bin");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    // paths_identical follows symlinks → same file.
    assert!(paths_identical(&target, &link).unwrap());
}

#[test]
fn paths_identical_false_for_different_files() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("a.bin");
    let second = dir.path().join("b.bin");
    std::fs::write(&first, b"a").unwrap();
    std::fs::write(&second, b"b").unwrap();
    assert!(
        !paths_identical(&first, &second).unwrap(),
        "distinct files must not be identical"
    );
}

#[test]
fn paths_identical_true_for_two_spellings_of_one_path() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let file = sub.join("data.bin");
    std::fs::write(&file, b"data").unwrap();
    let detour = sub.join("..").join("sub").join("data.bin");

    assert!(paths_identical(&file, &file).unwrap(), "a path is itself");
    assert!(
        paths_identical(&file, &detour).unwrap(),
        "`sub/../sub/data.bin` names the same file"
    );
}

#[test]
fn paths_identical_compares_directories_too() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("one");
    let second = dir.path().join("two");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();

    assert!(paths_identical(&first, &first.join(".")).unwrap());
    assert!(!paths_identical(&first, &second).unwrap());
}

#[test]
fn paths_identical_reports_a_missing_path() {
    let dir = tempfile::tempdir().unwrap();
    let present = dir.path().join("present.bin");
    std::fs::write(&present, b"data").unwrap();
    let absent = dir.path().join("absent.bin");

    let first_missing = paths_identical(&absent, &present).expect_err("first path missing");
    assert_eq!(first_missing.kind(), io::ErrorKind::NotFound);
    let second_missing = paths_identical(&present, &absent).expect_err("second path missing");
    assert_eq!(second_missing.kind(), io::ErrorKind::NotFound);
}

#[test]
fn create_new_file_exclusive_rejects_existing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("exists.bin");
    std::fs::write(&path, b"pre-existing").unwrap();
    let err = create_new_file_exclusive(&path).expect_err("must refuse existing path");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
}

#[cfg(unix)]
#[test]
fn create_new_file_exclusive_rejects_symlink() {
    // The TOCTOU/symlink hardening must survive even without the owner-only
    // ACL: `create_new` still refuses to follow a pre-planted symlink.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.bin");
    std::fs::write(&target, b"sentinel").unwrap();
    let link = dir.path().join("link.bin");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let err = create_new_file_exclusive(&link).expect_err("must refuse symlink");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&target).unwrap(), b"sentinel");
}

#[test]
fn create_new_file_exclusive_writes_content() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.csv");
    let mut file = create_new_file_exclusive(&path).unwrap();
    file.write_all(b"a,b,c\n").unwrap();
    drop(file);
    assert_eq!(std::fs::read(&path).unwrap(), b"a,b,c\n");
}

/// Regression guard for the v0.5.111 performance regression: the secure-fs
/// module must never shell out to a subprocess (the old owner-only ACL path
/// invoked `icacls.exe`) to set permissions. That put a ~tens-of-ms process
/// spawn on every result write, because `create_new_secure_file` runs per
/// `--out` query. Permissions are now applied via native Win32 ACL APIs; this
/// test fails loudly if a `process::Command` spawn creeps back into `fs.rs`.
/// We match the spawn API (not the word "icacls", which appears in the
/// explanatory comments) so the guard tracks behaviour, not prose.
#[test]
fn fs_module_spawns_no_subprocess() {
    for (name, source) in [
        ("fs.rs", include_str!("../fs.rs")),
        ("fs/unix.rs", include_str!("unix.rs")),
        ("fs/win.rs", include_str!("win.rs")),
    ] {
        assert!(
            !source.contains("Command::new") && !source.contains("process::Command"),
            "{name} must not spawn a subprocess (perf regression guard, WI-8.1 / v0.5.111)"
        );
    }
}

#[cfg(unix)]
#[test]
fn secure_remove_follows_symlink_to_target_then_unlinks_link() {
    // Documents the chosen semantics: `secure_remove` opens the path for
    // write (following a symlink to its target, the OS default), zeroes
    // the TARGET's bytes via the fd, then unlinks the LINK. We assert the
    // observable end state: the link is gone. (The pre-stat removal in
    // WI-1.1 means size + overwrite now go through one fd, eliminating the
    // metadata→open re-resolution.)
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.bin");
    std::fs::write(&target, vec![0xAB_u8; 1024]).unwrap();
    let link = dir.path().join("link.bin");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    secure_remove(&link).unwrap();
    assert!(!link.exists(), "the symlink itself must be removed");
}
