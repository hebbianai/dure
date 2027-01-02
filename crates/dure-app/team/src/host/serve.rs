//! Carrying out a command and answering a query, with what the audit log
//! records of each. Whatever runs a host calls these and stores the changes
//! they return, so every store records the same things.

use super::audit::{Request, join_failed, witnessed};
use super::decide::{decide_framed, decide_from_person, decide_held};
use super::join::{HostFrame, JoinerFrame, Joining, join};
use super::query::answer_framed;
use super::{Answer, Caller, Change, Command, Effect, Host, IdSource, Query, Refusal, Reply};
use crate::conversation::PersonOrigin;
use crate::id::InviteId;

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
    served(
        host,
        caller,
        command,
        decide_framed(host, ids, caller, command, frame),
    )
}

/// Decides a command of the backend that holds its agents' secrets (#2843),
/// which alone may ask for one and say that the person gave it. Nothing a
/// client sends comes here.
pub fn serve_held_command(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
) -> Served<Reply> {
    served(
        host,
        caller,
        command,
        decide_held(host, ids, caller, command),
    )
}

/// Decides a command whose connection the backend proved came from the
/// person's verified Dure app or paired phone (#5695). Nothing in a request
/// body can set this origin.
pub fn serve_person_command(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
    origin: PersonOrigin,
) -> Served<Reply> {
    served(
        host,
        caller,
        command,
        decide_from_person(host, ids, caller, command, origin),
    )
}

fn served(
    host: &Host<'_>,
    caller: &Caller,
    command: &Command,
    decided: Result<super::Outcome, Refusal>,
) -> Served<Reply> {
    match decided {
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

/// Decides one frame of whoever holds the key of `invite`, as the transport
/// proved. A join that failed is recorded, with why (D0 5.2).
pub fn serve_join(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    invite: &InviteId,
    now_ms: i64,
    frame: &JoinerFrame,
) -> Served<HostFrame> {
    match join(host, ids, invite, now_ms, frame) {
        Ok(Joining { changes, frame }) => Served {
            answer: Ok(frame),
            changes,
            effects: Vec::new(),
        },
        Err(refusal) => Served {
            changes: join_failed(host, invite, now_ms, &refusal),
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
