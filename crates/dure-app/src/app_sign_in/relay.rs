//! A connection's grants and one request at a time on its desktop's stream.
//! The desktop never supplies a credential or accepts a service method here.

use super::ConnectionId;
use crate::ProjectIdV1;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const REGISTER: &str = "apps.relay";
pub const CAPABILITY: &str = "apps.relay.v1";

/// The backend's durable home and the registered folder and repository.
/// Profile names, process generations and slugs alone may all be reused.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    pub id: ProjectIdV1,
    pub scope_id: String,
    pub root_id: String,
    pub repository_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub connection_id: ConnectionId,
    pub account: String,
    pub projects: BTreeSet<Project>,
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
    pub project: Project,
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
    pub sender: String,
    pub date: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub sender: String,
    pub date: String,
    pub text: String,
}

pub const MAX_MESSAGES: usize = 100;
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;
pub const MAX_HEADER_BYTES: usize = 4096;
pub const MAX_THREADS: usize = 20;

/// Headers and text share the thread's original byte allowance.
pub fn messages_fit(messages: &[Message]) -> bool {
    messages.len() <= MAX_MESSAGES
        && messages.iter().all(|message| {
            message.sender.len() <= MAX_HEADER_BYTES && message.date.len() <= MAX_HEADER_BYTES
        })
        && messages
            .iter()
            .map(|message| message.sender.len() + message.date.len() + message.text.len())
            .sum::<usize>()
            <= MAX_MESSAGE_BYTES
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Answer {
    Unavailable,
    Retry,
    TooLong,
    Messages(Vec<Message>),
    Threads(Vec<Thread>),
}
