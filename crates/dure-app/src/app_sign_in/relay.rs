//! A connection's grants and one request at a time on its desktop's stream.
//! The desktop never supplies a credential or accepts a service method here.

use super::ConnectionId;
use crate::ProjectIdV1;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const REGISTER: &str = "apps.relay";
pub const CAPABILITY: &str = "apps.relay.v1";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub connection_id: ConnectionId,
    pub account: String,
    pub projects: BTreeSet<ProjectIdV1>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub schema_version: u16,
    pub grants: Vec<Grant>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Query {
    pub connection_id: ConnectionId,
    pub project_id: ProjectIdV1,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Read(String),
    Search(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thread {
    pub id: String,
    pub subject: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Answer {
    Unavailable,
    Text(String),
    Threads(Vec<Thread>),
}
