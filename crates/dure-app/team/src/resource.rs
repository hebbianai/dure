//! Where a thing lives and what it is.

use serde::{Deserialize, Serialize};

use crate::id::{HomeId, OrgId, ResourceId, ResourceKind};

/// The one boundary nothing crosses. An organization holds what its members
/// share. A home holds what one person runs on one backend: their sessions,
/// agents, projects and accounts.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "in", content = "id", rename_all = "snake_case")]
pub enum Scope {
    Organization(OrgId),
    Home(HomeId),
}

impl Scope {
    pub fn kind(&self) -> ScopeKind {
        match self {
            Self::Organization(_) => ScopeKind::Organization,
            Self::Home(_) => ScopeKind::Home,
        }
    }
}

/// Which sort of scope a resource kind belongs to.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Organization,
    Home,
}

/// One resource: its scope, its kind and its id inside both.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceRef {
    pub scope: Scope,
    pub kind: ResourceKind,
    pub id: ResourceId,
}

impl ResourceRef {
    pub fn new(scope: Scope, kind: ResourceKind, id: ResourceId) -> Self {
        Self { scope, kind, id }
    }
}
