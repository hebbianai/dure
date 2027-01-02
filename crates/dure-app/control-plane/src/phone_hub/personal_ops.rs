//! The local operations on this backend's personal workspace (#2651), the
//! subsystem's one capability, `team.v1`:
//!
//! - `team.status`: whether the workspace is on, which it is, and the
//!   features it offers by the core's names.
//! - `team.personal_query` and `team.personal_command`: one query or command
//!   of the core's, as its person's or as one of this backend's agents'.
//! - `team.personal_watch`: what the person may see of what it logged after
//!   a cursor, waiting a few seconds for something to come.
//! - `team.personal_open`: the person's direct conversation with one agent
//!   ([`super::personal_direct`]). The list of them is the core's `recent`
//!   read, through `team.personal_query`.
//! - `team.personal_upload` and `team.personal_file`: a file's bytes, in
//!   and out ([`super::personal_files`]).
//!
//! They are served by the backend that holds the phone hub's host lock, as
//! the hosted organizations are, and reach nothing of those: the team link,
//! the team switch and the hosted list never see the personal workspace, and
//! these operations never see a hosted organization.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AgentIdV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore as _, DomainStore as _,
};
use dure_team::conversation::Message;
use dure_team::frame::Cursor;
use dure_team::home::HomeRefusal;
use dure_team::host::feature::MESSAGES_REPLACE;
use dure_team::host::{Answer, Command, PERSONAL_FEATURES, Query, Refusal, Reply};
use dure_team::id::{AgentRef, HomeId};
use dure_team_sqlite::StoreError;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{PhoneHubService, personal_direct, personal_files};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::backend_log::event::WorkStep;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::team::{Decided, Opened, PersonalError, PersonalWorkspace, Who, record_work_failed};
use crate::{BackendDispatchError, ServiceState};

pub(crate) const STATUS: &str = "team.status";
pub(crate) const QUERY: &str = "team.personal_query";
pub(crate) const COMMAND: &str = "team.personal_command";
pub(crate) const WATCH: &str = "team.personal_watch";

pub(crate) const OPERATIONS: [&str; 7] = [
    STATUS,
    QUERY,
    COMMAND,
    WATCH,
    personal_direct::OPEN,
    personal_files::UPLOAD,
    personal_files::FILE,
];

/// What `team.status` lists, beside the core's features, while this backend
/// keeps what its agents say to the person (#2651).
pub(crate) const KEPT_NOTICES: &str = "kept_notices.v1";

/// The longest a watch waits for something to be logged before it answers
/// that nothing was: well within a client's 10 s for a request.
const WATCH_WAIT: Duration = Duration::from_secs(6);
/// How often one request reads on for the rows that discarded starts leave out.
const MAX_REFILLS: usize = 8;

pub(crate) async fn dispatch(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    dispatch_from_connection(state, operation, body, false).await
}

/// Dispatches a personal-workspace operation arriving on a local socket where
/// `verified_desktop` was decided from the connection itself via
/// `check_local_desktop_peer` (never from the request body, #5695).
pub(crate) async fn dispatch_from_connection(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    verified_desktop: bool,
) -> Result<Value, BackendDispatchError> {
    match operation {
        STATUS => {
            parse::<StatusRequest>(body)?;
            let workspace = state.phone_hub.personal().await?;
            Ok(status(&workspace).await)
        }
        _ => {
            let origin = verified_desktop.then_some(dure_team::conversation::PersonOrigin::App);
            serve(state, None, origin, operation, body).await
        }
    }
}

/// Serves an operation on the workspace: on `given`, for a phone's request,
/// which must not wait for the hub, since the hub may be waiting for its phones
/// to be let go. Without it, on the one this backend hosts now. `origin` is
/// set only from the connection itself (`App` from a verified desktop peer,
/// `Phone` from a paired phone).
pub(super) async fn serve(
    state: &ServiceState,
    given: Option<&Arc<PersonalWorkspace>>,
    origin: Option<dure_team::conversation::PersonOrigin>,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    serve_for(state, given, None, origin, operation, body).await
}

