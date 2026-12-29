// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Windows named-pipe security helpers (`pipe/win.rs`, which
//! attaches this file via `#[path = "tests.rs"] mod tests;`).

use super::*;

#[test]
fn pipe_name_is_stable_across_calls() {
    let first = PipeName::for_current_user().expect("SID resolvable in tests");
    let second = PipeName::for_current_user().expect("SID resolvable in tests");
    assert_eq!(
        first, second,
        "pipe name must be deterministic for a given user"
    );
}

#[test]
fn pipe_name_has_expected_shape() {
    let name = PipeName::for_current_user().expect("SID resolvable in tests");
    let raw = name.as_str();
    assert!(
        raw.starts_with(r"\\.\pipe\uffs-"),
        "unexpected prefix: {raw}"
    );
    assert_eq!(
        raw.len(),
        r"\\.\pipe\uffs-".len() + 16,
        "expected 16 hex chars of FNV-1a: {raw}"
    );
}

#[test]
fn parse_accepts_valid_path() {
    let pn = PipeName::parse(r"\\.\pipe\uffs-test").expect("valid path");
    assert_eq!(pn.as_str(), r"\\.\pipe\uffs-test");
    assert_eq!(format!("{pn}"), r"\\.\pipe\uffs-test");
}

#[test]
fn parse_rejects_missing_prefix() {
    let raw = "uffs-no-prefix";
    match PipeName::parse(raw) {
        Err(PipeNameError::BadPrefix { raw: returned }) => {
            assert_eq!(returned, raw, "BadPrefix must echo the rejected input");
        }
        other => panic!("expected BadPrefix, got {other:?}"),
    }
}

#[test]
fn parse_rejects_empty_name_after_prefix() {
    match PipeName::parse(PipeName::PREFIX) {
        Err(PipeNameError::Empty) => {}
        other => panic!("expected Empty, got {other:?}"),
    }
}

#[test]
fn parse_rejects_overlong_path() {
    // Build prefix + 257 ASCII chars → total 266 chars, well over the
    // 256-char Win32 named-pipe path limit.
    let mut raw = String::from(PipeName::PREFIX);
    raw.extend(core::iter::repeat_n('x', PipeName::MAX_TOTAL_LEN));
    match PipeName::parse(raw) {
        Err(PipeNameError::TooLong { len }) => {
            assert!(
                len > PipeName::MAX_TOTAL_LEN,
                "TooLong must report the actual length: got {len}"
            );
        }
        other => panic!("expected TooLong, got {other:?}"),
    }
}

#[test]
fn for_current_user_round_trips_through_parse() {
    // Anything `for_current_user` produces must, by contract, also be
    // accepted by `parse` — they're two doors on the same invariant.
    let name = PipeName::for_current_user().expect("SID resolvable in tests");
    let reparsed = PipeName::parse(name.as_str()).expect("self-round-trip");
    assert_eq!(reparsed, name);
}

#[test]
fn user_sid_string_parses() {
    let sid = current_user_sid_string().expect("SID resolvable in tests");
    assert!(
        sid.starts_with("S-"),
        "SDDL-form SIDs start with 'S-': got {sid}"
    );
}

#[test]
fn fnv1a_known_vector() {
    // FNV-1a-64 of "foobar" per the reference implementation.
    //
    // Source: http://www.isthe.com/chongo/src/fnv/test_fnv.c (vector
    // entry for `"foobar"`, 64-bit).  Cross-checked with a pure-Python
    // implementation using the same OFFSET / PRIME constants above:
    //
    //     OFFSET = 0xCBF29CE484222325
    //     PRIME  = 0x100000001B3
    //     fnv1a("foobar") == 0x85944171F73967E8
    //
    // The previous hardcoded `0x8584_8993_3606_5430` was stale: this
    // test is inside a `#![cfg(windows)]` module, `pr-fast.yml`'s
    // `Tests` job runs on `ubuntu-22.04`, and `Windows compile check`
    // is compile-only — so the assertion had NEVER executed in CI
    // before `preview-artifacts.yml`'s `smoke-windows` job (first
    // ran 2026-04-24, PR #52 run 24873800282).  See tracking issue
    // #53 and `docs/architecture/dev-flow-implementation-plan.md`
    // §10.5 bug #5 for the full diagnostic.
    assert_eq!(fnv1a_64(b"foobar"), 0x8594_4171_F739_67E8);
}

#[test]
fn fnv1a_of_nothing_is_the_offset_basis() {
    assert_eq!(fnv1a_64(b""), 0xCBF2_9CE4_8422_2325);
}

#[test]
fn fnv1a_depends_on_byte_order() {
    assert_eq!(fnv1a_64(b"a"), 0xAF63_DC4C_8601_EC8C);
    assert_ne!(fnv1a_64(b"ab"), fnv1a_64(b"ba"));
}

