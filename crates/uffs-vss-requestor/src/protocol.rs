// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The private Broker↔helper control protocol: one JSON object per line
//! over the pipe [`super::pipe::connect`] returns. This is a narrow,
//! internal-only protocol (never shared with any other process or
//! language), so a JSON-lines encoding is simpler and safer than
//! hand-rolled binary framing for this crate's tiny message set.

use std::io::BufRead;

use serde::{Deserialize, Serialize};

use crate::snapshot::SnapshotDescriptor;

/// Helper → Broker messages.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub(crate) enum HelperEvent {
    /// The snapshot was created; the Broker may now hand out a read
    /// lease against `snapshot_device_object`.
    ///
    /// The descriptor's fields are written beside `"type": "Ready"`, as
    /// they were when this variant listed them itself. It is boxed: five
    /// strings and a timestamp, against three small fields at most in the
    /// other events.
    Ready(Box<SnapshotDescriptor>),
    /// The snapshot set was explicitly deleted in response to
    /// [`BrokerCommand::Release`].
    Released,
    /// A VSS requestor operation failed — either the initial creation,
    /// or an explicit [`BrokerCommand::Release`]'s deletion.
    Failed {
        /// Which step of the requestor sequence failed.
        stage: i32,
        /// The failing `HRESULT`.
        hresult: i32,
        /// Human-readable diagnostic message.
        message: String,
    },
    /// Reply to [`BrokerCommand::Ping`].
    Pong,
}

/// Broker → Helper messages.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub(crate) enum BrokerCommand {
    /// Delete the snapshot set and exit.
    Release,
    /// Exit without explicit deletion (relies on
    /// `VSS_CTX_FILE_SHARE_BACKUP`'s auto-release on session drop).
    Cancel,
    /// Liveness check; expects a [`HelperEvent::Pong`] reply.
    Ping,
}

/// Write one [`HelperEvent`] as a single JSON line, flushing
/// immediately.
pub(crate) fn write_event(
    writer: &mut impl std::io::Write,
    event: &HelperEvent,
) -> std::io::Result<()> {
    let line = serde_json::to_string(event)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    crate::run::debug_log(&format!("write_event: about to writeln! {line:?}"));
    writeln!(writer, "{line}")?;
    crate::run::debug_log("write_event: writeln! returned; about to flush");
    let flush_result = writer.flush();
    crate::run::debug_log("write_event: flush returned");
    flush_result
}

/// Read one [`BrokerCommand`] line, or `Ok(None)` at EOF — the pipe
/// closing is treated as an implicit [`BrokerCommand::Cancel`] by the
/// caller, not an error.
pub(crate) fn read_command(reader: &mut impl BufRead) -> std::io::Result<Option<BrokerCommand>> {
    let mut line = String::new();
    let bytes_read = reader.read_line(&mut line)?;
    if bytes_read == 0 {
        return Ok(None);
    }
    let command = serde_json::from_str(line.trim_end())
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    Ok(Some(command))
}

#[cfg(test)]
mod tests {
    use super::HelperEvent;
    use crate::snapshot::SnapshotDescriptor;

    /// The Broker reads `Ready` as one flat JSON object: the `type` tag
    /// beside the descriptor's own fields (its mirror in
    /// `uffs-broker`'s `vss_helper` picks `snapshot_id` and
    /// `snapshot_device_object` out of it). Carrying the descriptor in a
    /// box must not nest it.
    #[test]
    fn ready_is_one_flat_object_beside_its_type_tag() {
        let event = HelperEvent::Ready(Box::new(SnapshotDescriptor {
            snapshot_set_id: "{set}".to_owned(),
            snapshot_id: "{snap}".to_owned(),
            provider_id: "{prov}".to_owned(),
            original_volume_name: Some(r"\\?\Volume{v}\".to_owned()),
            snapshot_device_object: None,
            created_at_unix_ms: 1_700_000_000_000,
        }));
        let line = serde_json::to_string(&event).unwrap();
        assert_eq!(
            line,
            concat!(
                r#"{"type":"Ready","snapshot_set_id":"{set}","snapshot_id":"{snap}","#,
                r#""provider_id":"{prov}","original_volume_name":"\\\\?\\Volume{v}\\","#,
                r#""snapshot_device_object":null,"created_at_unix_ms":1700000000000}"#,
            )
        );
    }

    /// The unit events stay a bare tag.
    #[test]
    fn unit_events_are_a_bare_type_tag() {
        assert_eq!(
            serde_json::to_string(&HelperEvent::Released).unwrap(),
            r#"{"type":"Released"}"#
        );
        assert_eq!(
            serde_json::to_string(&HelperEvent::Pong).unwrap(),
            r#"{"type":"Pong"}"#
        );
    }
}