/// Like [`serve`], naming `acting_phone` when a paired phone sent the
/// operation so settled personal alerts do not wake that phone (#5689).
pub(super) async fn serve_for(
    state: &ServiceState,
    given: Option<&Arc<PersonalWorkspace>>,
    acting_phone: Option<&str>,
    origin: Option<dure_team::conversation::PersonOrigin>,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        QUERY => {
            let request: QueryRequest = parse(body)?;
            let who = who(state, request.agent.as_ref()).await?;
            // Resolving a quote never founds a personal workspace on disk when
            // none exists yet.
            if matches!(request.query, Query::Quote { .. }) && given.is_none() {
                let Some(_) = existing(state).await? else {
                    return Ok(decided::<Answer>(
                        Decided::Refused(Refusal::UnknownQuote),
                        |answer| json!({ "schemaVersion": 1, "answer": answer }),
                    ));
                };
            }
            let (opened, home) = opened(state, given).await?;
            let personal = matches!(who, Who::Person { .. });
            let mut query = request.query;
            let mut kept = Vec::new();
            let mut refills = 0;
            let mut starts = personal_direct::Starts::new();
            let size = match &query {
                Query::Recent { limit, .. } if personal && given.is_some() => {
                    Some((*limit).clamp(1, dure_team::host::MAX_PAGE_ITEMS))
                }
                _ => None,
            };
            let asked = loop {
                let quote_id = match &query {
                    Query::Quote { id } => Some(id.clone()),
                    _ => None,
                };
                let mut asked = opened
                    .ask(&home, who.clone(), query)
                    .await
                    .map_err(personal_error)?;
                if matches!(asked, Decided::RefusedAtHome(HomeRefusal::NotRegistered))
                    && matches!(who, Who::Agent(_))
                    && let Some(id) = quote_id
                {
                    asked = opened
                        .resolve_quote_as_local_agent(&home, id)
                        .await
                        .map_err(personal_error)?;
                }
                if let Decided::Done(answer) = &mut asked {
                    if personal {
                        opened
                            .project_orders(state, &home, answer, given.is_some())
                            .await;
                    }
                    if let Answer::Quote(quote) = answer {
                        personal_direct::name_quote(state, &opened, quote).await?;
                    }
                    if let Answer::Recent(page) = answer {
                        personal_direct::name_parties(
                            state,
                            &opened,
                            page,
                            size.map(|_| &mut starts),
                        )
                        .await?;
                        if let Some(size) = size {
                            kept.append(&mut page.items);
                            // Follow the authorized cursor for exactly the missing rows.
                            // Past the bound the page stays short, with its place to go on.
                            if kept.len() < size
                                && refills < MAX_REFILLS
                                && let Some(after) = page.next.take()
                            {
                                refills += 1;
                                query = Query::Recent {
                                    kinds: page.kinds.clone(),
                                    after: Some(after),
                                    limit: size - kept.len(),
                                };
                                continue;
                            }
                            page.items = kept;
                        }
                        if personal {
                            super::personal_delivery::annotate_recent(state, &opened, page).await;
                        }
                    }
                }
                break asked;
            };
            let mut result =
                query_answer(state, &opened, given, personal, &request.reads, asked).await?;
            if !starts.is_empty()
                && let Some(items) = result
                    .pointer_mut("/answer/with/items")
                    .and_then(Value::as_array_mut)
            {
                for item in items {
                    if let Some(id) = item.pointer("/with/0/agentId").and_then(Value::as_str)
                        && let Some(start) = starts.get(id)
                    {
                        item["failedStart"] = json!(start);
                    }
                }
            }
            Ok(result)
        }
        COMMAND => {
            let request: CommandRequest = parse(body)?;
            // Minting a quote never founds a personal workspace on disk when
            // none exists yet.
            if matches!(request.command, Command::Quote { .. }) && given.is_none() {
                let speaking = speaker(state, request.agent.as_ref()).await?;
                if existing(state).await?.is_none() {
                    let result = if speaking.is_some() {
                        Decided::RefusedAtHome(HomeRefusal::NotRegistered)
                    } else {
                        Decided::Refused(Refusal::Denied(dure_team::policy::DenyReason::NoGrant))
                    };
                    return Ok(decided::<Reply>(
                        result,
                        |reply| json!({ "schemaVersion": 1, "reply": reply }),
                    ));
                }
            }
            let (opened, home) = opened(state, given).await?;
            if given.is_some() {
                check_alert_reply(&opened, &home, &request.command).await?;
            }
            let who = match speaker(state, request.agent.as_ref()).await? {
                Some(agent) => Who::Agent(agent),
                None => Who::Person {
                    present: present(state, &opened, &home, &request.command).await?,
                },
            };
            // The person's own read, from a desktop: a phone's comes with
            // its workspace given (#2968).
            let read_on_desktop = match (&who, given, &request.command) {
                (Who::Person { .. }, None, Command::MarkRead { conversation, seq }) => {
                    Some((conversation.clone(), *seq))
                }
                _ => None,
            };
            let settled_personal = match (&who, &request.command) {
                (
                    Who::Person { .. },
                    Command::MarkRead { conversation, .. }
                    | Command::Post { conversation, .. }
                    | Command::Delete { conversation, .. }
                    | Command::Moderate { conversation, .. },
                ) => Some((conversation.clone(), acting_phone)),
                (
                    Who::Agent(_),
                    Command::SetAsk { conversation, .. } | Command::Delete { conversation, .. },
                ) => Some((conversation.clone(), None)),
                _ => None,
            };
            let mut command = request.command;
            // Only this backend names the project a question is asked for,
            // from where its agent runs (#2846): an agent's own is not taken.
            if let (Who::Agent(_), Command::Post { ask: Some(ask), .. }) = (&who, &mut command) {
                ask.project = None;
            }
            if let Some(refusal) = check_cloud_post(state, &opened, &home, &who, &command).await? {
                return Ok(refusal);
            }
            let posting = match &command {
                Command::Post { conversation, .. } => Some(conversation.clone()),
                _ => None,
            };
            let editing = matches!(command, Command::Edit { .. });
            // Taken down by its author or by a moderator.
            let deleting = match &command {
                Command::Delete {
                    conversation, seq, ..
                }
                | Command::Moderate {
                    conversation, seq, ..
                } => Some((conversation.clone(), *seq)),
                _ => None,
            };
            let revising = match (&who, &command) {
                (
                    Who::Person { .. },
                    Command::Edit {
                        conversation, seq, ..
                    }
                    | Command::Delete {
                        conversation, seq, ..
                    },
                ) => Some((conversation.clone(), *seq)),
                _ => None,
            };
            let _handoff = if revising.is_some() || deleting.is_some() {
                Some(opened.handoff.lock().await)
            } else {
                None
            };
            // A formatting-only edit leaves even an uncertain launch or
            // typing attempt alone. Match the host's comparison.
            let revising = match (&command, revising) {
                (Command::Edit { body, .. }, Some((conversation, seq))) => opened
                    .authored_message(conversation.clone(), seq)
                    .await
                    .map_err(personal_error)?
                    .filter(|m| !m.body.split_whitespace().eq(body.split_whitespace()))
                    .map(|_| (conversation, seq)),
                (_, other) => other,
            };
            let launched = match &revising {
                Some((conversation, seq)) => super::personal_route::recover_handoff(
                    state,
                    &opened,
                    &home,
                    conversation,
                    *seq,
                )
                .await
                .map_err(personal_error)?,
                None => None,
            };
            let mut ran = match opened
                .run_with_launch_origin(&home, who, command, launched, origin)
                .await
            {
                Ok(ran) => ran,
                Err(error) => return Err(personal_error(error)),
            };
            if editing && let (Some((conversation, seq)), Decided::Done(_)) = (revising, &ran) {
                for delivery in opened
                    .message_deliveries(conversation, vec![seq])
                    .await
                    .map_err(personal_error)?
                {
                    super::personal_route::withdraw_previous(state, &opened, &delivery)
                        .await
                        .map_err(personal_error)?;
                }
            }
            if let (Some(conversation), Decided::Done(Reply::Posted { seq, not_delivered })) =
                (posting, &mut ran)
            {
                super::personal_delivery::posted(state, &opened, conversation, *seq, not_delivered)
                    .await;
            }
            if let (Some((conversation, seq)), Decided::Done(_)) = (deleting, &ran) {
                super::personal_delivery::deleted(state, &opened, conversation, seq).await;
            }
            if let (Some((conversation, seq)), Decided::Done(_)) = (read_on_desktop, &ran) {
                state.phone_hub.notices.read_on_desktop(&conversation, seq);
            }
            if let (Some((conversation, acted_phone)), Decided::Done(_)) = (settled_personal, &ran)
            {
                spawn_settle_personal_wakes(
                    state,
                    &opened,
                    &home,
                    Some(&conversation),
                    acted_phone,
                );
            }
            Ok(decided(
                ran,
                |reply| json!({ "schemaVersion": 1, "reply": reply }),
            ))
        }
        WATCH => {
            let request: WatchRequest = parse(body)?;
            let (opened, home) = opened(state, given).await?;
            let mut updates = state.phone_hub.personal_progress.changes();
            let invalidated_at = *updates.borrow_and_update();
            let watched = tokio::select! {
                watched = opened.watch(&home, request.cursor.clone(), request.limit, WATCH_WAIT, invalidated_at) => watched,
                // A failed optional refresh leaves the ordinary watch live.
                Ok(()) = super::personal_delivery::changed(state, &mut updates) => {
                    let mut asked = opened.ask(&home, Who::Person { present: BTreeSet::new() }, Query::Watch {
                        cursor: request.cursor,
                        limit: request.limit,
                    }).await;
                    if let Ok(Decided::Done(Answer::Watched(watched))) = &mut asked {
                        watched.gap = true;
                    }
                    asked
                }
            };
            let mut watched = watched.map_err(personal_error)?;
            if let Decided::Done(answer) = &mut watched {
                opened
                    .project_orders(state, &home, answer, given.is_some())
                    .await;
            }
            query_answer(state, &opened, given, true, &request.reads, watched).await
        }
        personal_direct::OPEN => personal_direct::dispatch(state, given, operation, body).await,
        personal_files::UPLOAD | personal_files::FILE => {
            personal_files::serve(state, given, operation, body).await
        }
        _ => Err(BackendDispatchError::terminal("team_operation_unknown")),
    }
}

