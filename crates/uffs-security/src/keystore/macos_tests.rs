// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the macOS keystore backend.
//!
//! Nothing here touches the production Keychain item (`com.uffs.cache`) or
//! the real `key.bin`, and nothing can raise a Keychain dialog:
//!
//! * `keychain_key` runs against a Keychain item created for the one test and
//!   deleted when it ends ([`ScratchItem`]). An item is readable without a
//!   prompt by the process that created it.
//! * Keychain user interaction is switched off for the whole test process
//!   before the first Keychain call ([`forbid_keychain_dialogs`]): a call that
//!   would need a dialog fails instead.
//! * `get_cache_key` and `is_dev_mode` read the environment, so they run in a
//!   child process (`crate::test_child`) whose `HOME` is a temporary directory.

use std::sync::OnceLock;

use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

use super::*;
use crate::test_child::{ChildTest, child_report};

/// macOS Keychain `errSecItemNotFound` error code.
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25_300;

/// Switch Keychain dialogs off for the rest of this process. With
/// interaction disabled, a Keychain call that would prompt (an item owned
/// by another application, a locked keychain) returns an error instead.
fn forbid_keychain_dialogs() {
    /// Held for the life of the process: dropping it re-enables dialogs.
    static NO_DIALOGS: OnceLock<KeychainUserInteractionLock> = OnceLock::new();
    NO_DIALOGS.get_or_init(|| {
        SecKeychain::disable_user_interaction().expect("disable Keychain user interaction")
    });
    assert!(
        !SecKeychain::user_interaction_allowed().expect("query Keychain user interaction"),
        "Keychain dialogs must be off before any Keychain call"
    );
}

/// A Keychain item that exists for one test only: a service name no other
/// process uses, deleted again when the value drops (also on panic).
struct ScratchItem {
    /// Unique service name of the item.
    service: String,
}

impl ScratchItem {
    /// Account name of every scratch item.
    const ACCOUNT: &'static str = "scratch-key";

    /// Reserve a fresh item name (nothing is stored yet).
    fn new(label: &str) -> Self {
        use rand::Rng as _;
        forbid_keychain_dialogs();
        let mut nonce = [0_u8; 8];
        rand::rng().fill_bytes(&mut nonce);
        Self {
            service: format!(
                "com.uffs.cache.test.{label}.{}.{:016x}",
                std::process::id(),
                u64::from_le_bytes(nonce)
            ),
        }
    }

    /// The key `keychain_key` resolves for this item.
    fn key(&self) -> io::Result<[u8; KEY_SIZE]> {
        keychain_key(&self.service, Self::ACCOUNT)
    }

    /// What the Keychain currently stores for this item.
    fn stored(&self) -> Vec<u8> {
        get_generic_password(&self.service, Self::ACCOUNT).expect("item is stored")
    }
}

impl Drop for ScratchItem {
    fn drop(&mut self) {
        match delete_generic_password(&self.service, Self::ACCOUNT) {
            Ok(()) => {}
            // The test failed before it stored anything.
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => {}
            Err(err) => {
                // Do not turn a failing test into an abort; otherwise a
                // leftover item is a failure of its own.
                assert!(
                    std::thread::panicking(),
                    "scratch Keychain item {} not deleted: {err}",
                    self.service
                );
            }
        }
    }
}

#[test]
fn keychain_key_generates_and_stores_a_key_on_first_use() {
    let item = ScratchItem::new("first-use");

    let key = item.key().expect("first call generates");

    assert_eq!(item.stored(), key, "the returned key is the stored key");
    assert_ne!(key, [0_u8; KEY_SIZE], "key should not be all zeros");
}

/// S2.2.6: key round-trip — generate, store, retrieve, compare.
#[test]
fn keychain_key_is_stable_across_calls() {
    let item = ScratchItem::new("round-trip");

    let key1 = item.key().expect("first keychain_key");
    let key2 = item.key().expect("second keychain_key");
    let key3 = item.key().expect("third keychain_key");

    assert_eq!(key1, key2, "key should be stable across calls");
    assert_eq!(key2, key3);
    assert_eq!(item.stored(), key1);
}

