//! What a connected session does through its room: join, export a
//! checkpoint, submit updates, relay presence, recheck membership, and leave.
//!
//! Membership is checked before a room is loaded, so outsiders cannot make
//! the server rebuild a graph, and again under the room lock, because loading
//! can race deletion or revocation. Both checks use [`crate::access`].

use super::{
    GraphCheckpoint, OpenedRoom, RoomConnection, RoomError, RoomManager,
    live::{Room, SessionState, revoked},
    telemetry_id,
};
use crate::{
    access::{GraphAction, Membership},
    store::{CommitOutcome, StoreError},
};
use domain::GraphId;
use graph_core::{SCHEMA_VERSION, server::ServerGraph};
use sync_protocol::{Ack, ErrorCode, Message, Presence, Update};
use tokio::sync::mpsc;

const MAX_PRESENCE_TTL_MS: u32 = 30_000;

impl RoomManager {
    pub async fn open(
        &self,
        graph_id: &GraphId,
        session_id: &str,
        account_id: &str,
        client_history_epoch: u64,
        client_version_vector: &[u8],
    ) -> Result<OpenedRoom, RoomError> {
        self.open_with_base_status(
            graph_id,
            session_id,
            account_id,
            client_history_epoch,
            client_version_vector,
            true,
        )
        .await
    }

    pub async fn open_with_base_status(
        &self,
        graph_id: &GraphId,
        session_id: &str,
        account_id: &str,
        client_history_epoch: u64,
        client_version_vector: &[u8],
        has_server_base: bool,
    ) -> Result<OpenedRoom, RoomError> {
        sync_protocol::validate_session_id(session_id).map_err(|_| RoomError::InvalidSession)?;
        self.authorize_read(graph_id, account_id).await?;
        let room = self.room_for(graph_id).await?;
        let mut guard = room.lock().await;
        let membership = self.store.authorize(graph_id, account_id).await?;
        if !guard.valid {
            return Err(RoomError::ReconnectRequired);
        }
        if guard.sessions.len() >= self.config.max_sessions_per_room
            || guard.sessions.contains_key(session_id)
        {
            return Err(RoomError::LimitReached);
        }
        let welcome = guard.welcome(
            client_history_epoch,
            client_version_vector,
            has_server_base,
            self.config.limits,
        )?;
        let (outbound, receiver) =
            mpsc::channel(self.config.limits.session_queue_capacity as usize);
        guard.sessions.insert(
            session_id.to_owned(),
            SessionState {
                account_id: account_id.to_owned(),
                membership_version: membership.version,
                outbound,
            },
        );
        self.metrics.session_opened();
        tracing::info!(
            graph_id = telemetry_id(graph_id.as_str()),
            session_id = telemetry_id(session_id),
            account_id = telemetry_id(account_id),
            cursor = guard.cursor,
            "sync session opened"
        );
        drop(guard);
        Ok(OpenedRoom {
            connection: RoomConnection {
                graph_id: graph_id.clone(),
                session_id: session_id.to_owned(),
                account_id: account_id.to_owned(),
                membership_version: membership.version,
                room,
                outbound: Some(receiver),
            },
            welcome,
        })
    }

    pub async fn export_checkpoint(
        &self,
        graph_id: &GraphId,
        account_id: &str,
    ) -> Result<GraphCheckpoint, RoomError> {
        self.authorize_read(graph_id, account_id).await?;
        let room = self.room_for(graph_id).await?;
        let guard = room.lock().await;
        self.store.authorize(graph_id, account_id).await?;
        if !guard.valid {
            return Err(RoomError::ReconnectRequired);
        }
        let bytes = guard
            .graph
            .export_snapshot()
            .map_err(|_| RoomError::InvalidUpdate)?;
        if bytes.len() > self.config.limits.max_decompressed_bytes as usize {
            return Err(StoreError::QuotaExceeded.into());
        }
        Ok(GraphCheckpoint {
            history_epoch: guard.history_epoch,
            server_version_vector: guard.graph.version_vector(),
            checksum: graph_core::checksum(&bytes),
            bytes,
        })
    }

    /// The membership check before a room is loaded or created.
    async fn authorize_read(
        &self,
        graph_id: &GraphId,
        account_id: &str,
    ) -> Result<Membership, RoomError> {
        let membership = self.store.authorize(graph_id, account_id).await?;
        membership.permits(GraphAction::Read)?;
        if !domain::supports_document_schema(membership.schema_version) {
            return Err(RoomError::UnsupportedSchema);
        }
        Ok(membership)
    }

    /// The membership a connection still holds, unchanged since it joined.
    async fn current_membership(
        &self,
        connection: &RoomConnection,
    ) -> Result<Membership, RoomError> {
        let membership = self
            .store
            .authorize(&connection.graph_id, &connection.account_id)
            .await?;
        if membership.version == connection.membership_version {
            Ok(membership)
        } else {
            Err(StoreError::AccessDenied.into())
        }
    }

