use crate::{
    access::{GraphAction, Membership},
    metrics::Metrics,
    store::{CommitOutcome, GraphStore, StoreError},
};
use domain::GraphId;
use graph_core::{SCHEMA_VERSION, server::ServerGraph};
use std::{collections::HashMap, sync::Arc};
use sync_protocol::{
    Ack, ErrorCode, ErrorMessage, Limits, Message, Presence, ResyncRequired, Update, Welcome,
    WelcomePayload,
};
use thiserror::Error;
use tokio::sync::{Mutex, OnceCell, mpsc};

const SERVER_PEER_ID: u64 = u64::MAX - 1;
const CHECKPOINT_TAIL_BYTES: usize = 1024 * 1024;
const INLINE_CHECKPOINT_FRAME_OVERHEAD: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct RoomConfig {
    pub limits: Limits,
    pub max_rooms: usize,
    pub max_sessions_per_room: usize,
    /// Accepted updates after which a room compacts its Tail into a checkpoint.
    pub checkpoint_tail_updates: usize,
}

impl Default for RoomConfig {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            max_rooms: 1_024,
            max_sessions_per_room: 256,
            checkpoint_tail_updates: 256,
        }
    }
}

#[derive(Debug, Error)]
pub enum RoomError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("invalid Loro version vector")]
    InvalidVersionVector,
    #[error("invalid Loro update")]
    InvalidUpdate,
    #[error("graph schema is unsupported")]
    UnsupportedSchema,
    #[error("room or connection limit reached")]
    LimitReached,
    #[error("session is missing or no longer valid")]
    InvalidSession,
    #[error("session queue is full")]
    SlowConsumer,
    #[error("durable update requires reconnect before acknowledgement")]
    ReconnectRequired,
    #[error("client history epoch is stale")]
    StaleHistory,
}

struct RoomSlot {
    room: OnceCell<Arc<Mutex<Room>>>,
}

struct Room {
    graph: ServerGraph,
    cursor: u64,
    history_epoch: u64,
    /// Encoded size of the last checkpoint; the base of the quota estimate.
    checkpoint_bytes: usize,
    tail_updates: usize,
    tail_bytes: usize,
    sessions: HashMap<String, SessionState>,
    valid: bool,
}

struct SessionState {
    account_id: String,
    membership_version: u64,
    outbound: mpsc::Sender<Message>,
}

pub struct RoomConnection {
    pub graph_id: GraphId,
    pub session_id: String,
    pub account_id: String,
    pub membership_version: u64,
    room: Arc<Mutex<Room>>,
    outbound: Option<mpsc::Receiver<Message>>,
}

impl RoomConnection {
    pub fn take_outbound(&mut self) -> mpsc::Receiver<Message> {
        self.outbound
            .take()
            .expect("outbound receiver can only be taken once")
    }
}

pub struct OpenedRoom {
    pub connection: RoomConnection,
    pub welcome: Welcome,
}

pub struct GraphCheckpoint {
    pub history_epoch: u64,
    pub server_version_vector: Vec<u8>,
    pub checksum: String,
    pub bytes: Vec<u8>,
}

pub struct RoomManager {
    store: Arc<dyn GraphStore>,
    config: RoomConfig,
    metrics: Arc<Metrics>,
    rooms: Mutex<HashMap<GraphId, Arc<RoomSlot>>>,
}

impl RoomManager {
    pub fn new(store: Arc<dyn GraphStore>, config: RoomConfig, metrics: Arc<Metrics>) -> Self {
        Self {
            store,
            config,
            metrics,
            rooms: Mutex::new(HashMap::new()),
        }
    }

