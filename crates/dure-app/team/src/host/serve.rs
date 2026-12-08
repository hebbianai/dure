//! Carrying out a command and answering a query, with what the audit log
//! records of each. Whatever runs a host calls these and stores the changes
//! they return, so every store records the same things.

use super::audit::{Request, witnessed};
use super::{
    Answer, Caller, Change, Command, Host, IdSource, Query, Refusal, Reply, answer, decide,
};

/// What one request comes to: the answer, and the changes to store with it.
/// A refused command and a query change nothing but the audit log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Served<T> {
    pub answer: Result<T, Refusal>,
    pub changes: Vec<Change>,
}

/// Decides one command. What it changed is recorded with the change; that
/// it was refused is recorded on its own.
pub fn serve_command(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
) -> Served<Reply> {
    match decide(host, ids, caller, command) {
        Ok(outcome) => Served {
            answer: Ok(outcome.reply),
            changes: outcome.changes,
        },
        Err(refusal) => Served {
            changes: witnessed(host, caller, Request::Command(command), Some(&refusal)),
            answer: Err(refusal),
        },
    }
}

/// Answers one query, and records that it was asked.
pub fn serve_query(host: &Host<'_>, caller: &Caller, query: &Query) -> Served<Answer> {
    let answer = answer(host, caller, query);
    let changes = witnessed(host, caller, Request::Query(query), answer.as_ref().err());
    Served { answer, changes }
}
