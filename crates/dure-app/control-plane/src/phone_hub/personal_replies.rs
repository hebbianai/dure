//! The backend returns a completed turn's own words to the person whose
//! Work input that turn received. Both interfaces use this one owner.

use std::collections::BTreeSet;

use agent_orchestration::domain::SenderOrigin;
use dure_app::{AgentIdV1, AgentSpawnJournalStore, AgentTurnEffectStateV1};
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::{ConversationKind, Delivery, DeliveryState, MAX_BODY_BYTES};
use dure_team::host::{Answer, Query};
use dure_team::id::{AgentRef, ClientId, HomeId, ResourceId};
use sha2::{Digest, Sha256};

use crate::agent_final_response::{cut, turn};
use crate::team::{Decided, EndedTurn, Opened, PersonalError, TurnSaid, Who};
use crate::{ServiceState, agent_start, caller_agent_claim::CallerAgentClaimV1};

use super::personal_delivery::{HandedTo, handed_to};
use super::personal_direct::KeptAt;
use super::personal_route::mention_ids;

#[cfg(test)]
tokio::task_local! {
    /// A notice's read limit in a test, which passes once the answer is stored
    /// and not when a busy machine reads slowly.
    pub(crate) static LIMIT_PASSED_AFTER_STORING: std::time::Duration;
}

/// How long a notice waits for the files of the answer before it.
const FILES_BEFORE_A_NOTICE: std::time::Duration = std::time::Duration::from_secs(2);
/// How long an answer waits to learn its question's project.
const PROJECT_WITHIN: std::time::Duration = std::time::Duration::from_secs(1);

/// How the person's words are answered, as the agent that received them or
/// is reminded of them is told. Being kept is not being notified: an agent
/// that takes one for the other reports it wrongly, or sends it again.
///
/// It names each form this backend keeps, so an agent need not find them in the
/// guide (#4479). The block a response ends with is read by
/// [`super::answer_block`]. The first page of `cli/skills/dure/GUIDE.md` says
/// the same.
pub(super) fn how_to_answer(auto_reply: bool) -> String {
    let (delivery, choice, instead) = if auto_reply {
        (
            "Your final response returns to this conversation automatically, as text.",
            "A choice for the person, or a picture, page or document: end your response with a \
             fenced code block marked `dure`. It holds a line `file: <path>` for each file, and \
             `question: <question>` with 2 to 6 lines `- <choice>` (add `many: yes` for more than \
             one), not a numbered list. A file outside your working folder: `dure notify --file \
             PATH -- <text>`. A question that asks leave to spend, delete, publish, give access \
             or sign in: `dure notify --permission --option A --option B -- <question>`.",
            " Once a message by `dure notify` without `--progress` is kept, your final response is \
             not sent: put your whole answer in that message.",
        )
    } else {
        // Dure cannot read this provider's transcript.
        (
            "Your terminal response is not sent to this conversation automatically. To answer the \
             user, run `dure notify -- <text>`.",
            "A choice for the person: `dure notify --option A --option B -- <question>` (add \
             `--many` for more than one), not a numbered list; add `--permission` only when it \
             asks leave to spend, delete, publish, give access or sign in. A picture, page or \
             document: `dure notify --file PATH -- <text>`.",
            "",
        )
    };
    format!(
        "{delivery} Use the form that fits. {choice} More than a minute of work: first `dure \
         notify --progress -- <one line>`. Several things compared: a table. Give a command the \
         person should run in a fenced code block of its own: the exact text to paste, without \
         `$`. Say why first.{instead} A kept message can be read even when nobody was notified: \
         never send it again."
    )
}

/// Recovery discovery runs only at route startup or a workspace wake.
/// These queries never mark a message read or write as the person.
pub(crate) async fn discover(
    opened: &Opened,
    home: &HomeId,
) -> Result<BTreeSet<AgentRef>, PersonalError> {
    let mut agents = BTreeSet::new();
    // A recoverable answer must end before the next turn starts and
    // that turn must start before the notice. Older notices stand.
    let cutoff = opened.reply_cutoff();
    for agent in recent_agents(opened, home).await? {
        if !opened
            .reply_window(home.clone(), agent.clone(), Some(cutoff))
            .await?
            .is_empty()
        {
            agents.insert(agent);
        }
    }
    Ok(agents)
}