    pub fn limits(&self) -> Limits {
        self.config.limits
    }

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
        if session_id.is_empty() || session_id.len() > 128 {
            return Err(RoomError::InvalidSession);
        }
        let membership = self.store.authorize(graph_id, account_id).await?;
        if !domain::supports_document_schema(membership.schema_version) {
            return Err(RoomError::UnsupportedSchema);
        }
        let room = self.room_for(graph_id).await?;
        let mut guard = room.lock().await;
        // Loading a room can race graph deletion or membership revocation.
        let membership = self.store.authorize(graph_id, account_id).await?;
        if !guard.valid {
            return Err(RoomError::ReconnectRequired);
        }
        if guard.sessions.len() >= self.config.max_sessions_per_room
            || guard.sessions.contains_key(session_id)
        {
            return Err(RoomError::LimitReached);
        }
        let epoch_changed = client_history_epoch != guard.history_epoch;
        let missing_update = if !has_server_base || epoch_changed {
            None
        } else {
            guard.graph.export_updates_since(client_version_vector).ok()
        };
        let payload = match missing_update {
            Some(update) if update.len() <= self.config.limits.max_update_bytes as usize => {
                WelcomePayload::Delta { update }
            }
            Some(_) => WelcomePayload::MergeDownload {},
            None => {
                let checkpoint = guard
                    .graph
                    .export_snapshot()
                    .map_err(|_| RoomError::InvalidUpdate)?;
                let inline_checkpoint_bytes = (self.config.limits.max_frame_bytes as usize)
                    .saturating_sub(INLINE_CHECKPOINT_FRAME_OVERHEAD);
                if checkpoint.len() > inline_checkpoint_bytes {
                    WelcomePayload::ReplaceDownload {}
                } else {
                    WelcomePayload::ReplaceInline { checkpoint }
                }
            }
        };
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
        let welcome = Welcome {
            history_epoch: guard.history_epoch,
            server_version_vector: guard.graph.version_vector(),
            payload,
        };
        self.metrics.session_opened();
        let graph_log_id = telemetry_id(graph_id.as_str());
        let session_log_id = telemetry_id(session_id);
        let account_log_id = telemetry_id(account_id);
        tracing::info!(
            graph_id = graph_log_id,
            session_id = session_log_id,
            account_id = account_log_id,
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
        let membership = self.store.authorize(graph_id, account_id).await?;
        if !domain::supports_document_schema(membership.schema_version) {
            return Err(RoomError::UnsupportedSchema);
        }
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

    async fn room_for(&self, graph_id: &GraphId) -> Result<Arc<Mutex<Room>>, RoomError> {
        let slot = {
            let mut rooms = self.rooms.lock().await;
            if let Some(slot) = rooms.get(graph_id) {
                slot.clone()
            } else {
                if rooms.len() >= self.config.max_rooms {
                    return Err(RoomError::LimitReached);
                }
                let slot = Arc::new(RoomSlot {
                    room: OnceCell::new(),
                });
                rooms.insert(graph_id.clone(), slot.clone());
                slot
            }
        };
        let room = slot
            .room
            .get_or_try_init(|| async { self.reconstruct(graph_id).await })
            .await?;
        Ok(room.clone())
    }

    async fn reconstruct(&self, graph_id: &GraphId) -> Result<Arc<Mutex<Room>>, RoomError> {
        let room = self.load_room(graph_id).await?;
        self.metrics.room_opened();
        tracing::info!(
            graph_id = telemetry_id(graph_id.as_str()),
            cursor = room.cursor,
            tail_updates = room.tail_updates,
            "graph room reconstructed"
        );
        Ok(Arc::new(Mutex::new(room)))
    }

    /// Builds a session-less room from the durable checkpoint and Tail.
    async fn load_room(&self, graph_id: &GraphId) -> Result<Room, RoomError> {
        let durable = self.store.load_graph(graph_id).await?;
        if !domain::supports_document_schema(durable.schema_version) {
            return Err(RoomError::UnsupportedSchema);
        }
        if durable.checkpoint.snapshot.len() > self.config.limits.max_decompressed_bytes as usize {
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
        let history_epoch = durable.history_epoch;
        let tail_updates = durable.updates.len();
        let tail_bytes = durable
            .updates
            .iter()
            .map(|update| update.bytes.len())
            .sum();
        Ok(Room {
            graph,
            cursor: durable.latest_cursor(),
            history_epoch,
            checkpoint_bytes: durable.checkpoint.snapshot.len(),
            tail_updates,
            tail_bytes,
            sessions: HashMap::new(),
            valid: true,
        })
    }

    /// Replaces a document that admitted rejected operations with its durable
    /// state, keeping sessions. Nothing else saw it: the room lock is held.
    async fn restore(&self, graph_id: &GraphId, room: &mut Room) -> Result<(), RoomError> {
        let restored = match self.load_room(graph_id).await {
            Ok(restored)
                if restored.cursor == room.cursor
                    && restored.history_epoch == room.history_epoch =>
            {
                Ok(restored)
            }
            Ok(_) => Err(RoomError::ReconnectRequired),
            Err(error) => Err(error),
        };
        match restored {
            Ok(restored) => {
                let sessions = std::mem::take(&mut room.sessions);
                *room = Room {
                    sessions,
                    ..restored
                };
                Ok(())
            }
            Err(error) => {
                invalidate_room(room, ErrorCode::StorageUnavailable);
                Err(error)
            }
        }
    }

    pub async fn submit_update(
        &self,
        connection: &RoomConnection,
        update: Update,
    ) -> Result<(), RoomError> {
        if update.bytes.len() > self.config.limits.max_update_bytes as usize
            || !update.message_id.matches(&update.bytes)
        {
            return Err(RoomError::InvalidUpdate);
        }
        let membership = self
            .store
            .authorize(&connection.graph_id, &connection.account_id)
            .await?;
        require_same_membership(connection, &membership)?;
        // Refuse before admission: an import cannot be retracted, so a write
        // the log would refuse must never reach the shared document.
        membership.permits(GraphAction::Write)?;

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
            || session.membership_version != membership.version
        {
            return Err(RoomError::InvalidSession);
        }
        ServerGraph::validate_version_vector(&update.base_version_vector)
            .map_err(|_| RoomError::InvalidVersionVector)?;
        // The reconstructed size is exact at each checkpoint; between them each
        // update counts twice its encoded size, which over-approximates its
        // share of a snapshot without re-encoding the whole document.
        let estimated = room
            .checkpoint_bytes
            .saturating_add(2 * (room.tail_bytes + update.bytes.len()));
        if estimated > self.config.limits.max_decompressed_bytes as usize {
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
                invalidate_room(&mut room, ErrorCode::StorageUnavailable);
                drop(room);
                self.evict(&connection.graph_id).await;
                return Err(error.into());
            }
        };

        let server_cursor = outcome.cursor();
        if let CommitOutcome::Inserted { cursor } = outcome {
            room.cursor = cursor;
            room.tail_updates += 1;
            room.tail_bytes += update.bytes.len();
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
        if matches!(outcome, CommitOutcome::Inserted { .. }) {
            let fanout = Message::Update(update);
            let slow = room
                .sessions
                .iter()
                .filter(|(session_id, _)| *session_id != &connection.session_id)
                .filter_map(|(session_id, session)| {
                    if session.outbound.try_send(fanout.clone()).is_err() {
                        Some(session_id.clone())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            for session_id in slow {
                room.sessions.remove(&session_id);
                self.metrics.slow_consumer();
            }
            self.metrics.update_accepted();
            let graph_log_id = telemetry_id(connection.graph_id.as_str());
            let session_log_id = telemetry_id(&connection.session_id);
            tracing::info!(
                graph_id = graph_log_id,
                session_id = session_log_id,
                cursor = server_cursor,
                update_bytes = fanout_size(&fanout),
                "durable update accepted"
            );
        }
        if matches!(outcome, CommitOutcome::Inserted { .. })
            && (room.tail_updates >= self.config.checkpoint_tail_updates
                || room.tail_bytes >= CHECKPOINT_TAIL_BYTES)
        {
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
        room.checkpoint_bytes = snapshot.len();
        room.tail_updates = 0;
        room.tail_bytes = 0;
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
        if presence.payload.len() > self.config.limits.max_presence_bytes as usize
            || presence.expires_in_ms > 30_000
        {
            return Err(RoomError::InvalidSession);
        }
        let membership = self
            .store
            .authorize(&connection.graph_id, &connection.account_id)
            .await?;
        require_same_membership(connection, &membership)?;
        let mut room = connection.room.lock().await;
        if !room.valid || !room.sessions.contains_key(&connection.session_id) {
            return Err(RoomError::InvalidSession);
        }
        let message = Message::Presence(presence);
        let slow = room
            .sessions
            .iter()
            .filter(|(session_id, _)| *session_id != &connection.session_id)
            .filter_map(|(session_id, session)| {
                if session.outbound.try_send(message.clone()).is_err() {
                    Some(session_id.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for session_id in slow {
            room.sessions.remove(&session_id);
            self.metrics.slow_consumer();
        }
        Ok(())
    }

    pub async fn recheck(&self, connection: &RoomConnection) -> Result<(), RoomError> {
        match self
            .store
            .authorize(&connection.graph_id, &connection.account_id)
            .await
        {
            Ok(membership) if membership.version == connection.membership_version => Ok(()),
            Ok(_) | Err(StoreError::AccessDenied) => {
                let mut room = connection.room.lock().await;
                if let Some(session) = room.sessions.remove(&connection.session_id) {
                    let _ = session.outbound.try_send(Message::Error(ErrorMessage {
                        code: ErrorCode::MembershipRevoked,
                        recoverable: false,
                        diagnostic: "membership changed or was revoked".into(),
                    }));
                }
                Err(StoreError::AccessDenied.into())
            }
            Err(error) => Err(error.into()),
        }
    }

    pub async fn disconnect(&self, connection: &RoomConnection) {
        let mut room = connection.room.lock().await;
        room.sessions.remove(&connection.session_id);
        self.metrics.session_closed();
        let graph_log_id = telemetry_id(connection.graph_id.as_str());
        let session_log_id = telemetry_id(&connection.session_id);
        let account_log_id = telemetry_id(&connection.account_id);
        tracing::info!(
            graph_id = graph_log_id,
            session_id = session_log_id,
            account_id = account_log_id,
            "sync session closed"
        );
    }

    pub async fn evict(&self, graph_id: &GraphId) {
        let slot = self.rooms.lock().await.remove(graph_id);
        if slot.as_ref().is_some_and(|slot| slot.room.initialized()) {
            self.metrics.room_closed();
        }
    }

    pub async fn revoke_graph(&self, graph_id: &GraphId) {
        let Some(slot) = self.rooms.lock().await.remove(graph_id) else {
            return;
        };
        // Join a reconstruction already in progress so its room cannot outlive
        // deletion. An empty slot must not start loading deleted graph data.
        let Ok(room) = slot
            .room
            .get_or_try_init(|| async { Err::<_, RoomError>(StoreError::AccessDenied.into()) })
            .await
        else {
            return;
        };
        let mut room = room.lock().await;
        room.valid = false;
        for session in room.sessions.values() {
            let _ = session.outbound.try_send(Message::Error(ErrorMessage {
                code: ErrorCode::MembershipRevoked,
                recoverable: false,
                diagnostic: "graph access was revoked".into(),
            }));
        }
        room.sessions.clear();
        self.metrics.room_closed();
    }
}

fn require_same_membership(
    connection: &RoomConnection,
    membership: &Membership,
) -> Result<(), RoomError> {
    if membership.version == connection.membership_version {
        Ok(())
    } else {
        Err(StoreError::AccessDenied.into())
    }
}

fn invalidate_room(room: &mut Room, code: ErrorCode) {
    room.valid = false;
    let message = Message::ResyncRequired(ResyncRequired {
        code,
        server_cursor: room.cursor,
        history_epoch: room.history_epoch,
        diagnostic: "room was discarded; reconnect from durable state".into(),
    });
    for session in room.sessions.values() {
        let _ = session.outbound.try_send(message.clone());
    }
    room.sessions.clear();
}

fn fanout_size(message: &Message) -> usize {
    match message {
        Message::Update(update) => update.bytes.len(),
        _ => 0,
    }
}

fn telemetry_id(value: &str) -> String {
    graph_core::checksum(value.as_bytes())[..16].to_owned()
}