    pub async fn submit_update(
        &self,
        connection: &RoomConnection,
        update: Update,
    ) -> Result<(), RoomError> {
        update
            .validate(self.config.limits)
            .map_err(|_| RoomError::InvalidUpdate)?;
        // Refuse before admission: an import cannot be retracted, so a write
        // the log would refuse must never reach the shared document.
        self.current_membership(connection)
            .await?
            .permits(GraphAction::Write)?;

        let mut room = connection.room.lock().await;
        if !room.valid {
            return Err(RoomError::ReconnectRequired);
        }
        if update.history_epoch != room.history_epoch {
            return Err(RoomError::StaleHistory);
        }
        let session = room
            .sessions
            .get(&connection.session_id)
            .ok_or(RoomError::InvalidSession)?;
        if session.account_id != connection.account_id
            || session.membership_version != connection.membership_version
        {
            return Err(RoomError::InvalidSession);
        }
        ServerGraph::validate_version_vector(&update.base_version_vector)
            .map_err(|_| RoomError::InvalidVersionVector)?;
        if room.estimated_bytes_with(update.bytes.len())
            > self.config.limits.max_decompressed_bytes as usize
        {
            return Err(StoreError::QuotaExceeded.into());
        }
        if room.graph.admit_update(&update.bytes).is_err() {
            if let Err(error) = self.restore(&connection.graph_id, &mut room).await {
                drop(room);
                self.evict(&connection.graph_id).await;
                return Err(error);
            }
            return Err(RoomError::InvalidUpdate);
        }

        let outcome = match self
            .store
            .commit_update(
                &connection.graph_id,
                &connection.account_id,
                &update.message_id,
                &update.bytes,
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                room.invalidate(ErrorCode::StorageUnavailable);
                drop(room);
                self.evict(&connection.graph_id).await;
                return Err(error.into());
            }
        };

        let server_cursor = outcome.cursor();
        let inserted = matches!(outcome, CommitOutcome::Inserted { .. });
        if inserted {
            room.record_inserted(server_cursor, update.bytes.len());
        }

        let ack = Message::Ack(Ack {
            history_epoch: room.history_epoch,
            message_id: update.message_id.clone(),
            server_cursor,
        });
        let sender_full = room
            .sessions
            .get(&connection.session_id)
            .ok_or(RoomError::InvalidSession)?
            .outbound
            .try_send(ack)
            .is_err();
        if sender_full {
            room.sessions.remove(&connection.session_id);
            self.metrics.slow_consumer();
            return Err(RoomError::SlowConsumer);
        }
        if !inserted {
            return Ok(());
        }
        let update_bytes = update.bytes.len();
        let slow = room.broadcast(&connection.session_id, &Message::Update(update));
        for _ in 0..slow {
            self.metrics.slow_consumer();
        }
        self.metrics.update_accepted();
        tracing::info!(
            graph_id = telemetry_id(connection.graph_id.as_str()),
            session_id = telemetry_id(&connection.session_id),
            cursor = server_cursor,
            update_bytes,
            "durable update accepted"
        );
        if room.needs_compaction(self.config.checkpoint_tail_updates) {
            // Compaction preserves causal history and live sessions. It follows
            // durable acceptance; a failed checkpoint leaves the Tail intact so
            // a later update can retry without turning success into a false NACK.
            if let Err(error) = self
                .compact_checkpoint(&connection.graph_id, &mut room)
                .await
            {
                tracing::warn!(
                    graph_id = telemetry_id(connection.graph_id.as_str()),
                    error = %error,
                    "checkpoint compaction deferred"
                );
            }
        }
        Ok(())
    }

    async fn compact_checkpoint(
        &self,
        graph_id: &GraphId,
        room: &mut Room,
    ) -> Result<(), RoomError> {
        let snapshot = room
            .graph
            .export_snapshot()
            .map_err(|_| RoomError::InvalidUpdate)?;
        let version_vector = room.graph.version_vector();
        self.store
            .compact_checkpoint(
                graph_id,
                room.history_epoch,
                room.cursor,
                SCHEMA_VERSION,
                &snapshot,
                &version_vector,
            )
            .await?;
        room.record_compacted(snapshot.len());
        tracing::info!(
            graph_id = telemetry_id(graph_id.as_str()),
            history_epoch = room.history_epoch,
            cursor = room.cursor,
            checkpoint_bytes = snapshot.len(),
            "checkpoint compacted"
        );
        Ok(())
    }

    pub async fn relay_presence(
        &self,
        connection: &RoomConnection,
        presence: Presence,
    ) -> Result<(), RoomError> {
        if presence.validate(self.config.limits).is_err()
            || presence.expires_in_ms > MAX_PRESENCE_TTL_MS
        {
            return Err(RoomError::InvalidSession);
        }
        self.current_membership(connection)
            .await?
            .permits(GraphAction::Read)?;
        let mut room = connection.room.lock().await;
        if !room.valid || !room.sessions.contains_key(&connection.session_id) {
            return Err(RoomError::InvalidSession);
        }
        let slow = room.broadcast(&connection.session_id, &Message::Presence(presence));
        for _ in 0..slow {
            self.metrics.slow_consumer();
        }
        Ok(())
    }

    /// Ends a session whose membership was revoked or changed since it joined.
    pub async fn recheck(&self, connection: &RoomConnection) -> Result<(), RoomError> {
        match self.current_membership(connection).await {
            Ok(_) => Ok(()),
            Err(RoomError::Store(StoreError::AccessDenied)) => {
                let mut room = connection.room.lock().await;
                if let Some(session) = room.sessions.remove(&connection.session_id) {
                    let _ = session
                        .outbound
                        .try_send(revoked("membership changed or was revoked"));
                }
                Err(StoreError::AccessDenied.into())
            }
            Err(error) => Err(error),
        }
    }

    pub async fn disconnect(&self, connection: &RoomConnection) {
        let mut room = connection.room.lock().await;
        room.sessions.remove(&connection.session_id);
        self.metrics.session_closed();
        tracing::info!(
            graph_id = telemetry_id(connection.graph_id.as_str()),
            session_id = telemetry_id(&connection.session_id),
            account_id = telemetry_id(&connection.account_id),
            "sync session closed"
        );
    }
}
