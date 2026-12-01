//! How pending outbox entries travel: several together in one Update frame,
//! retired together by the frame's acknowledgement.

use super::{OutboundUpdate, OutboxRecord};
use crate::{CoreError, GraphCore, checksum};

/// Entries one frame may carry, and their combined size. Half the server's
/// default `max_update_bytes`, and its Tail compaction cadence.
pub const FRAME_UPDATES: usize = 256;
pub const FRAME_UPDATE_BYTES: usize = 256 * 1024;

/// The frame in flight and the outbox entries its acknowledgement retires.
pub(crate) struct FrameInFlight {
    pub(crate) message_id: String,
    pub(crate) covers: Vec<String>,
}

/// Builds the next frame from the oldest pending entries. The entries are
/// merged into one update while their bytes fit, or sent alone when this
/// replica no longer holds all of their operations.
pub(crate) fn frame(
    core: &GraphCore,
    records: Vec<OutboxRecord>,
    history_epoch: u64,
) -> Result<Option<(OutboundUpdate, FrameInFlight)>, CoreError> {
    let Some(first) = records.first() else {
        return Ok(None);
    };
    let mut bytes = first.bytes.len();
    let mut count = 1;
    while count < records.len() {
        bytes += records[count].bytes.len();
        if bytes > FRAME_UPDATE_BYTES {
            break;
        }
        count += 1;
    }
    let carried = &records[..count];
    let merged = if count > 1 {
        core.merge_updates(carried.iter().map(|record| record.bytes.as_slice()))?
    } else {
        None
    };
    let (message_id, bytes, covers) = match merged {
        Some(bytes) => (
            checksum(&bytes),
            bytes,
            carried
                .iter()
                .map(|record| record.message_id.clone())
                .collect(),
        ),
        None => (
            first.message_id.clone(),
            first.bytes.clone(),
            vec![first.message_id.clone()],
        ),
    };
    Ok(Some((
        OutboundUpdate {
            message_id: message_id.clone(),
            base_version_vector: first.base_version_vector.clone(),
            bytes,
            history_epoch,
        },
        FrameInFlight { message_id, covers },
    )))
}