/// The agents of the person's 200 most recent direct conversations.
pub(crate) async fn recent_agents(
    opened: &Opened,
    home: &HomeId,
) -> Result<BTreeSet<AgentRef>, PersonalError> {
    let mut agents = BTreeSet::new();
    let mut after = None;
    for _ in 0..4 {
        let query = Query::Recent {
            kinds: vec![ConversationKind::Dm],
            after,
            limit: 50,
        };
        let Decided::Done(Answer::Recent(page)) = opened
            .ask(
                home,
                Who::Person {
                    present: BTreeSet::new(),
                },
                query,
            )
            .await?
        else {
            break;
        };
        for item in page.items {
            agents.extend(item.with.into_iter().filter_map(|party| party.agent_id));
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok(agents)
}

#[derive(Debug)]
pub(crate) enum Failure {
    Unreadable,
    Post(String),
}

impl From<PersonalError> for Failure {
    fn from(_: PersonalError) -> Self {
        Self::Unreadable
    }
}

#[derive(Default)]
pub(crate) struct Finished {
    pub posted: bool,
    pub waiting: bool,
    /// This completed turn took Work input but supplied no final text.
    pub unanswered: bool,
    /// An answer waits for its files, and later ones for it.
    pub(super) reading: bool,
    pub(super) missing: bool,
    pub(super) limited: bool,
    pub(super) expired: Vec<String>,
    pub(super) skipped: Vec<String>,
}

pub(crate) async fn finish(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    may_have_finished: bool,
) -> Result<Finished, Failure> {
    finish_with_read_limit(state, opened, home, agent, may_have_finished, None).await
}

// Share the notice's deadline across source lookups and the transcript
// read. No settlement, post or alert is cancelled when it expires.
async fn read_before<T>(
    deadline: Option<tokio::time::Instant>,
    read: impl Future<Output = T>,
) -> Result<T, Failure> {
    match deadline {
        Some(end) => tokio::time::timeout_at(end, read)
            .await
            .map_err(|_| Failure::Unreadable),
        None => Ok(read.await),
    }
}

pub(super) async fn finish_with_read_limit(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    may_have_finished: bool,
    limit: Option<std::time::Duration>,
) -> Result<Finished, Failure> {
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let cutoff = opened.reply_cutoff();
    let candidates = opened
        .reply_window(home.clone(), agent_ref.clone(), Some(cutoff))
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(Finished::default());
    };
    let mut deliveries = opened
        .message_deliveries(
            first.conversation.clone(),
            candidates.iter().map(|message| message.seq).collect(),
        )
        .await?;
    let mut result = Finished {
        waiting: true,
        ..Finished::default()
    };
    #[cfg(test)]
    let limit = limit.map(|limit| LIMIT_PASSED_AFTER_STORING.try_get().unwrap_or(limit));
    let deadline = limit.map(|limit| tokio::time::Instant::now() + limit);
    // Receipt can be proven even while a first turn is still running.
    let initial = held_start(state, agent, &mut deliveries, may_have_finished, deadline).await?;
    if !may_have_finished {
        return Ok(result);
    }
    let (source, at) = if let Some((source, at)) = initial {
        (source, Some(at))
    } else if deliveries
        .iter()
        .any(|delivery| delivery.agent == agent_ref && delivery.state == DeliveryState::Taken)
    {
        match read_before(deadline, turn::source(state, agent)).await? {
            Ok(Some(source)) => (source, None),
            Ok(None) => {
                result.missing = true;
                return Ok(result);
            }
            Err(error) if error.code == "agent_runtime_native_history_unsupported" => {
                return Ok(finish_unsupported_native(
                    state,
                    opened,
                    home,
                    agent,
                    &candidates,
                    &deliveries,
                )
                .await?);
            }
            Err(_) => return Err(Failure::Unreadable),
        }
    } else {
        return Ok(result);
    };
    let since = candidates
        .iter()
        .map(|m| {
            m.deleted_at_ms
                .or(m.edited_at_ms)
                .unwrap_or(m.created_at_ms)
        })
        .min()
        .unwrap_or(first.created_at_ms);
    let history = read_before(deadline, source.read(state, at, since.max(cutoff)))
        .await?
        .map_err(|_| Failure::Unreadable)?;
    let turns = history.turns;
    result.limited = history.limited;
    result.missing = turns.is_empty() && history.preceding_ms.is_none() && !history.limited;
    let latest = turns
        .last()
        .and_then(|turn| turn.finished_at_ms)
        .or(history.preceding_ms);
    if let Some(end) = history.preceding_ms
        && end >= since
        && end < cutoff
        && !turns.iter().any(|turn| turn.finished_at_ms == Some(end))
    {
        result.expired.push(end.to_string());
    }
    // An unchanged, exhausted history cannot improve on a timed retry.
    // New input, a workspace wake or a running turn can reopen the search.
    if history.limited
        || latest.is_some_and(|end| {
            end < cutoff
                && candidates.iter().all(|m| {
                    m.deleted_at_ms
                        .or(m.edited_at_ms)
                        .unwrap_or(m.created_at_ms)
                        <= end
                })
        })
    {
        result.waiting = false;
    }
    // The existing transaction advances a high-water mark. A failed
    // earlier post must therefore stop this pass before any later one.
    for (index, completed) in turns.iter().enumerate() {
        if let Some(end) = completed.finished_at_ms {
            if end < since {
                continue;
            }
            if end < cutoff {
                result.expired.push(completed.key.clone());
                continue;
            }
        } else if history.limited || since < cutoff {
            // No timestamp proves that a partial or old history is recent.
            if !history.limited {
                result.skipped.push(completed.key.clone());
            }
            continue;
        }
        let next = turns.get(index + 1).and_then(|turn| turn.started_at_ms);
        // A notice behind this answer waits for its files, but not for long.
        let files = limit.map(|_| FILES_BEFORE_A_NOTICE);
        match conclude(state, opened, home, agent, completed, (next, files)).await {
            Ok(TurnAnswer::Posted) => {
                result.posted = true;
                if opened
                    .reply_window(home.clone(), agent_ref.clone(), Some(cutoff))
                    .await?
                    .is_empty()
                {
                    break;
                }
            }
            Ok(TurnAnswer::NoText) => {
                // A terminal without an inbox would be typed the reminder,
                // which names no message its answer could return to.
                let typed = typed_messages(state, opened, &first.conversation, agent, completed);
                result.unanswered |= typed.await?.is_empty();
            }
            Ok(TurnAnswer::Reading) => {
                result.unanswered = false;
                result.waiting = true;
                result.reading = true;
                return Ok(result);
            }
            Ok(TurnAnswer::Skipped) => {
                // A typed message that was answered before stays among the
                // turns while a later one waits: nothing of it was missed.
                let typed = typed_messages(state, opened, &first.conversation, agent, completed);
                if typed.await?.is_empty() {
                    result.skipped.push(completed.key.clone());
                }
            }
            Err(_) => return Err(Failure::Post(completed.key.clone())),
        }
    }
    if result.posted {
        // Recheck what still needs a reply before sending any reminder.
        result.unanswered = false;
    } else if opened
        .reply_window(home.clone(), agent_ref, latest)
        .await?
        .is_empty()
    {
        // The notice preceded the last known end. Only a later notice
        // could still need another turn to disambiguate it.
        return Ok(Finished {
            limited: result.limited,
            ..Finished::default()
        });
    }
    Ok(result)
}

/// Recover the first answer before a later one advances the reply cutoff.
/// After a crash between settlement and posting, the unanswered note is
/// already Taken but the spawn journal still records the uncertain handoff.
async fn held_start(
    state: &ServiceState,
    agent: &AgentIdV1,
    deliveries: &mut [Delivery],
    may_have_finished: bool,
    deadline: Option<tokio::time::Instant>,
) -> Result<Option<(turn::Source, u64)>, Failure> {
    let Some(note) = deliveries.iter_mut().find(|delivery| {
        delivery.agent.as_str() == agent.as_str()
            && agent_start::is_note_delivery(&delivery.id)
            && (delivery.state == DeliveryState::Held
                || may_have_finished && delivery.state == DeliveryState::Taken)
    }) else {
        return Ok(None);
    };
    let Some(receipt) =
        read_before(deadline, agent_start::start_note(state, agent, &note.id)).await?
    else {
        return Ok(None);
    };
    if crate::agent_spawn_apply::structured_binding(&receipt).is_ok() {
        if note.state == DeliveryState::Held
            && let Some((_, _, status)) =
                read_before(deadline, agent_start::structured_prompt(state, &receipt)).await?
        {
            match status {
                AgentTurnEffectStateV1::Accepted => {
                    agent_start::finish_note(state, &receipt)
                        .await
                        .map_err(|_| Failure::Unreadable)?;
                    note.state = DeliveryState::Taken;
                }
                AgentTurnEffectStateV1::Failed => agent_start::drop_note(state, &receipt)
                    .await
                    .map_err(|_| Failure::Unreadable)?,
                _ => {}
            }
        }
        return Ok(None);
    }
    if note.state == DeliveryState::Taken
        && receipt.state != dure_app::AgentSpawnJournalStateV1::PromptDeliveryUncertain
    {
        return Ok(None);
    }
    let source = match read_before(deadline, turn::source(state, agent)).await? {
        Ok(Some(source)) => source,
        Ok(None) => return Ok(None),
        Err(error) if error.code == "agent_runtime_native_history_unsupported" => return Ok(None),
        Err(_) => return Err(Failure::Unreadable),
    };
    let turn::Source::Native {
        selection,
        conversation,
    } = &source
    else {
        return Ok(None);
    };
    let Some((digest, at)) = read_before(
        deadline,
        crate::agent_runtime_native_io::native_initial_prompt(state, selection, conversation),
    )
    .await?
    else {
        return Ok(None);
    };
    if !crate::agent_spawn_apply::terminal_prompt_taken(&receipt, Some(&digest)) {
        return Ok(None);
    }
    if note.state == DeliveryState::Held {
        agent_start::finish_note(state, &receipt)
            .await
            .map_err(|_| Failure::Unreadable)?;
    }
    Ok(Some((source, at)))
}

/// Native CLI providers without a transcript reader cannot return a turn's
/// final text automatically. Use authenticated inbox observation to advance
/// the agent's read mark and trigger the single unanswered reminder without
/// polling forever once nudged or when no inbox record exists.
async fn finish_unsupported_native(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    candidates: &[dure_team::conversation::Message],
    deliveries: &[dure_team::conversation::Delivery],
) -> Result<Finished, PersonalError> {
    let Some(first) = candidates.first() else {
        return Ok(Finished::default());
    };
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let conversation = first.conversation.clone();
    let mut has_inbox_record = false;
    let mut observed_seq: Option<u64> = None;
    let mut observed = BTreeSet::new();
    for delivery in deliveries {
        if delivery.agent != agent_ref {
            continue;
        }
        let ids = mention_ids(&opened.organization, &delivery.id);
        let progress = state
            .store
            .orchestration_message_progress(&ids.interaction_id)
            .await
            .map_err(unavailable)?;
        if !progress.is_empty() {
            has_inbox_record = true;
        }
        if progress
            .iter()
            .any(|entry| entry.observed_at_ms.is_some() || entry.acknowledged_at_ms.is_some())
        {
            observed.insert(delivery.id.clone());
            observed_seq = Some(observed_seq.map_or(delivery.seq, |seq| seq.max(delivery.seq)));
        }
    }
    let Some(received) = observed_seq else {
        return Ok(Finished {
            posted: false,
            waiting: has_inbox_record,
            ..Finished::default()
        });
    };
    let Decided::Done(_) = opened
        .read_turn(home, agent_ref, conversation, received, observed)
        .await?
    else {
        return Ok(Finished::default());
    };
    let nudged = super::personal_nudges::already_recorded(state, opened, home, agent).await?;
    Ok(Finished {
        posted: false,
        waiting: !nudged,
        unanswered: !nudged,
        ..Finished::default()
    })
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum TurnAnswer {
    Skipped,
    NoText,
    /// Its files are still read. The route is woken when they are.
    Reading,
    Posted,
}

#[cfg(test)]
pub(crate) async fn answer(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<bool, PersonalError> {
    let answer = conclude(state, opened, home, agent, turn, (None, None)).await?;
    Ok(answer == TurnAnswer::Posted)
}

pub(crate) async fn conclude(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    turn: &turn::Completed,
    (next_started, files_at_most): (Option<i64>, Option<std::time::Duration>),
) -> Result<TurnAnswer, PersonalError> {
    let Some(started_at_ms) = turn.started_at_ms else {
        return Ok(TurnAnswer::Skipped);
    };
    if !turn.inputs_complete
        || turn
            .finished_at_ms
            .is_some_and(|finished| finished < started_at_ms)
    {
        return Ok(TurnAnswer::Skipped);
    }
    if !answers_a_work_message(state, agent, turn).await? {
        return Ok(TurnAnswer::Skipped);
    }
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    // A direct notice suppresses this answer unless a later turn
    // demonstrably started after this end and before the notice.
    let next = next_started.filter(|start| turn.finished_at_ms.is_some_and(|end| end <= *start));
    let candidates = opened
        .reply_window(home.clone(), agent_ref.clone(), next)
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(TurnAnswer::Skipped);
    };
    let conversation = first.conversation.clone();
    let deliveries = opened
        .message_deliveries(
            conversation.clone(),
            candidates.iter().map(|message| message.seq).collect(),
        )
        .await?;
    let mut wakes = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    for input in &turn.inputs {
        if !input.taken {
            continue;
        }
        if turn.chat_turn_id.is_some() {
            if let Some(id) = &input.client_message_id {
                inputs.insert(id.as_str());
            }
            continue;
        }
        if let InputOrigin::InboxWake(wake) = &input.origin {
            for message in state
                .store
                .orchestration_wake_messages(&wake.reference)
                .await
                .map_err(unavailable)?
            {
                if message.answered {
                    continue;
                }
                let Some(SenderOrigin::Channel(origin)) = message
                    .interaction
                    .common()
                    .sender
                    .as_ref()
                    .and_then(|sender| sender.origin.as_ref())
                else {
                    continue;
                };
                if origin.organization == opened.organization.as_str()
                    && origin.conversation == conversation.as_str()
                {
                    wakes.insert((origin.delivery.clone(), origin.seq));
                }
            }
        }
    }
    let typed = typed_messages(state, opened, &conversation, agent, turn).await?;
    let initial = initial_note(state, agent, turn, &candidates, &deliveries).await?;
    // Which of the waiting messages these inputs of a Chat are, at most.
    let given = |inputs: &BTreeSet<&str>| {
        let reminded = inputs
            .iter()
            .filter_map(|input| {
                super::personal_nudges::received_seq(
                    agent.as_str(),
                    &conversation,
                    input,
                    &deliveries,
                )
            })
            .filter(|seq| candidates.iter().any(|message| message.seq == *seq));
        let mentioned = deliveries.iter().filter(|delivery| {
            let id = mention_ids(&opened.organization, &delivery.id).input_id;
            delivery.agent == agent_ref
                && (inputs.contains(id.as_str())
                    || inputs.contains(dure_app::refused_steer_queue_id(&id).as_str())
                    || inputs
                        .iter()
                        .any(|input| dure_app::is_edited_input_of(input, &id)))
        });
        reminded
            .chain(mentioned.map(|delivery| delivery.seq))
            .collect::<BTreeSet<_>>()
    };
    let mut received = given(&inputs);
    received.extend(initial);
    for delivery in &deliveries {
        if delivery.agent != agent_ref {
            continue;
        }
        let ids = mention_ids(&opened.organization, &delivery.id);
        let mut taken = typed.contains(&delivery.seq)
            || wakes.contains(&(delivery.id.as_str().to_owned(), delivery.seq));
        // A wake may be coalesced while the first is unread. The inbox's
        // own observation time proves which further messages that same
        // turn read, even when they needed no second wake.
        if !taken
            && !wakes.is_empty()
            && let Some(finished) = turn.finished_at_ms
        {
            let progress = state
                .store
                .orchestration_message_progress(&ids.interaction_id)
                .await
                .map_err(unavailable)?;
            taken = progress.iter().any(|entry| {
                entry
                    .observed_at_ms
                    .is_some_and(|at| at >= started_at_ms && at <= finished)
            });
        }
        if taken {
            received.insert(delivery.seq);
        }
    }
    let consumed: BTreeSet<_> = deliveries
        .iter()
        .filter(|d| d.agent == agent_ref && received.contains(&d.seq))
        .map(|d| d.id.clone())
        .collect();
    let Some(&through) = received.last() else {
        return Ok(TurnAnswer::Skipped);
    };
    // An edit can overtake a transcript read. Check the identity again
    // under the same lock as handover before marking any version read.
    let handoff = opened.handoff.lock().await;
    if let Some(input) = deliveries
        .iter()
        .find(|d| d.seq == through && d.agent == agent_ref)
        && !opened
            .message_deliveries(conversation.clone(), vec![through])
            .await?
            .iter()
            .any(|d| d.id == input.id)
    {
        return Ok(TurnAnswer::Skipped);
    }
    // Acceptance can still mean waiting inside the provider. A completed
    // turn proves these inputs were taken; keep that fact in the agent's
    // existing read mark, even when the turn supplied no final text.
    let Decided::Done(_) = opened
        .read_turn(
            home,
            agent_ref.clone(),
            conversation.clone(),
            through,
            consumed.clone(),
        )
        .await?
    else {
        return Err(unavailable("reply_post_failed"));
    };
    drop(handoff);
    let Some(received) = candidates
        .iter()
        .filter(|m| m.deleted_at_ms.is_none() && received.contains(&m.seq))
        .map(|m| m.seq)
        .max()
    else {
        // A retraction is acknowledged, never answered.
        return Ok(TurnAnswer::Skipped);
    };
    // One turn can hold several answers. Each comes along if a message it
    // answers still waits here: not to somebody else, and not where a notice
    // answered it. The last one answers what no earlier one did.
    let started_with = turn.inputs.first();
    let started_with = started_with.and_then(|input| input.client_message_id.as_ref());
    let open = |to: &BTreeSet<&str>| {
        !given(to).is_empty()
            || initial.is_some() && started_with.is_some_and(|id| to.contains(id.as_str()))
    };
    let mut last_to = inputs.clone();
    let mut said = Vec::new();
    for answer in &turn.earlier {
        let to: BTreeSet<_> = answer.to.iter().map(String::as_str).collect();
        last_to.retain(|id| !to.contains(id));
        if open(&to) {
            said.push(answer.text.as_str());
        }
    }
    if turn.earlier.is_empty() || open(&last_to) {
        said.push(turn.response.as_deref().unwrap_or_default());
    }
    // A message without words of its own still waits, whatever came before.
    if said.last().is_none_or(|text| text.trim().is_empty()) {
        return Ok(TurnAnswer::NoText);
    }
    said.retain(|text| !text.trim().is_empty());
    // The newest answer never gives way to one before it.
    while said.len() > 1 && said.iter().map(|text| text.len() + 2).sum::<usize>() > MAX_BODY_BYTES {
        said.remove(0);
    }
    let text = &said.join("\n\n");
    let kept = EndedTurn {
        home: home.clone(),
        agent: agent_ref,
        conversation: conversation.clone(),
        received_seq: received,
        inputs: consumed,
        delivery: deliveries
            .iter()
            .find(|d| d.seq == received && d.agent.as_str() == agent.as_str())
            .map(|d| d.id.clone()),
        client_id: client_id(agent.as_str(), &turn.key, received),
        next_start: next,
    };
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent.clone()),
        session: None,
    };
    let as_written = TurnSaid {
        text: cut(text, MAX_BODY_BYTES).0.to_owned(),
        ..TurnSaid::default()
    };
    // A question or a file the host does not take is no reason to lose the
    // answer: then it goes as it was written, with its files if it can.
    let mut ways = vec![as_written];
    let mut file_names = String::new();
    if let Some(block) = super::answer_block::read(text) {
        // The files of one already answered are not read.
        if !opened.turn_waits(kept.clone()).await? {
            state.phone_hub.answer_files.forget(kept.client_id.as_str());
            return Ok(TurnAnswer::Skipped);
        }
        let sender = super::notices::resolve(state, &claim).await;
        let finished = turn.finished_at_ms;
        let sender = sender.as_ref();
        let files = (&block.files[..], files_at_most);
        let sent = super::answer_files::sent(state, opened, &kept, sender, finished, files).await;
        let Some(sent) = sent else {
            return Ok(TurnAnswer::Reading);
        };
        file_names = sent.names.join(", ");
        let mut said = TurnSaid {
            text: block.body(&sent.not_sent, MAX_BODY_BYTES),
            ask: None,
            attachments: sent.attachments.clone(),
        };
        let not_sent = sent.not_sent.join("\n");
        let room = MAX_BODY_BYTES.saturating_sub(not_sent.len() + 2);
        let plain = format!("{}\n\n{not_sent}", cut(text, room).0.trim_end());
        ways.push(TurnSaid {
            text: plain.trim_end().to_owned(),
            ..said.clone()
        });
        if let Some((_, mut question)) = block.asks {
            // As for `dure notify`, only this backend names the project.
            if let Some(sender) = sender {
                // A disk that does not answer holds no answer back.
                let project = super::notices::project_of(state, sender);
                let project = tokio::time::timeout(PROJECT_WITHIN, project).await;
                question.project = project.ok().flatten();
            }
            said.ask = Some(question);
        }
        ways.push(said);
    }
    let (said, posted) = loop {
        let Some(said) = ways.pop() else {
            return Err(unavailable("reply_post_failed"));
        };
        let posted = opened.answer_turn(kept.clone(), said.clone()).await?;
        if let Decided::Done(posted) = posted {
            break (said, posted);
        }
    };
    state.phone_hub.answer_files.forget(kept.client_id.as_str());
    let Some(seq) = posted else {
        return Ok(TurnAnswer::Skipped);
    };
    #[cfg(test)]
    if let Ok(limit) = LIMIT_PASSED_AFTER_STORING.try_get() {
        tokio::time::pause();
        tokio::time::advance(limit).await;
        tokio::time::resume();
    }
    state
        .phone_hub
        .personal_progress
        .clear_through(&opened.organization, &conversation, received);
    // A Run replay still settles and keeps its answer. Only the person's
    // alerts and unread count exclude an answer to another agent's order.
    // The answer is already committed. A failed lookup must leave its
    // alert eligible now because a retry will see the posted answer.
    if received == 1 && opened.order_report(state, home, &conversation, seq).await {
        return Ok(TurnAnswer::Posted);
    }
    if let Some(sender) = super::notices::resolve(state, &claim).await {
        // An answer that is only files is announced by their names.
        let alert = if said.text.trim().is_empty() {
            &file_names
        } else {
            &said.text
        };
        super::notices::alert_kept(
            state,
            &sender,
            alert,
            KeptAt {
                organization: opened.organization.clone(),
                conversation,
                seq,
                answers_the_person: true,
                secret: false,
            },
        )
        .await;
    }
    Ok(TurnAnswer::Posted)
}

