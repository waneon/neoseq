//! When a replica checkpoints, and up to what point.

use super::StoredState;

/// A Tail this long, in updates or bytes, is folded into a new Base.
pub const COMPACT_TAIL_UPDATES: u64 = 128;
pub const COMPACT_TAIL_BYTES: u64 = 512 * 1024;

/// The sequence a new Base should cover, or `None` when no checkpoint is due.
///
/// The decision reads only the stored counters, which cover exactly the Tail
/// newer than the current Base. A Base covers what this replica's document
/// has applied, never the log's end: another writer may have appended updates
/// this document does not contain.
pub fn checkpoint_through(state: &StoredState, applied_through: u64, force: bool) -> Option<u64> {
    let due =
        force || state.tail_count >= COMPACT_TAIL_UPDATES || state.tail_bytes >= COMPACT_TAIL_BYTES;
    (due && applied_through > state.compacted_through).then_some(applied_through)
}
