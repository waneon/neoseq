//! Disposable in-memory graph rooms.
//!
//! [`RoomManager`] owns room lifecycle: single-flight reconstruction from the
//! durable log, restoration after a rejected import, eviction, and revocation.
//! The session operations a connection performs live in `sessions`, and one
//! room's live state in `live`. Wire framing and protocol errors belong to the
//! API's sync module, not here.

mod live;
mod sessions;

use crate::{
    metrics::Metrics,
    store::{RoomStore, StoreError},
};
use domain::GraphId;
use live::Room;
use std::{collections::HashMap, sync::Arc};
use sync_protocol::{ErrorCode, Limits, Message, Welcome};
use thiserror::Error;
use tokio::sync::{Mutex, OnceCell, mpsc};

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
    store: Arc<dyn RoomStore>,
    config: RoomConfig,
    metrics: Arc<Metrics>,
    rooms: Mutex<HashMap<GraphId, Arc<RoomSlot>>>,
}

impl RoomManager {
    pub fn new(store: Arc<dyn RoomStore>, config: RoomConfig, metrics: Arc<Metrics>) -> Self {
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

    /// Returns the graph's room, reconstructing it at most once concurrently.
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

    async fn load_room(&self, graph_id: &GraphId) -> Result<Room, RoomError> {
        let durable = self.store.load_graph(graph_id).await?;
        Room::from_durable(graph_id, durable, self.config.limits)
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
                room.invalidate(ErrorCode::StorageUnavailable);
                Err(error)
            }
        }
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
        room.lock().await.revoke();
        self.metrics.room_closed();
    }
}

/// Logs identify graphs, sessions, and accounts by a short digest, never by
/// the raw value.
fn telemetry_id(value: &str) -> String {
    graph_core::checksum(value.as_bytes())[..16].to_owned()
}