/// The answer as its reader takes it. Which message replaces which goes only
/// to a client that says it reads that (#4573): any other shows each version
/// as a message of its own, as it did.
async fn query_answer(
    state: &ServiceState,
    opened: &Opened,
    given: Option<&Arc<PersonalWorkspace>>,
    personal: bool,
    reads: &[String],
    mut asked: Decided<Answer>,
) -> Result<Value, BackendDispatchError> {
    if let Decided::Done(answer) = &mut asked {
        // Check for a newer version before taking that fact off older clients' pages.
        if personal {
            suggest_replies(opened, answer).await;
        }
        if !reads.iter().any(|feature| feature == MESSAGES_REPLACE) {
            let mut versions = false;
            for message in answer.messages_mut() {
                versions |= message.replaces.take().is_some();
                message.replaced_by = None;
            }
            // It counts what is unread from the messages it is told of, and
            // one with a newer version is not. As it can't tell which, it
            // reads the counts again.
            if let Answer::Watched(watched) = answer {
                watched.gap |= versions;
            }
        }
        // The authorized answer already exists. What stands beside a message
        // never costs a reader the page or its watch.
        super::personal_delivery::annotate(state, opened, answer, Duration::from_secs(1)).await;
        if let Answer::Messages(page) = answer {
            let _ = super::personal_receipts::annotate(state, opened, page).await;
        }
    }
    let answer = decided(
        asked,
        |answer| json!({ "schemaVersion": 1, "answer": answer }),
    );
    Ok(for_reader(answer, given))
}

