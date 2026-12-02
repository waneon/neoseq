//! Graph authorization policy.
//!
//! Every rule about what a graph membership permits is decided here. Storage
//! enforces these rules inside its transactions, rooms enforce them before
//! touching live state, and HTTP handlers declare them through extractors, but
//! none of them restate a rule of their own.

use crate::store::StoreError;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphStatus {
    Active,
    ReadOnly,
}

impl GraphStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::ReadOnly => "read_only",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "read_only" => Some(Self::ReadOnly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphRole {
    Owner,
    Editor,
    Viewer,
}

impl GraphRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "owner" => Some(Self::Owner),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    /// Owner membership is established only when a graph is created, so it is
    /// never granted afterwards.
    pub const fn is_grantable(self) -> bool {
        !matches!(self, Self::Owner)
    }
}

/// An account's current, unrevoked membership in one graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub role: GraphRole,
    pub status: GraphStatus,
    pub version: u64,
    pub schema_version: u32,
}

impl Membership {
    pub fn permits(&self, action: GraphAction) -> Result<(), StoreError> {
        action.check(self.role, self.status)
    }
}

/// What a member asks to do with a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphAction {
    /// Open a live session, download a checkpoint, or relay presence.
    Read,
    /// Commit an update to the durable log.
    Write,
    /// Delete the graph or list and change its memberships.
    Administer,
}

impl GraphAction {
    /// Decides whether a membership with `role` on a graph in `status` may
    /// perform this action. A missing membership is denied before this point
    /// with the same error, so callers cannot tell absence from refusal.
    pub fn check(self, role: GraphRole, status: GraphStatus) -> Result<(), StoreError> {
        match self {
            Self::Read => Ok(()),
            Self::Write => match (role, status) {
                (GraphRole::Owner | GraphRole::Editor, GraphStatus::Active) => Ok(()),
                _ => Err(StoreError::ReadOnly),
            },
            Self::Administer => match role {
                GraphRole::Owner => Ok(()),
                GraphRole::Editor | GraphRole::Viewer => Err(StoreError::AccessDenied),
            },
        }
    }
}

/// A change an owner requests to another account's membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipChange {
    Grant(GraphRole),
    Revoke,
}

impl MembershipChange {
    /// Checks the change against the target's current active role. The owner
    /// membership never changes, and revoking requires an active membership.
    pub fn check(self, current: Option<GraphRole>) -> Result<(), StoreError> {
        if current == Some(GraphRole::Owner) {
            return Err(StoreError::InvalidMembershipRole);
        }
        match self {
            Self::Grant(role) if !role.is_grantable() => Err(StoreError::InvalidMembershipRole),
            Self::Grant(_) => Ok(()),
            Self::Revoke if current.is_none() => Err(StoreError::AccessDenied),
            Self::Revoke => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_enums_share_database_and_json_names() {
        assert_eq!(GraphRole::parse("owner"), Some(GraphRole::Owner));
        assert_eq!(GraphStatus::parse("read_only"), Some(GraphStatus::ReadOnly));
        assert_eq!(
            serde_json::to_string(&GraphRole::Editor).unwrap(),
            "\"editor\""
        );
        assert_eq!(
            serde_json::to_string(&GraphStatus::ReadOnly).unwrap(),
            "\"read_only\""
        );
    }

    #[test]
    fn only_active_owners_and_editors_write() {
        use GraphRole::*;
        use GraphStatus::*;
        for role in [Owner, Editor] {
            assert!(GraphAction::Write.check(role, Active).is_ok());
            assert!(matches!(
                GraphAction::Write.check(role, ReadOnly),
                Err(StoreError::ReadOnly)
            ));
        }
        assert!(matches!(
            GraphAction::Write.check(Viewer, Active),
            Err(StoreError::ReadOnly)
        ));
        for role in [Owner, Editor, Viewer] {
            assert!(GraphAction::Read.check(role, ReadOnly).is_ok());
        }
    }

    #[test]
    fn only_owners_administer() {
        assert!(
            GraphAction::Administer
                .check(GraphRole::Owner, GraphStatus::ReadOnly)
                .is_ok()
        );
        for role in [GraphRole::Editor, GraphRole::Viewer] {
            assert!(matches!(
                GraphAction::Administer.check(role, GraphStatus::Active),
                Err(StoreError::AccessDenied)
            ));
        }
    }

    #[test]
    fn owner_membership_never_changes() {
        use MembershipChange::*;
        assert!(matches!(
            Grant(GraphRole::Owner).check(None),
            Err(StoreError::InvalidMembershipRole)
        ));
        assert!(matches!(
            Grant(GraphRole::Editor).check(Some(GraphRole::Owner)),
            Err(StoreError::InvalidMembershipRole)
        ));
        assert!(matches!(
            Revoke.check(Some(GraphRole::Owner)),
            Err(StoreError::InvalidMembershipRole)
        ));
        assert!(matches!(Revoke.check(None), Err(StoreError::AccessDenied)));
        assert!(
            Grant(GraphRole::Viewer)
                .check(Some(GraphRole::Editor))
                .is_ok()
        );
        assert!(Revoke.check(Some(GraphRole::Viewer)).is_ok());
    }
}
