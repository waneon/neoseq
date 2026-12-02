//! One graph's live state: the rehydrated document, its durable position, and
//! the sessions connected to it. Everything here runs under the room lock.

use super::RoomError;
use crate::store::{GraphLoad, StoreError};
use domain::GraphId;
use graph_core::server::ServerGraph;
use std::collections::HashMap;
use sync_protocol::{
    ErrorCode, ErrorMessage, Limits, Message, ResyncRequired, Welcome, WelcomePayload,
};
use tokio::sync::mpsc;

const SERVER_PEER_ID: u64 = u64::MAX - 1;
const CHECKPOINT_TAIL_BYTES: usize = 1024 * 1024;
const INLINE_CHECKPOINT_FRAME_OVERHEAD: usize = 64 * 1024;

pub(super) struct Room {
    pub(super) graph: ServerGraph,
    pub(super) cursor: u64,
    pub(super) history_epoch: u64,
    /// Encoded size of the last checkpoint; the base of the quota estimate.
    pub(super) checkpoint_bytes: usize,
    pub(super) tail_updates: usize,
    pub(super) tail_bytes: usize,
    pub(super) sessions: HashMap<String, SessionState>,
    pub(super) valid: bool,
}

pub(super) struct SessionState {
    pub(super) account_id: String,
    pub(super) membership_version: u64,
    pub(super) outbound: mpsc::Sender<Message>,
}

impl Room {
    /// Rebuilds a session-less room from the durable checkpoint and Tail.
    pub(super) fn from_durable(
        graph_id: &GraphId,
        durable: GraphLoad,
        limits: Limits,
    ) -> Result<Self, RoomError> {
        if !domain::supports_document_schema(durable.schema_version) {
            return Err(RoomError::UnsupportedSchema);
        }
        if durable.checkpoint.snapshot.len() > limits.max_decompressed_bytes as usize {
            return Err(StoreError::QuotaExceeded.into());
        }
        let mut graph = ServerGraph::from_checkpoint(
            graph_id.clone(),
            SERVER_PEER_ID,
            &durable.checkpoint.snapshot,
        )
        .map_err(|_| StoreError::Corrupt("checkpoint Loro snapshot is invalid"))?;
        for update in &durable.updates {
            graph
                .stage_recovery_update(&update.bytes)
                .map_err(|_| StoreError::Corrupt("durable Loro update is invalid"))?;
        }
        graph
            .finish_recovery()
            .map_err(|_| StoreError::Corrupt("durable graph validation failed"))?;
        Ok(Self {
            graph,
            cursor: durable.latest_cursor(),
            history_epoch: durable.history_epoch,
            checkpoint_bytes: durable.checkpoint.snapshot.len(),
            tail_updates: durable.updates.len(),
            tail_bytes: durable
                .updates
                .iter()
                .map(|update| update.bytes.len())
                .sum(),
            sessions: HashMap::new(),
            valid: true,
        })
    }

    /// Chooses how a joining replica catches up: the missing operations when
    /// they fit a frame, a mergeable download when they do not, and a
    /// replacement checkpoint when the replica has no compatible server Base.
    pub(super) fn welcome(
        &self,
        client_history_epoch: u64,
        client_version_vector: &[u8],
        has_server_base: bool,
        limits: Limits,
    ) -> Result<Welcome, RoomError> {
        let missing_update = if !has_server_base || client_history_epoch != self.history_epoch {
            None
        } else {
            self.graph.export_updates_since(client_version_vector).ok()
        };
        let payload = match missing_update {
            Some(update) if update.len() <= limits.max_update_bytes as usize => {
                WelcomePayload::Delta { update }
            }
            Some(_) => WelcomePayload::MergeDownload {},
            None => {
                let checkpoint = self
                    .graph
                    .export_snapshot()
                    .map_err(|_| RoomError::InvalidUpdate)?;
                let inline_checkpoint_bytes = (limits.max_frame_bytes as usize)
                    .saturating_sub(INLINE_CHECKPOINT_FRAME_OVERHEAD);
                if checkpoint.len() > inline_checkpoint_bytes {
                    WelcomePayload::ReplaceDownload {}
                } else {
                    WelcomePayload::ReplaceInline { checkpoint }
                }
            }
        };
        Ok(Welcome {
            history_epoch: self.history_epoch,
            server_version_vector: self.graph.version_vector(),
            payload,
        })
    }

    /// The quota is checked against an estimate: the last checkpoint's exact
    /// size plus twice the encoded Tail, which over-approximates its share of
    /// a snapshot without re-encoding the whole document.
    pub(super) fn estimated_bytes_with(&self, update_bytes: usize) -> usize {
        self.checkpoint_bytes
            .saturating_add(2 * (self.tail_bytes + update_bytes))
    }

    pub(super) fn record_inserted(&mut self, cursor: u64, update_bytes: usize) {
        self.cursor = cursor;
        self.tail_updates += 1;
        self.tail_bytes += update_bytes;
    }

    pub(super) fn needs_compaction(&self, tail_update_limit: usize) -> bool {
        self.tail_updates >= tail_update_limit || self.tail_bytes >= CHECKPOINT_TAIL_BYTES
    }

    pub(super) fn record_compacted(&mut self, checkpoint_bytes: usize) {
        self.checkpoint_bytes = checkpoint_bytes;
        self.tail_updates = 0;
        self.tail_bytes = 0;
    }

    /// Sends `message` to every session except `sender`, dropping sessions
    /// whose queues are full. Returns how many were dropped.
    pub(super) fn broadcast(&mut self, sender: &str, message: &Message) -> usize {
        let slow = self
            .sessions
            .iter()
            .filter(|(session_id, _)| session_id.as_str() != sender)
            .filter(|(_, session)| session.outbound.try_send(message.clone()).is_err())
            .map(|(session_id, _)| session_id.clone())
            .collect::<Vec<_>>();
        for session_id in &slow {
            self.sessions.remove(session_id);
        }
        slow.len()
    }

    /// Marks the room unusable and tells every session to resynchronize from
    /// durable state.
    pub(super) fn invalidate(&mut self, code: ErrorCode) {
        self.valid = false;
        let message = Message::ResyncRequired(ResyncRequired {
            code,
            server_cursor: self.cursor,
            history_epoch: self.history_epoch,
            diagnostic: "room was discarded; reconnect from durable state".into(),
        });
        for session in self.sessions.values() {
            let _ = session.outbound.try_send(message.clone());
        }
        self.sessions.clear();
    }

    /// Closes every session because graph access ended.
    pub(super) fn revoke(&mut self) {
        self.valid = false;
        for session in self.sessions.values() {
            let _ = session
                .outbound
                .try_send(revoked("graph access was revoked"));
        }
        self.sessions.clear();
    }
}

pub(super) fn revoked(diagnostic: &str) -> Message {
    Message::Error(ErrorMessage {
        code: ErrorCode::MembershipRevoked,
        recoverable: false,
        diagnostic: diagnostic.into(),
    })
}
