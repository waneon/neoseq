//! The live synchronization WebSocket.
//!
//! This module owns the transport: the upgrade, the hello handshake, framing,
//! per-session rate limits, and translating room failures into protocol
//! errors. Graph state and membership checks belong to the room.

use super::{AppState, authz};
use crate::{
    identity::SessionPurpose,
    room::{RoomConnection, RoomError},
    store::StoreError,
};
use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message as WsMessage, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{Sink, SinkExt, StreamExt};
use std::time::{Duration, Instant};
use sync_protocol::{
    ErrorCode, ErrorMessage, Hello, Message, PROTOCOL_VERSION, SUBPROTOCOL, decode, encode,
    validate_message,
};
use tokio::{
    sync::OwnedSemaphorePermit,
    time::{interval, timeout},
};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const UPDATES_PER_SECOND: u32 = 100;
const PRESENCE_PER_SECOND: u32 = 20;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/sync", get(upgrade))
}

/// Requires a client session before upgrading; the credential is verified
/// but never logged or kept beyond the session's periodic re-verification.
async fn upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(token) = authz::websocket_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(error) = authz::authenticate(&state, &token, Some(SessionPurpose::Client)).await {
        return error.into_response();
    }
    let Ok(permit) = state.connections.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let max_frame = state.rooms.limits().max_frame_bytes as usize;
    upgrade
        .protocols([SUBPROTOCOL])
        .max_message_size(max_frame)
        .max_frame_size(max_frame)
        .on_upgrade(move |socket| session(socket, state, token, permit))
        .into_response()
}

async fn session(
    mut socket: WebSocket,
    state: AppState,
    token: String,
    _permit: OwnedSemaphorePermit,
) {
    let Ok(principal) = authz::authenticate(&state, &token, Some(SessionPurpose::Client)).await
    else {
        return;
    };
    let hello = match timeout(HELLO_TIMEOUT, receive_hello(&mut socket, &state)).await {
        Ok(Ok(hello)) => hello,
        Ok(Err(message)) => {
            let _ = send_message(&mut socket, &state, &message).await;
            return;
        }
        Err(_) => {
            let message = error_message(ErrorCode::InvalidMessage, false, "hello timeout");
            let _ = send_message(&mut socket, &state, &message).await;
            return;
        }
    };

    let opened = match state
        .rooms
        .open_with_base_status(
            &hello.graph_id,
            &hello.session_id,
            &principal.id,
            hello.history_epoch,
            &hello.version_vector,
            hello.has_server_base,
        )
        .await
    {
        Ok(opened) => opened,
        Err(error) => {
            let _ = send_message(&mut socket, &state, &room_error_message(&error)).await;
            return;
        }
    };
    if send_message(&mut socket, &state, &Message::Welcome(opened.welcome))
        .await
        .is_err()
    {
        state.rooms.disconnect(&opened.connection).await;
        return;
    }

    run_session(socket, state, opened.connection, token).await;
}

/// Reads the first frame, which must be a valid hello for the exact protocol
/// and document schema this server speaks.
async fn receive_hello(socket: &mut WebSocket, state: &AppState) -> Result<Hello, Message> {
    let frame = match socket.recv().await {
        Some(Ok(WsMessage::Binary(frame))) => frame,
        _ => {
            return Err(error_message(
                ErrorCode::InvalidMessage,
                false,
                "first message must be a binary hello",
            ));
        }
    };
    let message = decode_frame(state, &frame).map_err(|error| {
        state.metrics.frame_rejected();
        error_message(error.code, false, error.diagnostic)
    })?;
    let Message::Hello(hello) = message else {
        return Err(error_message(
            ErrorCode::InvalidMessage,
            false,
            "first message must be hello",
        ));
    };
    if hello.protocol != PROTOCOL_VERSION {
        return Err(error_message(
            ErrorCode::UnsupportedProtocol,
            false,
            "unsupported protocol version",
        ));
    }
    if hello.schema != graph_core::SCHEMA_VERSION as u16 {
        return Err(error_message(
            ErrorCode::UnsupportedSchema,
            false,
            "unsupported graph schema",
        ));
    }
    Ok(hello)
}

fn decode_frame(state: &AppState, frame: &[u8]) -> Result<Message, sync_protocol::ProtocolError> {
    let limits = state.rooms.limits();
    let message = decode(frame, limits.max_frame_bytes as usize)?;
    validate_message(&message, limits)?;
    Ok(message)
}

/// Counts messages in fixed one-second windows.
struct RateLimit {
    per_second: u32,
    window: Instant,
    count: u32,
}

impl RateLimit {
    fn new(per_second: u32) -> Self {
        Self {
            per_second,
            window: Instant::now(),
            count: 0,
        }
    }

    fn admit(&mut self) -> Result<(), RoomError> {
        if self.window.elapsed() >= Duration::from_secs(1) {
            self.window = Instant::now();
            self.count = 0;
        }
        self.count += 1;
        if self.count > self.per_second {
            Err(RoomError::LimitReached)
        } else {
            Ok(())
        }
    }
}

