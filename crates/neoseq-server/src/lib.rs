//! Durable, authorization-aware synchronization service.

pub mod access;
mod api;
pub mod identity;
pub mod metrics;
pub mod room;
pub mod store;

pub use access::{GraphAction, GraphRole, GraphStatus, Membership, MembershipChange};
pub use api::{AppState, router};
pub use identity::{
    AccountDirectory, AccountPatch, AccountStatus, AccountView, AuthError, IdentityService,
    LoginSession, PgIdentity, Principal, ServerRole, SessionAuthority, SessionPurpose,
};
pub use metrics::Metrics;
pub use room::{RoomConfig, RoomConnection, RoomError, RoomManager};
pub use store::{
    CommitOutcome, CreateGraphOutcome, GraphCatalog, GraphListing, GraphLoad, MembershipListing,
    MembershipStore, NewGraph, PgStore, RoomStore, Store, StoreError, UpdateLog,
};