#[test]
fn keychain_key_returns_a_key_somebody_else_stored() {
    let item = ScratchItem::new("pre-stored");
    let stored: [u8; KEY_SIZE] = core::array::from_fn(|index| u8::try_from(index).expect("< 32"));
    set_generic_password(&item.service, ScratchItem::ACCOUNT, &stored).expect("seed");

    assert_eq!(item.key().expect("read"), stored);
    assert_eq!(item.stored(), stored, "a valid entry is never replaced");
}

#[test]
fn keychain_key_replaces_an_entry_of_the_wrong_size() {
    let item = ScratchItem::new("wrong-size");
    set_generic_password(&item.service, ScratchItem::ACCOUNT, b"truncated").expect("seed");

    let key = item.key().expect("regenerates");

    assert_eq!(item.stored(), key, "the entry now holds the new key");
    assert_eq!(item.key().expect("again"), key, "now stable");
}

#[test]
fn keychain_key_generates_independent_keys() {
    let one = ScratchItem::new("independent-a");
    let two = ScratchItem::new("independent-b");

    assert_ne!(
        one.key().expect("one"),
        two.key().expect("two"),
        "keys come from the CSPRNG, not from a constant"
    );
}

/// Child side of [`dev_mode_follows_uffs_dev`].
#[test]
fn child_reports_dev_mode() {
    let Some(report) = child_report("keystore::macos::tests::child_reports_dev_mode") else {
        return;
    };
    report.send(&[u8::from(is_dev_mode())]);
}

#[test]
fn dev_mode_follows_uffs_dev() {
    let dev_mode_with = |value: Option<&str>| {
        let child = ChildTest::new("keystore::macos::tests::child_reports_dev_mode");
        let configured = match value {
            Some(setting) => child.env("UFFS_DEV", setting),
            None => child.env_remove("UFFS_DEV"),
        };
        configured.run() == [1]
    };

    for truthy in ["1", "true", "yes"] {
        assert!(dev_mode_with(Some(truthy)), "UFFS_DEV={truthy} enables it");
    }
    for falsy in ["0", "", "no", "false", "TRUE", "2"] {
        assert!(!dev_mode_with(Some(falsy)), "UFFS_DEV={falsy:?} does not");
    }
    assert!(!dev_mode_with(None), "unset means off");
}

/// Child side of [`dev_mode_cache_key_is_the_file_based_key`].
#[test]
fn child_reports_dev_mode_cache_key() {
    let Some(report) = child_report("keystore::macos::tests::child_reports_dev_mode_cache_key")
    else {
        return;
    };
    // Two independent guards keep this process away from the production
    // Keychain item: dev mode must really be on, and no dialog can appear.
    assert!(is_dev_mode(), "the parent started this child with UFFS_DEV");
    forbid_keychain_dialogs();
    let home = std::env::var_os("HOME").expect("child has HOME");
    let data = dirs_next::data_local_dir().expect("data dir resolvable");
    assert!(
        data.starts_with(&home),
        "data dir must be under the test HOME"
    );

    report.send(&get_cache_key().expect("get_cache_key"));
}

#[test]
fn dev_mode_cache_key_is_the_file_based_key() {
    let home = tempfile::tempdir().expect("tempdir");
    let child = || {
        ChildTest::new("keystore::macos::tests::child_reports_dev_mode_cache_key")
            .env("UFFS_DEV", "1")
            .env("HOME", home.path())
            .run()
    };

    let key = child();
    let key_path = home
        .path()
        .join("Library")
        .join("Application Support")
        .join("uffs")
        .join("key.bin");
    assert_eq!(
        std::fs::read(&key_path).expect("dev-mode key file"),
        key,
        "in dev mode the cache key is the file-based key"
    );
    assert_eq!(key.len(), KEY_SIZE);
    assert_eq!(child(), key, "key should be stable across processes");
}