async fn run_session(
    socket: WebSocket,
    state: AppState,
    mut connection: RoomConnection,
    token: String,
) {
    let mut outbound = connection.take_outbound();
    let (mut sink, mut stream) = socket.split();
    let mut membership_tick = interval(state.membership_recheck);
    let mut shutdown = state.shutdown.subscribe();
    membership_tick.tick().await;
    let mut updates = RateLimit::new(UPDATES_PER_SECOND);
    let mut presence = RateLimit::new(PRESENCE_PER_SECOND);

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            outgoing = outbound.recv() => {
                let Some(message) = outgoing else { break };
                if send_message(&mut sink, &state, &message).await.is_err() {
                    break;
                }
            }
            incoming = stream.next() => {
                let Some(Ok(incoming)) = incoming else { break };
                let WsMessage::Binary(frame) = incoming else {
                    if matches!(incoming, WsMessage::Close(_)) { break; }
                    continue;
                };
                let message = match decode_frame(&state, &frame) {
                    Ok(message) => message,
                    Err(error) => {
                        state.metrics.frame_rejected();
                        let message = error_message(error.code, true, error.diagnostic);
                        if send_message(&mut sink, &state, &message).await.is_err() { break; }
                        continue;
                    }
                };
                let result = match message {
                    Message::Heartbeat { nonce } => {
                        if send_message(&mut sink, &state, &Message::Heartbeat { nonce }).await.is_err() {
                            break;
                        }
                        Ok(())
                    }
                    Message::Update(update) => match updates.admit() {
                        Ok(()) => state.rooms.submit_update(&connection, update).await,
                        Err(error) => Err(error),
                    },
                    Message::Presence(message) => match presence.admit() {
                        Ok(()) => state.rooms.relay_presence(&connection, message).await,
                        Err(error) => Err(error),
                    },
                    _ => Err(RoomError::InvalidSession),
                };
                if let Err(error) = result {
                    if send_message(&mut sink, &state, &room_error_message(&error)).await.is_err() {
                        break;
                    }
                    if ends_session(&error) {
                        break;
                    }
                }
            }
            _ = membership_tick.tick() => {
                if authz::authenticate(&state, &token, Some(SessionPurpose::Client)).await.is_err() {
                    break;
                }
                if let Err(error) = state.rooms.recheck(&connection).await {
                    let _ = send_message(&mut sink, &state, &room_error_message(&error)).await;
                    break;
                }
            }
        }
    }
    state.rooms.disconnect(&connection).await;
}

/// Failures after which the session cannot continue on this connection.
fn ends_session(error: &RoomError) -> bool {
    matches!(
        error,
        RoomError::Store(StoreError::AccessDenied)
            | RoomError::ReconnectRequired
            | RoomError::StaleHistory
            | RoomError::SlowConsumer
            // A rejection costs the room a durable reload.
            | RoomError::InvalidUpdate
    )
}

async fn send_message<S>(sink: &mut S, state: &AppState, message: &Message) -> Result<(), ()>
where
    S: Sink<WsMessage> + Unpin,
{
    let frame = encode(message, state.rooms.limits().max_frame_bytes as usize).map_err(|_| ())?;
    timeout(SEND_TIMEOUT, sink.send(WsMessage::Binary(frame.into())))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

fn error_message(code: ErrorCode, recoverable: bool, diagnostic: &str) -> Message {
    Message::Error(ErrorMessage {
        code,
        recoverable,
        diagnostic: diagnostic.to_owned(),
    })
}

fn room_error_message(error: &RoomError) -> Message {
    let (code, recoverable, diagnostic) = match error {
        RoomError::Store(StoreError::AccessDenied) => {
            (ErrorCode::AccessDenied, false, "graph access denied")
        }
        RoomError::Store(StoreError::ReadOnly) => {
            (ErrorCode::AccessDenied, false, "graph is read-only")
        }
        RoomError::Store(StoreError::QuotaExceeded) => (
            ErrorCode::GraphLimitExceeded,
            false,
            "graph byte quota exceeded",
        ),
        RoomError::Store(StoreError::InvalidUpdateIdentity) => (
            ErrorCode::InvalidUpdate,
            false,
            "update content id is invalid",
        ),
        RoomError::Store(StoreError::StaleHistory) | RoomError::StaleHistory => (
            ErrorCode::StaleHistory,
            true,
            "client history epoch is stale",
        ),
        RoomError::Store(
            StoreError::InvalidMembershipRole
            | StoreError::GraphAlreadyExists
            | StoreError::SchemaMismatch { .. }
            | StoreError::Corrupt(_)
            | StoreError::Unavailable(_)
            | StoreError::Database(_),
        ) => (
            ErrorCode::StorageUnavailable,
            true,
            "durable storage is unavailable",
        ),
        RoomError::InvalidSession => (ErrorCode::InvalidMessage, false, "invalid session metadata"),
        RoomError::InvalidVersionVector | RoomError::InvalidUpdate => (
            ErrorCode::InvalidUpdate,
            true,
            "invalid CRDT synchronization data",
        ),
        RoomError::UnsupportedSchema => (
            ErrorCode::UnsupportedSchema,
            false,
            "graph schema is unsupported",
        ),
        RoomError::LimitReached => (ErrorCode::RateLimited, true, "service limit reached"),
        RoomError::SlowConsumer => (ErrorCode::SlowConsumer, true, "session queue is full"),
        RoomError::ReconnectRequired => (
            ErrorCode::Internal,
            true,
            "reconnect from durable graph state",
        ),
    };
    error_message(code, recoverable, diagnostic)
}