fn client_id(agent: &str, turn: &str, received: u64) -> ClientId {
    let mut digest = Sha256::new();
    digest.update(agent.as_bytes());
    digest.update([0]);
    digest.update(turn.as_bytes());
    ClientId::new(format!("reply-{:x}-{received}", digest.finalize()))
        .expect("the reply ID uses at most 91 ASCII identifier characters")
}

/// The messages of `conversation` that Dure typed to `agent` and this turn
/// took. The turn's text only names a number, and anyone can copy it: Work's
/// delivery of that message to this agent proves that it was handed over, and
/// a Chat or an inbox that was given it proves that it was not typed.
///
/// Once the person stopped the agent, the answer may be to what they wrote in
/// the terminal afterwards. So it stays there.
async fn typed_messages(
    state: &ServiceState,
    opened: &Opened,
    conversation: &ResourceId,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<BTreeSet<u64>, PersonalError> {
    let named: BTreeSet<u64> = turn
        .inputs
        .iter()
        .filter(|input| input.taken)
        .rev()
        .take_while(|input| input.origin != InputOrigin::Interrupted)
        .filter_map(|input| match input.origin {
            InputOrigin::WorkMessage(seq) => Some(seq),
            _ => None,
        })
        .collect();
    let mut typed = BTreeSet::new();
    if named.is_empty() || !turn.inputs_complete {
        return Ok(typed);
    }
    // The newest that one read of deliveries takes.
    let named = named.into_iter().rev().take(200).collect();
    for delivery in opened
        .message_deliveries(conversation.clone(), named)
        .await?
    {
        // Typed prompts name only a sequence. A turn starting in the same
        // millisecond as an edit cannot prove which version it received.
        if delivery.agent.as_str() != agent.as_str()
            || delivery.state != DeliveryState::Taken
            || (delivery.update.is_some()
                && turn
                    .started_at_ms
                    .is_none_or(|at| at <= delivery.created_at_ms))
        {
            continue;
        }
        let handed_to = handed_to(state, opened, agent, &delivery)
            .await
            .map_err(|error| unavailable(error.message))?;
        if matches!(handed_to, HandedTo::Terminal) {
            typed.insert(delivery.seq);
        }
    }
    Ok(typed)
}

/// New keeps its first Work note before the Run delivers it. Correlate that
/// existing accepted input; never send the initial prompt a second time.
async fn initial_note(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &turn::Completed,
    candidates: &[dure_team::conversation::Message],
    deliveries: &[dure_team::conversation::Delivery],
) -> Result<Option<u64>, PersonalError> {
    if !candidates
        .iter()
        .any(|message| message.client_id.as_str().starts_with("start-"))
    {
        return Ok(None);
    }
    let Some(receipt) = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    let client = format!("start-{}", receipt.operation_id.as_str());
    let Some(message) = candidates
        .iter()
        .find(|message| message.client_id.as_str() == client)
    else {
        return Ok(None);
    };
    if !deliveries.iter().any(|delivery| {
        delivery.seq == message.seq
            && delivery.id.as_str() == client
            && delivery.agent.as_str() == agent.as_str()
            && delivery.state == dure_team::conversation::DeliveryState::Taken
    }) {
        return Ok(None);
    }
    Ok(received_initial(state, &receipt, turn)
        .await
        .then_some(message.seq))
}

/// One source rule for automatic replies and answer-only alerts. The initial
/// Run note stays identifiable after it has been answered. This reads only;
/// an unreadable source must not authorize an additional alert. A wake or a
/// typed message only claims its source here: [`conclude`] looks it up.
pub(crate) async fn answers_a_work_message(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<bool, PersonalError> {
    if turn.inputs.iter().any(|input| {
        matches!(
            &input.origin,
            InputOrigin::InboxWake(_) | InputOrigin::WorkMessage(_)
        ) || input
            .client_message_id
            .as_ref()
            .is_some_and(|id| id.starts_with(super::personal_route::WORK_INPUT_PREFIX))
    }) {
        return Ok(true);
    }
    if turn.chat_turn_id.is_none() && turn.initial_prompt_digest.is_none() {
        return Ok(false);
    }
    let Some(receipt) = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(unavailable)?
    else {
        return Ok(false);
    };
    if !received_initial(state, &receipt, turn).await {
        return Ok(false);
    }
    crate::agent_start::note_exists(state, &receipt)
        .await
        .map_err(|error| unavailable(error.code))
}

async fn received_initial(
    state: &ServiceState,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
    turn: &turn::Completed,
) -> bool {
    // A late handoff settles the Work delivery without rewriting the
    // spawn journal. The completed first turn must still match the note.
    if turn.chat_turn_id.is_none() {
        return turn.initial_prompt_digest.is_some()
            && turn.initial_prompt_digest == receipt.plan.request.prompt_digest
            && crate::agent_spawn_apply::terminal_prompt_taken(
                receipt,
                turn.initial_prompt_digest.as_ref(),
            );
    }
    let Some((id, client, AgentTurnEffectStateV1::Accepted)) =
        agent_start::structured_prompt(state, receipt).await
    else {
        return false;
    };
    turn.chat_turn_id.as_ref() == Some(&id)
        && turn
            .inputs
            .iter()
            .any(|input| input.taken && input.client_message_id.as_deref() == Some(client.as_str()))
}

fn unavailable(error: impl std::fmt::Display) -> PersonalError {
    PersonalError::Unavailable(format!(
        "the completed personal reply could not be read: {error}"
    ))
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_identity_is_stable_and_fits_for_the_largest_sequence() {
        let id = client_id("agent-1", "runtime-turn-1", u64::MAX);
        assert_eq!(id, client_id("agent-1", "runtime-turn-1", u64::MAX));
        assert_ne!(id, client_id("agent-2", "runtime-turn-1", u64::MAX));
        assert_ne!(id, client_id("agent-1", "runtime-turn-2", u64::MAX));
        assert!(id.as_str().len() <= 91);
    }
}