/// A watch can interleave conversations and edits of earlier messages.
/// Pick the newest by sequence before checking who wrote it or what it says.
async fn suggest_replies(opened: &Opened, answer: &mut Answer) {
    // A search shows where words were said, not what to answer them.
    if matches!(answer, Answer::Found(_)) {
        return;
    }
    let mut newest = BTreeMap::<_, &mut Message>::new();
    for message in answer.messages_mut() {
        if newest
            .get(&message.conversation)
            .is_none_or(|last| message.seq >= last.seq)
        {
            newest.insert(message.conversation.clone(), message);
        }
    }
    let mut candidates = Vec::new();
    for message in newest.values_mut() {
        message.choices = dure_team::choices::for_message(message, &opened.person);
        if !message.choices.is_empty() {
            candidates.push((
                message.conversation.clone(),
                message.author.clone(),
                message.seq,
            ));
        }
    }
    let direct = opened.direct_to_person(candidates).await;
    for (place, message) in newest {
        if !direct.contains(&place) {
            message.choices.clear();
        }
    }
}

/// A Work post is durable before its deliveries are planned. All cloud
/// members must already know a detail for it to be exempt.
async fn check_cloud_post(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    who: &Who,
    command: &Command,
) -> Result<Option<Value>, BackendDispatchError> {
    if let Command::Post {
        conversation,
        client_id,
        body,
        ..
    } = command
    {
        let mut after = None;
        let mut cloud = Vec::new();
        loop {
            let query = Query::ChannelMembers {
                conversation: conversation.clone(),
                after,
                limit: 64,
            };
            let answer = opened
                .ask(home, who.clone(), query)
                .await
                .map_err(personal_error)?;
            let Decided::Done(Answer::ChannelMembers(page)) = answer else {
                // Preserve the workspace's own refusal, including an agent
                // speaking before it was registered or for a stale delivery.
                return Ok(Some(decided(answer, |_| {
                    unreachable!("channel members query")
                })));
            };
            for member in page.members {
                if let Some(agent) = opened
                    .agent_of(home, &member.principal)
                    .await
                    .map_err(personal_error)?
                    && let Ok(id) = AgentIdV1::new(agent.as_str())
                    && state
                        .store
                        .agent_runs_in_cloud(&id)
                        .await
                        .map_err(|_| BackendDispatchError::terminal("team_storage_failed"))?
                {
                    cloud.push(id);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        // A post that is already kept is answered as it was: its first answer
        // can be lost, and nothing new goes out.
        let person = matches!(who, Who::Person { .. });
        let kept = person
            && !cloud.is_empty()
            && opened
                .posted_by_person(client_id.clone())
                .await
                .map_err(personal_error)?;
        if !cloud.is_empty() && !kept {
            crate::cloud_task::later::post(
                state,
                &cloud,
                conversation.as_str(),
                client_id.as_str(),
                body,
                person,
            )
            .await?;
        }
    }
    Ok(None)
}

/// The phone names a notification reply `alert-<seq>-<time>` (push.rs).
/// Its read cursor can move on a retry. Check the original message before
/// handing any words to the posting or delivery path, even for a closed card.
async fn check_alert_reply(
    opened: &Opened,
    home: &HomeId,
    command: &Command,
) -> Result<(), BackendDispatchError> {
    let Command::Post {
        conversation,
        client_id,
        ..
    } = command
    else {
        return Ok(());
    };
    let Some(id) = client_id.as_str().strip_prefix("alert-") else {
        return Ok(());
    };
    let invalid = || BackendDispatchError::terminal("team_request_invalid");
    let seq = id
        .split_once('-')
        .and_then(|(seq, _)| seq.parse::<u64>().ok())
        .ok_or_else(invalid)?;
    let query = Query::Messages {
        conversation: conversation.clone(),
        range: dure_team::conversation::Range::After(seq.checked_sub(1).ok_or_else(invalid)?),
        limit: 1,
    };
    let person = Who::Person {
        present: BTreeSet::new(),
    };
    let Decided::Done(Answer::Messages(page)) = opened
        .ask(home, person, query)
        .await
        .map_err(personal_error)?
    else {
        return Err(invalid());
    };
    let message = page
        .messages
        .first()
        .filter(|it| it.seq == seq && it.deleted_at_ms.is_none())
        .ok_or_else(invalid)?;
    if matches!(
        message
            .ask
            .as_ref()
            .and_then(|ask| ask.question.response.as_ref()),
        Some(dure_team::ask::AskResponse::Secret { .. })
    ) {
        return Err(invalid());
    }
    Ok(())
}

impl PhoneHubService {
    pub(crate) async fn personal_route_wake(
        &self,
    ) -> Result<Arc<tokio::sync::Notify>, BackendDispatchError> {
        Ok(self.personal().await?.route_wake())
    }

    async fn personal(&self) -> Result<Arc<PersonalWorkspace>, BackendDispatchError> {
        let hosting = self.hosting.lock().await;
        let hosting = hosting.as_ref().ok_or_else(not_hosted)?;
        Ok(Arc::clone(&hosting.personal))
    }
}

/// What this backend offers of the workspace, to the desktop and to its
/// phones: all of the core's features there, and [`KEPT_NOTICES`]. A
/// phone is offered the person's messages only when both are here. While
/// it serves [`super::personal_secret`], it names that too: the desktop
/// draws the card's Give for it.
pub(super) fn features() -> Vec<&'static str> {
    let mut features = PERSONAL_FEATURES.to_vec();
    features.push(KEPT_NOTICES);
    if super::personal_secret::served() {
        features.extend([
            super::personal_secret::CAPABILITY,
            super::personal_secret::RELEASE_ONCE,
            super::personal_secret::SEND_FIRST,
            super::personal_secret::UNTIL,
            super::personal_secret::SEND_FIRST_UNTIL,
            super::personal_secret::KEPT,
            dure_backend_client::SERVER_KEPT,
        ]);
    }
    features
}

/// Whether an older app shows its Channels tab, and which organization the
/// workspace is and who its person is there, once it was founded. Older apps
/// require `on`; where it is true they need the workspace too, so it is
/// founded then. Its features are [`features`]: a client asks for no more.
async fn status(workspace: &PersonalWorkspace) -> Value {
    let opened = if workspace.on {
        workspace.opened().await.map(Some)
    } else {
        workspace.opened_if_kept().await
    };
    let mut personal = match opened {
        Ok(Some(opened)) => json!({
            "organizationId": opened.organization,
            "person": opened.person,
        }),
        Ok(None) => json!({}),
        Err(error) => json!({ "unavailable": error.to_string() }),
    };
    personal["on"] = json!(workspace.on);
    personal["features"] = json!(features());
    json!({ "schemaVersion": 1, "personal": personal, "unsaved": false })
}

/// The workspace, open, and this backend as the home of its agents.
pub(crate) async fn opened(
    state: &ServiceState,
    given: Option<&Arc<PersonalWorkspace>>,
) -> Result<(Opened, HomeId), BackendDispatchError> {
    let home = home_of(state)?;
    let workspace = match given {
        Some(workspace) => Arc::clone(workspace),
        None => state.phone_hub.personal().await?,
    };
    let opened = workspace.opened().await.map_err(personal_error)?;
    Ok((opened, home))
}

/// The home of this backend's agents: its own data scope names it, the one
/// id this backend's data has wherever it runs.
pub(crate) fn home_of(state: &ServiceState) -> Result<HomeId, BackendDispatchError> {
    HomeId::new(state.scope_id.as_str())
        .map_err(|_| BackendDispatchError::from("team_storage_failed: no home id"))
}

/// Reads an existing workspace without founding it for a status request.
pub(crate) async fn existing(state: &ServiceState) -> Result<Option<Opened>, BackendDispatchError> {
    state
        .phone_hub
        .personal()
        .await?
        .opened_if_kept()
        .await
        .map_err(personal_error)
}

/// The workspace, open: for a test to reach what a request does not.
#[cfg(test)]
pub(crate) async fn opened_at_home(state: &ServiceState) -> Opened {
    let (opened, _) = opened(state, None).await.expect("the workspace opens");
    opened
}

/// Who a request that names no agent of the person's speaks as
/// ([`speaker`]): one of this backend's agents, or the person.
pub(super) async fn who(
    state: &ServiceState,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<Who, BackendDispatchError> {
    Ok(match speaker(state, claim).await? {
        Some(agent) => Who::Agent(agent),
        None => Who::Person {
            present: BTreeSet::new(),
        },
    })
}

/// Who a request speaks as: the agent its process says it runs as, or
/// `None` for the person. A request that names no agent is the person's,
/// and so is one from a terminal no agent ever ran in, the person's own
/// shell: the local socket checks the user only, so either could leave the
/// claim out (#2651's design, "One limit"). Any other claim must name an
/// agent this backend runs, and is refused, never taken as the person's: a
/// Session an agent left (a process it left there still names it), one two
/// agents are bound to, or one the store can't say of, too. So an agent's
/// post never passes as the person's, past the agents' limits.
async fn speaker(
    state: &ServiceState,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<Option<AgentRef>, BackendDispatchError> {
    let Some(claim) = claim else {
        return Ok(None);
    };
    if unbound_terminal(state, claim).await {
        return Ok(None);
    }
    this_backends(state, claim).await.map(Some)
}

/// Whether a claim names only a Session, and the store says no agent was
/// ever bound to it: its history holds each Session an agent's binding
/// named, the current one too.
async fn unbound_terminal(state: &ServiceState, claim: &CallerAgentClaimV1) -> bool {
    let (None, Some(session)) = (&claim.agent_id, &claim.session) else {
        return false;
    };
    claim.is_valid()
        && state
            .store
            .recorded_session_agents(std::slice::from_ref(session))
            .await
            .is_ok_and(|agents| agents.is_empty())
}

/// The agent a request's process says it runs as, when this backend runs
/// it. A request that names another is refused.
async fn this_backends(
    state: &ServiceState,
    claim: &CallerAgentClaimV1,
) -> Result<AgentRef, BackendDispatchError> {
    let unknown = || {
        BackendDispatchError::terminal("team_agent_unknown")
            .with_message("only an agent of this backend speaks in its personal workspace")
    };
    let agent_id = claim.agent(state).await.ok_or_else(unknown)?;
    let agent = AgentRef::new(agent_id.as_str()).map_err(|_| unknown())?;
    if !here(state, &agent).await? {
        return Err(unknown());
    }
    Ok(agent)
}

/// The agents of this backend that a person's command names, each known to
/// be here now: the one it registers, or the one it seats or opens a direct
/// conversation with. An agent this backend does not run is not, so the
/// home refuses it (`unknown_agent`): agents of other backends stay out of
/// version 1 (lead ruling on #2651).
async fn present(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    command: &Command,
) -> Result<BTreeSet<AgentRef>, BackendDispatchError> {
    let named = match command {
        Command::RegisterAgent { agent, .. } => Some(agent.clone()),
        Command::SeatAgent { agent: seated, .. } | Command::OpenDm { with: seated, .. } => opened
            .agent_of(home, seated)
            .await
            .map_err(personal_error)?,
        _ => None,
    };
    let mut present = BTreeSet::new();
    if let Some(agent) = named
        && here(state, &agent).await?
    {
        present.insert(agent);
    }
    Ok(present)
}

/// Whether this backend runs the agent it names so.
pub(crate) async fn here(
    state: &ServiceState,
    agent: &AgentRef,
) -> Result<bool, BackendDispatchError> {
    let Ok(agent_id) = AgentIdV1::new(agent.as_str()) else {
        return Ok(false);
    };
    Ok(!removed(state, &agent_id).await?)
}

/// Whether this backend no longer has `agent`: it keeps no record of it, or
/// its removal has stopped it, or its start was discarded before it ran
/// (#3532), after which it never runs here again. Until
/// then the stop can be refused, and the agent runs on. A removed agent's
/// record stays until its removal is finished.
pub(super) async fn removed(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    let failed =
        |error: String| BackendDispatchError::from(format!("team_storage_failed: {error}"));
    let record = state.store.agent(agent).await;
    if record.map_err(|error| failed(error.to_string()))?.is_none() {
        return Ok(true);
    }
    let observed = read_from(&state.store, agent).await.map_err(failed)?;
    if !matches!(observed, AgentRuntimeObservedV1::Unmanaged) {
        return Ok(observed.is_removed());
    }
    let run = state.store.agent_spawn_receipt_by_agent_id(agent).await;
    Ok(run
        .map_err(|error| failed(error.to_string()))?
        .is_some_and(|run| run.state == AgentSpawnJournalStateV1::Failed))
}

/// What an agent this backend removed leaves its person (#2843): its open
/// questions are withdrawn at once, as it never reads an answer, so nobody
/// gives a value that no command of it can fetch; and what was held for it
/// is taken back. One that can run again keeps them. A backend that never
/// kept a workspace has no question of it.
pub(crate) async fn withdraw_removed(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<(), BackendDispatchError> {
    let Ok(agent) = AgentRef::new(agent_id.as_str()) else {
        return Ok(());
    };
    if !removed(state, agent_id).await? {
        return Ok(());
    }
    // The questions first: a give that holds its value meanwhile is
    // refused at its card, or taken back below.
    let withdrawn = withdraw_questions_of(state, &agent).await;
    super::personal_secret::take_back_all(state, &agent);
    withdrawn
}

async fn withdraw_questions_of(
    state: &ServiceState,
    agent: &AgentRef,
) -> Result<(), BackendDispatchError> {
    let Some(opened) = existing(state).await? else {
        return Ok(());
    };
    let home = home_of(state)?;
    opened
        .withdraw_questions(&home, agent.clone())
        .await
        .map_err(personal_error)?;
    spawn_settle_personal_wakes(state, &opened, &home, None, None);
    Ok(())
}

/// Checks asynchronously beside the caller whether personal alerts held by
/// paired phones settled after a workspace change, avoiding both any query
/// when no phone holds an open personal alert and any delay to the person's
/// command answer (#5689).
pub(super) fn spawn_settle_personal_wakes(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    conversation: Option<&dure_team::id::ResourceId>,
    acting_phone: Option<&str>,
) {
    let Some(wakes) = state.phone_hub.wakes() else {
        return;
    };
    let opened = opened.clone();
    let home = home.clone();
    let conversation_arg = conversation.cloned();
    let acting_phone_arg = acting_phone.map(str::to_owned);
    spawn_settle_personal_wakes_with(
        wakes,
        conversation_arg,
        acting_phone_arg,
        move || async move {
            let query = Query::Recent {
                kinds: vec![dure_team::conversation::ConversationKind::Dm],
                after: None,
                limit: 50,
            };
            let person = Who::Person {
                present: BTreeSet::new(),
            };
            match opened.ask(&home, person, query).await {
                Ok(Decided::Done(Answer::Recent(page))) => Some(page),
                _ => None,
            }
        },
    );
}

fn spawn_settle_personal_wakes_with<F, Fut>(
    wakes: Arc<super::reconcile_wakes::ReconcileWakes>,
    conversation: Option<dure_team::id::ResourceId>,
    acting_phone: Option<String>,
    fetch_recent: F,
) where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<dure_team::host::RecentPage>> + Send + 'static,
{
    let has_open = match &conversation {
        Some(conversation) => wakes.has_open_personal_for(conversation.as_str()),
        None => wakes.has_any_open_personal(),
    };
    if !has_open {
        return;
    }
    tokio::spawn(async move {
        if let Some(page) = fetch_recent().await {
            wakes.observe_personal_recent(
                &page,
                acting_phone.as_deref(),
                conversation.as_ref().map(dure_team::id::ResourceId::as_str),
            );
        }
    });
}

/// What agents removed while this backend did not host still ask in the
/// person's recent direct conversations, withdrawn as hosting begins
/// (#2843): their removal could not reach the workspace then.
pub(crate) async fn withdraw_left_open(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
) -> Result<(), BackendDispatchError> {
    let recent = super::personal_replies::recent_agents(opened, home)
        .await
        .map_err(personal_error)?;
    for agent in recent {
        let Ok(agent_id) = AgentIdV1::new(agent.as_str()) else {
            continue;
        };
        // One that can't be read or withdrawn now is passed over, not the rest.
        let withdrawn = match removed(state, &agent_id).await {
            Ok(true) => opened
                .withdraw_questions(home, agent)
                .await
                .map_err(personal_error),
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = withdrawn {
            record_work_failed(WorkStep::WithdrawQuestions, Some(&agent_id), &error);
        }
    }
    Ok(())
}

/// What a request came to. A refusal is an answer, not a failure.
/// What a reader is sent: a phone, which gives no secret, gets of each
/// one's card only that it is one and its state (#2843, #3487). Its
/// message's words stay.
fn for_reader(mut answer: Value, given: Option<&Arc<PersonalWorkspace>>) -> Value {
    if given.is_some() {
        super::personal_secret::without_secret_cards(&mut answer);
    }
    answer
}

pub(super) fn decided<T>(decided: Decided<T>, done: impl FnOnce(T) -> Value) -> Value {
    match decided {
        Decided::Done(done_with) => done(done_with),
        Decided::Refused(refusal) => json!({ "schemaVersion": 1, "refused": refusal }),
        Decided::RefusedAtHome(refusal) => {
            json!({ "schemaVersion": 1, "refusedAtHome": refusal })
        }
    }
}

pub(super) fn personal_error(error: PersonalError) -> BackendDispatchError {
    match error {
        PersonalError::Closed | PersonalError::Store(StoreError::Closed) => not_hosted(),
        PersonalError::Unavailable(why) => {
            BackendDispatchError::from(format!("team_personal_unavailable: {why}"))
        }
        PersonalError::Unopened(error) => {
            BackendDispatchError::from(format!("team_personal_unavailable: {error}"))
        }
        PersonalError::Store(error) => {
            BackendDispatchError::from(format!("team_storage_failed: {error}"))
        }
        PersonalError::Storage(error) => {
            BackendDispatchError::from(format!("team_storage_failed: {error}"))
        }
    }
}

fn not_hosted() -> BackendDispatchError {
    BackendDispatchError::from(
        "team_not_hosted: this backend does not hold the phone hub's host lock now",
    )
}

pub(super) fn parse<T: DeserializeOwned + Versioned>(
    body: &Value,
) -> Result<T, BackendDispatchError> {
    serde_json::from_value::<T>(body.clone())
        .ok()
        .filter(|request| request.schema_version() == 1)
        .ok_or_else(|| BackendDispatchError::terminal("team_request_invalid"))
}

pub(super) trait Versioned {
    fn schema_version(&self) -> u16;
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StatusRequest {
    schema_version: u16,
}

/// A query, as its person's, or as the agent its process says it runs as.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QueryRequest {
    schema_version: u16,
    query: Query,
    #[serde(default)]
    agent: Option<CallerAgentClaimV1>,
    /// The features of messages the client reads ([`query_answer`]).
    #[serde(default)]
    reads: Vec<String>,
}

/// A command, as its person's, or as the agent its process says it runs as.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommandRequest {
    schema_version: u16,
    command: Command,
    #[serde(default)]
    agent: Option<CallerAgentClaimV1>,
}

/// The person's watch from `cursor`, or from now on without one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WatchRequest {
    schema_version: u16,
    #[serde(default)]
    cursor: Option<Cursor>,
    limit: usize,
    /// The features of messages the client reads ([`query_answer`]).
    #[serde(default)]
    reads: Vec<String>,
}

impl Versioned for WatchRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for StatusRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for QueryRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for CommandRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_hub::reconcile_wakes::{OpenAlert, ReconcileWakes};
    use dure_phone_hub::push::PushService;
    use dure_team::conversation::ConversationKind;
    use dure_team::host::{Newest, Recent, RecentPage};
    use dure_team::id::{OrgId, PrincipalId, ResourceId};

    #[tokio::test]
    async fn settle_personal_wakes_runs_beside_caller_without_blocking_command_answer() {
        let wakes = ReconcileWakes::new(Arc::new(PushService::new(None)));
        let conv = ResourceId::new("c-1").unwrap();
        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: conv.as_str().into(),
                seq: 4,
            },
            &["p1".into()],
        );
        assert!(wakes.has_open_personal_for("c-1"));

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        spawn_settle_personal_wakes_with(
            Arc::clone(&wakes),
            Some(conv.clone()),
            None,
            move || async move {
                let _ = started_tx.send(());
                release_rx.await.ok()
            },
        );
        // Caller already returned while the personal store read is still blocked.
        started_rx.await.expect("background settle task started");
        assert!(wakes.has_open_personal_for("c-1"));

        let page = RecentPage {
            organization_id: OrgId::new("org-1").unwrap(),
            kinds: vec![ConversationKind::Dm],
            items: vec![Recent {
                conversation: conv,
                kind: ConversationKind::Dm,
                with: Vec::new(),
                newest: Some(Newest {
                    seq: 4,
                    at_ms: 1,
                    author: PrincipalId::new("agent-1").unwrap(),
                    text: "done".into(),
                    files: 0,
                }),
                messages_withdrawn: false,
                messages_received: false,
                messages_unconfirmed: false,
                unread: 0,
                asking: 0,
                last_read_seq: 4,
            }],
            next: None,
        };
        release_tx.send(page).expect("release recent query");
        tokio::time::timeout(Duration::from_secs(2), async {
            while wakes.has_open_personal_for("c-1") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("background task settled open personal alert");
        wakes.close();
    }
}