#[test]
fn pipe_name_is_the_fnv1a_hash_of_the_user_sid() {
    let sid = current_user_sid_string().expect("SID resolvable in tests");
    let name = PipeName::for_current_user().expect("pipe name");
    assert_eq!(
        name.as_str(),
        format!(r"\\.\pipe\uffs-{:016x}", fnv1a_64(sid.as_bytes()))
    );
}

#[test]
fn parse_accepts_a_path_of_exactly_the_maximum_length() {
    let name_len = PipeName::MAX_TOTAL_LEN - PipeName::PREFIX.len();
    let mut raw = String::from(PipeName::PREFIX);
    raw.extend(core::iter::repeat_n('x', name_len));
    assert_eq!(raw.chars().count(), 256);

    let parsed = PipeName::parse(raw.clone()).expect("256 chars is within the limit");
    assert_eq!(parsed.as_str(), raw);

    raw.push('x');
    assert_eq!(
        PipeName::parse(raw),
        Err(PipeNameError::TooLong { len: 257 }),
        "one more char is over the limit, and the error reports the length"
    );
}

#[test]
fn parse_counts_chars_not_bytes() {
    // 256 chars, far more than 256 bytes: still within the limit.
    let name_len = PipeName::MAX_TOTAL_LEN - PipeName::PREFIX.len();
    let mut raw = String::from(PipeName::PREFIX);
    raw.extend(core::iter::repeat_n('ü', name_len));
    assert!(raw.len() > PipeName::MAX_TOTAL_LEN);
    PipeName::parse(raw).expect("the limit is in chars");
}

#[test]
fn pipe_name_is_usable_as_a_str_reference() {
    let name = PipeName::parse(r"\\.\pipe\uffs-as-ref").expect("valid path");
    let borrowed: &str = name.as_ref();
    assert_eq!(borrowed, r"\\.\pipe\uffs-as-ref");
}

#[test]
fn pipe_name_errors_say_what_was_wrong() {
    assert_eq!(
        PipeNameError::BadPrefix {
            raw: "uffs-no-prefix".to_owned()
        }
        .to_string(),
        r"Windows named-pipe path must start with `\\.\pipe\` (got: `uffs-no-prefix`)"
    );
    assert_eq!(
        PipeNameError::Empty.to_string(),
        r"Windows named-pipe path must have at least one character after `\\.\pipe\`"
    );
    assert_eq!(
        PipeNameError::TooLong { len: 300 }.to_string(),
        "Windows named-pipe path is 300 chars; Win32 limit is 256 chars"
    );
}

#[test]
fn user_sid_is_an_account_sid_whichever_way_it_is_resolved() {
    let current = current_token_user_sid().expect("process token user");
    assert!(
        current.starts_with("S-1-5-"),
        "an NT-authority account SID: {current}"
    );
    assert_eq!(
        current_user_sid_string().expect("resolved SID"),
        current,
        "the resolved user is the user of this process's token"
    );
}

#[test]
fn linked_token_names_the_same_user_as_the_process_token() {
    // A UAC split token pair (elevated / filtered) belongs to one logon of
    // one account: the two tokens differ in groups, privileges and
    // integrity level, never in the user. Sessions without a split token
    // (UAC off, built-in Administrator, service accounts) have no linked
    // token at all.
    match linked_token_user_sid() {
        Ok(linked) => assert_eq!(
            linked,
            current_token_user_sid().expect("process token user"),
            "the linked token is another token of the same user"
        ),
        Err(err) => assert_eq!(
            err.kind(),
            io::ErrorKind::NotFound,
            "the only acceptable failure is: no linked token ({err})"
        ),
    }
}

#[test]
fn token_user_info_reads_a_valid_sid() {
    let token = open_current_process_token().expect("process token");
    let user = TokenUserInfo::of(&token).expect("token user");
    assert!(!user.sid().is_invalid(), "the SID pointer is set");

    // The value can move (it is returned from functions) without the SID
    // pointer going stale.
    let moved = Box::new(user);
    let text = {
        let mut wide = PWSTR::null();
        // SAFETY: `moved.sid()` points into `moved`, alive for the call;
        // `&raw mut wide` receives a `LocalAlloc`-owned string.
        #[expect(unsafe_code, reason = "Win32 SID conversion in a test")]
        let converted = unsafe { ConvertSidToStringSidW(moved.sid(), &raw mut wide) };
        converted.expect("ConvertSidToStringSidW");
        // SAFETY: on success `wide` is a null-terminated UTF-16 string.
        #[expect(unsafe_code, reason = "read the SID string in a test")]
        let decoded = unsafe { wide.to_string() };
        // SAFETY: `wide` was allocated via `LocalAlloc` and is not used
        // after this call.
        #[expect(unsafe_code, reason = "free the SID string in a test")]
        let leftover = unsafe { LocalFree(Some(HLOCAL(wide.0.cast()))) };
        assert!(leftover.0.is_null(), "LocalFree refused the block");
        decoded.expect("ASCII")
    };
    assert_eq!(text, current_token_user_sid().expect("process token user"));
}

