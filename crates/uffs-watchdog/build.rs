// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Build script for `uffs-watchdog`.
//!
//! Stamps the build metadata that `uffs-watchdog --version` prints, and
//! embeds the Windows PE resources (the UFFS icon, the version info and the
//! shared `app.manifest`) into `uffs-watchdog.exe` via
//! [`winresource`](https://crates.io/crates/winresource), as the other
//! shipped binaries do. The resources are for MSVC-Windows targets only.

fn main() -> std::io::Result<()> {
    uffs_version::emit_build_env();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/brand/icons/uffs.ico");
    println!("cargo:rerun-if-changed=../../assets/brand/app.manifest");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return Ok(());
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/brand/icons/uffs.ico")
        .set("ProductName", "UltraFastFileSearch")
        .set(
            "FileDescription",
            "UFFS watchdog (keeps the resident services running)",
        )
        .set("CompanyName", "SKY, LLC.")
        .set("LegalCopyright", "(c) 2025-2026 SKY, LLC. MPL-2.0.")
        .set("OriginalFilename", "uffs-watchdog.exe")
        .set_manifest_file("../../assets/brand/app.manifest");
    res.compile()
}
