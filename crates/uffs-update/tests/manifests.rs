// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Every Windows application manifest in the repository is well-formed XML.
//!
//! Nothing in the build reads a manifest: the resource compiler embeds the
//! bytes as they are, and the Windows loader is the first to parse them. A
//! malformed one gives a binary that does not start (os error 14001), as a
//! double hyphen in a comment of `uffs-update`'s manifest once did (#457).

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use anyhow::{Context as _, Result};
    use roxmltree::Document;

    /// Parse `xml` (comments included) and return the `level` of its
    /// `requestedExecutionLevel`.
    fn execution_level(xml: &str) -> Result<String> {
        let document = Document::parse(xml)?;
        document
            .descendants()
            .find(|node| node.tag_name().name() == "requestedExecutionLevel")
            .and_then(|node| node.attribute("level"))
            .map(str::to_owned)
            .context("no requestedExecutionLevel with a level")
    }

    /// The manifests the workspace's build scripts embed.
    fn manifests() -> Vec<PathBuf> {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut found = vec![workspace.join("assets/brand/app.manifest")];
        for entry in std::fs::read_dir(workspace.join("crates")).expect("crates dir") {
            let path = entry.expect("crate dir").path().join("app.manifest");
            if path.exists() {
                found.push(path);
            }
        }
        found
    }

    #[test]
    fn every_manifest_is_well_formed_and_runs_as_invoker() {
        let found = manifests();
        assert!(found.len() >= 3, "shared, uffs-cli, uffs-update: {found:?}");
        for path in found {
            let xml = std::fs::read_to_string(&path).expect("read manifest");
            match execution_level(&xml) {
                Ok(level) => assert_eq!(level, "asInvoker", "{}", path.display()),
                Err(err) => panic!("{}: {err:#}", path.display()),
            }
        }
    }

    #[test]
    fn the_defect_that_stopped_uffs_update_from_starting_is_caught() {
        let good = r#"<a><!-- uffs update --><requestedExecutionLevel level="asInvoker"/></a>"#;
        assert_eq!(execution_level(good).expect("well-formed"), "asInvoker");
        let double_hyphen = good.replace("uffs update", "uffs --update");
        execution_level(&double_hyphen).expect_err("a double hyphen in a comment");
        let unclosed = good.replace("</a>", "");
        execution_level(&unclosed).expect_err("an unclosed element");
    }
}