#[test]
fn owner_only_sd_grants_generic_all_to_exactly_the_given_user() {
    use crate::test_win_acl::{ACCESS_ALLOWED, Ace, descriptor_dacl};

    /// `GENERIC_ALL`.
    const GENERIC_ALL: u32 = 0x1000_0000;

    let sid = current_user_sid_string().expect("SID resolvable in tests");
    let sd = OwnerOnlySd::for_current_user().expect("SD build");
    // SAFETY: `sd` owns a valid security descriptor for the whole call.
    #[expect(unsafe_code, reason = "read back the DACL of the SD under test")]
    let aces = unsafe { descriptor_dacl(sd.raw_security_descriptor()) };
    assert_eq!(
        aces,
        vec![Ace {
            kind: ACCESS_ALLOWED,
            flags: 0,
            mask: GENERIC_ALL,
            sid,
        }],
        "one allow entry, for the user, not inherited by anything"
    );

    let other = OwnerOnlySd::for_sid_string("S-1-5-18").expect("SD for LocalSystem");
    // SAFETY: `other` owns a valid security descriptor for the whole call.
    #[expect(unsafe_code, reason = "read back the DACL of the SD under test")]
    let other_aces = unsafe { descriptor_dacl(other.raw_security_descriptor()) };
    assert_eq!(other_aces.len(), 1);
    assert_eq!(other_aces.first().expect("one ACE").sid, "S-1-5-18");
}

#[test]
fn owner_only_sd_security_attributes_point_at_the_descriptor() {
    let sd = OwnerOnlySd::for_current_user().expect("SD build");
    let attributes = sd.as_security_attributes();
    assert_eq!(
        attributes.nLength as usize,
        size_of::<SECURITY_ATTRIBUTES>(),
        "nLength is the size of the struct"
    );
    assert_eq!(
        attributes.lpSecurityDescriptor,
        sd.raw_security_descriptor()
    );
    assert!(!attributes.bInheritHandle.as_bool(), "not inheritable");
}

#[test]
fn owner_only_sd_rejects_a_string_that_is_not_a_sid() {
    let err = OwnerOnlySd::for_sid_string("not-a-sid")
        .err()
        .expect("SDDL conversion must fail");
    assert!(
        err.to_string().contains("D:(A;;GA;;;not-a-sid)"),
        "the error quotes the SDDL it could not convert: {err}"
    );
}

#[test]
fn dropping_an_owner_only_sd_frees_its_descriptor() {
    // Build and drop many descriptors, one alive at a time. When each one
    // is freed, the heap hands the same few blocks out again; if they were
    // leaked, every descriptor would get a block of its own.
    const ROUNDS: usize = 20_000;
    let distinct: std::collections::HashSet<usize> = (0..ROUNDS)
        .map(|_| {
            let sd = OwnerOnlySd::for_sid_string("S-1-5-18").expect("SD build");
            sd.raw_security_descriptor().addr()
        })
        .collect();
    assert!(
        distinct.len() < ROUNDS / 2,
        "{} distinct descriptor addresses in {ROUNDS} rounds: nothing is freed",
        distinct.len()
    );
}

#[test]
fn opening_the_process_token_does_not_leak_handles() {
    use windows::Win32::System::Threading::GetProcessHandleCount;

    /// Handles this process has open right now.
    fn handle_count() -> u32 {
        let mut count = 0_u32;
        // SAFETY: returns a pseudo-handle that is always valid.
        #[expect(unsafe_code, reason = "Win32 pseudo-handle in a test")]
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: `process` is valid; `&raw mut count` is a valid
        // out-pointer.
        #[expect(unsafe_code, reason = "Win32 handle count in a test")]
        let counted = unsafe { GetProcessHandleCount(process, &raw mut count) };
        counted.expect("GetProcessHandleCount");
        count
    }

    // Each resolution opens the process token (and, where there is one, the
    // linked token). Other tests open and close handles of their own while
    // this runs, which moves the count by a handful — not by thousands.
    const ROUNDS: u32 = 5_000;
    let before = handle_count();
    for _ in 0..ROUNDS {
        current_user_sid_string().expect("SID resolvable in tests");
    }
    let after = handle_count();
    assert!(
        after < before.saturating_add(ROUNDS / 2),
        "handle count went from {before} to {after} over {ROUNDS} resolutions"
    );
}

#[test]
fn local_free_outcome_is_ok_for_null_and_an_error_for_a_block_handed_back() {
    // `LocalFree` returns null for a block it freed.
    local_free_outcome(HLOCAL(core::ptr::null_mut())).expect("null means the block was freed");

    // It returns the block itself when it refuses it.  The value is only
    // compared with null here, never dereferenced or freed.
    let mut refused_block = 0_u8;
    let handed_back = HLOCAL(core::ptr::from_mut(&mut refused_block).cast());
    local_free_outcome(handed_back).expect_err("a block LocalFree hands back was not freed");
}
