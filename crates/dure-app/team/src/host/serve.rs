//! Carrying out a command and answering a query, with what the audit log
//! records of each. Whatever runs a host calls these and stores the changes
//! they return, so every store records the same things.

use super::audit::{Request, witnessed};
use super::decide::decide_framed;
use super::query::answer_framed;
use super::{Answer, Caller, Change, Command, Effect, Host, IdSource, Query, Refusal, Reply};

/// What one request comes to: the answer, the changes to store with it, and
/// what to do once they are stored. A refused command and a query change
/// nothing but the audit log, and have nothing to do.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Served<T> {
    pub answer: Result<T, Refusal>,
    pub changes: Vec<Change>,
    pub effects: Vec<Effect>,
}

/// Decides one command. What it changed is recorded with the change; that
/// it was refused is recorded on its own.
pub fn serve_command(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
) -> Served<Reply> {
    serve_framed_command(host, ids, caller, command, &[])
}

/// Decides one command a member's frame carried, which relies on `frame`
/// besides what the command is ([`Host::speaks`]).
pub fn serve_framed_command(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
    frame: &[String],
) -> Served<Reply> {
    match decide_framed(host, ids, caller, command, frame) {
        Ok(outcome) => Served {
            answer: Ok(outcome.reply),
            changes: outcome.changes,
            effects: outcome.effects,
        },
        Err(refusal) => Served {
            changes: witnessed(host, caller, Request::Command(command), Some(&refusal)),
            answer: Err(refusal),
            effects: Vec::new(),
        },
    }
}

/// Answers one query, and records that it was asked.
pub fn serve_query(host: &Host<'_>, caller: &Caller, query: &Query) -> Served<Answer> {
    serve_framed_query(host, caller, query, &[])
}

/// Answers one query a member's frame carried, which relies on `frame`
/// besides what the query is ([`Host::speaks`]), and records that it was
/// asked.
pub fn serve_framed_query(
    host: &Host<'_>,
    caller: &Caller,
    query: &Query,
    frame: &[String],
) -> Served<Answer> {
    let answer = answer_framed(host, caller, query, frame);
    let changes = witnessed(host, caller, Request::Query(query), answer.as_ref().err());
    Served {
        answer,
        changes,
        effects: Vec::new(),
    }
}
