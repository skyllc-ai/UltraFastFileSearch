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

    use anyhow::{Context as _, Result, ensure};
    use quick_xml::Reader;
    use quick_xml::events::Event;

    /// Parse `xml` strictly (comments included) and return the `level` of its
    /// `requestedExecutionLevel`.
    fn execution_level(xml: &str) -> Result<String> {
        let mut reader = Reader::from_str(xml);
        reader.config_mut().check_comments = true;
        let mut level = None;
        let mut depth = 0_usize;
        loop {
            let event = reader
                .read_event()
                .with_context(|| format!("at byte {}", reader.error_position()))?;
            if matches!(event, Event::Eof) {
                break;
            } else if matches!(event, Event::Start(_)) {
                depth += 1;
            } else if matches!(event, Event::End(_)) {
                depth -= 1;
            }
            if let Event::Start(tag) | Event::Empty(tag) = event {
                for attribute in tag.attributes() {
                    let found = attribute?;
                    if tag.local_name().as_ref() == b"requestedExecutionLevel"
                        && found.key.as_ref() == b"level"
                    {
                        level = Some(String::from_utf8(found.value.into_owned())?);
                    }
                }
            }
        }
        ensure!(depth == 0, "an element is not closed");
        level.context("no requestedExecutionLevel")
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
