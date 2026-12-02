//! Durable, authorization-aware synchronization service.

pub mod access;
pub mod identity;
pub mod metrics;
pub mod room;
pub mod store;
pub mod web;

pub use access::{GraphAction, GraphRole, GraphStatus, Membership, MembershipChange};
pub use identity::{
    AccountPatch, AccountStatus, AccountView, AuthError, IdentityService, LoginSession, PgIdentity,
    Principal, ServerRole, SessionPurpose,
};
pub use metrics::Metrics;
pub use room::{RoomConfig, RoomConnection, RoomError, RoomManager};
pub use store::{
    CommitOutcome, CreateGraphOutcome, GraphCatalog, GraphListing, GraphLoad, MembershipListing,
    MembershipStore, NewGraph, PgStore, RoomStore, Store, StoreError, UpdateLog,
};
pub use web::{AppState, router};
