//! HTTP and WebSocket API.
//!
//! Each resource has its own route module. Handlers declare who may call them
//! through the extractors in [`authz`], map failures through [`error`], and
//! leave storage and policy decisions to the store and [`crate::access`].

mod accounts;
mod authz;
mod checkpoints;
mod error;
mod graphs;
mod health;
mod memberships;
mod session;
mod sync;

use crate::{
    identity::IdentityService,
    metrics::Metrics,
    room::{RoomConfig, RoomManager},
    store::{RoomStore, Store},
};
use axum::{
    Router,
    http::{Method, header},
};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Semaphore, watch};
use tower_http::cors::{Any, CorsLayer};

#[derive(Clone)]
pub struct AppState {
    rooms: Arc<RoomManager>,
    store: Arc<dyn Store>,
    identity: Arc<dyn IdentityService>,
    pub metrics: Arc<Metrics>,
    connections: Arc<Semaphore>,
    membership_recheck: Duration,
    shutdown: watch::Sender<bool>,
}

impl AppState {
    /// Composes HTTP administration and live rooms from one backend instance so
    /// both paths necessarily observe the same durable graph state.
    pub fn new(
        store: Arc<dyn Store>,
        identity: Arc<dyn IdentityService>,
        metrics: Arc<Metrics>,
        room_config: RoomConfig,
        max_connections: usize,
        membership_recheck: Duration,
    ) -> Self {
        let room_store: Arc<dyn RoomStore> = store.clone();
        Self {
            rooms: Arc::new(RoomManager::new(room_store, room_config, metrics.clone())),
            store,
            identity,
            metrics,
            connections: Arc::new(Semaphore::new(max_connections)),
            membership_recheck,
            shutdown: watch::channel(false).0,
        }
    }

    pub fn shutdown_handle(&self) -> watch::Sender<bool> {
        self.shutdown.clone()
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .merge(health::routes())
        .merge(session::routes())
        .merge(accounts::routes())
        .merge(sync::routes())
        .merge(graphs::routes())
        .merge(checkpoints::routes())
        .merge(memberships::routes())
        // The client can deliberately connect to repositories on other HTTPS
        // origins. API authentication is bearer-only (never ambient cookies),
        // so allowing browser origins does not confer account authority.
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::PUT,
                    Method::PATCH,
                    Method::DELETE,
                ])
                .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
                .expose_headers(checkpoints::exposed_headers()),
        )
        .with_state(state)
}
