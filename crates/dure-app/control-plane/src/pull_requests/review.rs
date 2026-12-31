//! A review is anchored to the observer's opening and a fresh forge head.
pub(super) mod automatic;
use super::*;
use crate::{
    BackendDispatchError, BackendRequest,
    agent_inbox::{AgentInbox, Attempt, Hearing, InboxMessage, InboxMessageIds, Typing},
    agent_name,
    agent_process::{self, Peer},
    agent_spawn_parents::{RunParent, run_parents},
    child_result_delivery::ChildParent,
};
use dure_app::{AgentIdV1, AgentSpawnJournalStore, DomainStore};
use dure_app_sqlite::pr_review::Review;
use dure_source_control::forge::{HeadPullRequest, HeadRevision};

pub(crate) const READER: &str = "projects.reader";
pub(crate) const REVIEW: &str = "agent_runtime.pr_review.review";
pub(crate) const ANSWER: &str = "agent_runtime.pr_review.answer";
pub(crate) const WAITING: &str = "agent_runtime.pr_review.waiting.v1";
pub(crate) const PERSON_ANSWER: &str = "agent_runtime.pr_review.person_answer.v1";
const NO_QUESTION: &str = "This question is no longer open. It may have gone to another reader.";
const UNREAD: &str = "Dure can't read the current pull request head from GitHub.";
const PROCESS: &str = "Dure can't verify that this process belongs to the reader on this computer.";
fn failed<T>(_: T) -> String {
    "Dure couldn't read or save this review.".into()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ask {
    schema_version: u16,
    agent_id: AgentIdV1,
    reader_id: AgentIdV1,
    number: u64,
    backend: Option<String>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    schema_version: u16,
    id: String,
    answer: String,
    head: Option<String>,
    reason: Option<String>,
}

pub(crate) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
    peer: Option<&Peer>,
) -> Result<Value, BackendDispatchError> {
    let capability = match request.operation.as_str() {
        READER | WAITING | PERSON_ANSWER => request.operation.as_str(),
        _ => "agent_runtime.pr_review.v1",
    };
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|c| c == capability)
    {
        return Err(BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        ));
    }
    let result = run(state, request, peer).await;
    Ok(result
        .unwrap_or_else(|message| json!({"schemaVersion":1,"state":"refused","message":message})))
}

/// A whole pull request's paths must not crowd every other question out of
/// one answer.
const LISTED_FILES: usize = 50;

fn said(name: &str, q: &Review) -> String {
    match &q.details.reason {
        Some(reason) => {
            let who = if q.by_person { "the person" } else { name };
            format!("Not yet from {who}: {reason}")
        }
        None => {
            let who = if q.by_person { "The person" } else { name };
            format!("{who} already said yes to this commit.")
        }
    }
}

fn waiting_question(q: &Review, reader: &str) -> Value {
    let d = &q.details;
    let mut item = json!({"id":q.id.to_string(),"authorId":d.author,"readerId":q.reader,
        "number":d.number,"url":d.url,"head":q.head,"reader":reader,"askedMs":d.asked});
    if let Some(files) = &d.files {
        item["files"] = json!(files);
    }
    if let Some(more) = d.more_files {
        item["moreFiles"] = json!(more);
    }
    item
}

async fn waiting(state: &ServiceState) -> Result<Value, String> {
    let before = crate::now_ms().map_err(failed)? - 3_600_000;
    let mut questions = Vec::new();
    let store = &state.store;
    for q in store.waiting_reviews(before).await.map_err(failed)? {
        let d = &q.details;
        if !store
            .review_agent_present(&d.author)
            .await
            .map_err(failed)?
            || store.agent_runs_in_cloud(&d.author).await.map_err(failed)?
        {
            continue;
        }
        let reader = agent_name::called_now(store, &q.reader)
            .await
            .map_err(failed)?
            .unwrap_or_else(|| q.reader.to_string());
        questions.push(waiting_question(&q, &reader));
    }
    Ok(json!({"schemaVersion":1,"questions":questions,
        "canAnswer":agent_process::can_prove_desktop(state)}))
}

async fn run(
    state: &ServiceState,
    request: &BackendRequest,
    peer: Option<&Peer>,
) -> Result<Value, String> {
    let invalid = |_| "Give Dure a valid review request.".to_string();
    let mut backend = None;
    if !state.is_mutation_authority() {
        return Err(failed(()));
    }
    if request.operation == WAITING {
        if request.body != json!({"schemaVersion":1}) {
            return Err("Give Dure a valid review request.".into());
        }
        return waiting(state).await;
    }
    if request.operation == READER {
        return automatic::setting(state, request.body.clone()).await;
    }
    let answer;
    let asked;
    let person = request.operation == PERSON_ANSWER;
    let (author, reader, n, reply) = if person || request.operation == ANSWER {
        if (!person && peer.is_none())
            || request
                .expected
                .required_capabilities
                .iter()
                .any(|c| c == "backend.transport.ssh_gateway")
        {
            return Err(PROCESS.into());
        }
        if !person && request.body.get("head").is_some() {
            return Err("Give Dure a valid review request.".into());
        }
        answer = serde_json::from_value::<Answer>(request.body.clone()).map_err(invalid)?;
        if answer.schema_version != 1
            || (person && answer.head.is_none())
            || !matches!(
                (answer.answer.as_str(), answer.reason.as_deref()),
                ("yes", None) | ("not-yet", Some(_))
            )
            || answer
                .reason
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.len() > 8192)
        {
            return Err("Answer yes or not-yet with a reason of up to 8192 bytes.".into());
        }
        let id = answer
            .id
            .parse()
            .map_err(|_| "Give Dure the question number.")?;
        asked = state
            .store
            .review(id)
            .await
            .map_err(failed)?
            .ok_or(NO_QUESTION)?;
        if !person
            && agent_process::of_the_agent(state, &asked.reader, peer)
                .await
                .is_err()
        {
            if agent_process::of_the_agent(state, &asked.details.author, peer)
                .await
                .is_ok()
            {
                return Err(format!(
                    "The author can't answer for PR #{}.",
                    asked.details.number
                ));
            }
            return Err(PROCESS.into());
        }
        (
            asked.details.author.clone(),
            asked.reader.clone(),
            asked.details.number,
            Some(Reply {
                old: &asked,
                choice: &answer.answer,
                reason: answer.reason,
                person_head: answer.head.as_deref(),
            }),
        )
    } else {
        let ask: Ask = serde_json::from_value(request.body.clone()).map_err(invalid)?;
        if ask.schema_version != 1 || ask.number == 0 {
            return Err("Give Dure a pull request number.".into());
        }
        if ask
            .backend
            .as_deref()
            .is_some_and(|id| !dure_backend_client::valid_profile_id(id))
        {
            return Err("Give Dure a valid backend ID.".into());
        }
        backend = ask.backend;
        (ask.agent_id, ask.reader_id, ask.number, None)
    };
    let history = state
        .store
        .pull_request_events_of_agent(&author)
        .await
        .map_err(failed)?;
    let mut openings = history.iter().map(|r| &r.event).filter(|e| {
        e.kind == PullRequestEventKindV1::Opened
            && e.subject.agent_id == author
            && e.pull_request.number == n
    });
    let event = openings
        .next()
        .ok_or_else(|| format!("Dure hasn't seen this agent open PR #{n}."))?;
    if openings.next().is_some() {
        return Err(format!(
            "More than one repository has a PR #{n} for this agent."
        ));
    }
    let version = state
        .store
        .review_version(&event.event_id)
        .await
        .map_err(failed)?;
    let (revision, checkout) = live(state, event).await?;
    if !person
        && reply.is_some()
        && agent_process::of_the_agent(state, &reader, peer)
            .await
            .is_err()
    {
        return Err(PROCESS.into());
    }
    let current = state
        .store
        .review_at(&event.event_id, &revision.head_ref_oid)
        .await
        .map_err(failed)?;
    if reply.is_none() {
        // A decision survives its reader. A queued question can itself be
        // starting the reader, before there is a session root to check.
        if let Some(q) = &current
            && q.details.base == revision.base_ref_name
            && (q.state != "waiting" || (q.reader == reader && delivering(state, q)))
        {
            let (_, name) = names(state, &author, &q.reader).await?;
            if q.reader != reader {
                return Err(said(&name, q));
            }
            return Ok(result(q, &name, false));
        }
        independent(state, &author, &reader, n).await?;
        available(state, &author, &reader).await?;
    }
    decide(
        state,
        event,
        &reader,
        &revision,
        Observation {
            files: if reply.is_none() {
                owned_files(state, Some(&checkout), &revision).await
            } else {
                None
            },
            current,
            version,
            checkout: Some(checkout),
            project: None,
            backend,
        },
        reply,
    )
    .await
}

pub(crate) fn readable(pull: Option<&HeadPullRequest>) -> Result<&HeadRevision, String> {
    let pr = pull.ok_or(UNREAD)?;
    let rev = open_head(pr)?;
    if rev.is_draft {
        return Err(format!("PR #{} is still a draft.", pr.number));
    }
    Ok(rev)
}

// A push to a draft also makes a queued question on the old head obsolete.
fn open_head(pr: &HeadPullRequest) -> Result<&HeadRevision, String> {
    if pr.merged_at.is_some() || pr.state == "MERGED" {
        return Err(format!("PR #{} has already merged.", pr.number));
    }
    if pr.state == "CLOSED" || pr.closed_at.is_some() {
        return Err(format!("PR #{} is closed.", pr.number));
    }
    if pr.is_cross_repository {
        return Err("Pull requests from forks aren't supported yet.".into());
    }
    let rev = pr.revision.as_ref().ok_or(UNREAD)?;
    if pr.state != "OPEN"
        || !matches!(rev.head_ref_oid.len(), 40 | 64)
        || !rev
            .head_ref_oid
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        || rev.head_ref_oid.bytes().all(|c| c == b'0')
    {
        return Err(UNREAD.into());
    }
    Ok(rev)
}

struct Opening {
    project: String,
    checkout: Option<String>,
    repository: Option<String>,
}

async fn opening_source(
    state: &ServiceState,
    event: &PullRequestEventV1,
) -> Result<Opening, String> {
    // An app-launched agent can claim a branch without ever having a Run.
    // Use the same registered workspace the observer verified for the claim.
    if event.source == PullRequestSourceV1::Claim {
        let agent = state
            .store
            .agent(&event.subject.agent_id)
            .await
            .map_err(failed)?
            .ok_or(UNREAD)?;
        let workspace = state
            .store
            .workspace(&agent.workspace_id)
            .await
            .map_err(failed)?
            .ok_or(UNREAD)?;
        if !Path::new(&workspace.root_path).is_absolute() {
            return Err(UNREAD.into());
        }
        return Ok(Opening {
            project: workspace.project_id.to_string(),
            repository: Some(workspace.root_path.clone()),
            checkout: Some(workspace.root_path),
        });
    }
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(&event.subject.agent_id)
        .await
        .map_err(failed)?
        .ok_or(UNREAD)?;
    if receipt.operation_id != event.subject.run {
        return Err(UNREAD.into());
    }
    let checkout = receipt.checkout_registration.map(|r| r.instance);
    Ok(Opening {
        project: receipt.plan.authority.project_id.to_string(),
        repository: checkout.as_ref().map(|c| c.git_common_dir.clone()),
        checkout: checkout.map(|c| c.canonical_path),
    })
}

async fn live(
    state: &ServiceState,
    event: &PullRequestEventV1,
) -> Result<(HeadRevision, String), String> {
    let pr = &event.pull_request;
    let source = opening_source(state, event).await?;
    let repository = source.repository.ok_or(UNREAD)?;
    let checkout = source.checkout.ok_or(UNREAD)?;
    let query = HeadPullRequestQuery::new([pr.head_branch.as_str()]).with_revision();
    let page = state
        .pull_requests
        .forge
        .head_pull_requests(Path::new(&repository), &query)
        .await
        .map_err(|_| UNREAD)?;
    if !page.repository.eq_ignore_ascii_case(&pr.repository) {
        return Err(UNREAD.into());
    }
    let pull = page
        .branches
        .iter()
        .filter(|(b, _)| b == &pr.head_branch)
        .flat_map(|(_, items)| items)
        .find(|p| p.number == pr.number && p.url == pr.url);
    Ok((readable(pull)?.clone(), checkout))
}

async fn names(
    state: &ServiceState,
    author: &AgentIdV1,
    reader: &AgentIdV1,
) -> Result<(String, String), String> {
    let ids = [author.clone(), reader.clone()];
    let parents = run_parents(&state.store, ids.clone())
        .await
        .map_err(failed)?;
    let names = agent_name::called(&state.store, &ids, parents.names)
        .await
        .map_err(failed)?;
    let name = |id: &AgentIdV1| {
        names
            .get(id)
            .cloned()
            .flatten()
            .unwrap_or_else(|| id.as_str().to_string())
    };
    Ok((name(author), name(reader)))
}

pub(crate) async fn independent(
    state: &ServiceState,
    author: &AgentIdV1,
    reader: &AgentIdV1,
    n: u64,
) -> Result<(), String> {
    match related(state, author, reader, n).await? {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

async fn related(
    state: &ServiceState,
    author: &AgentIdV1,
    reader: &AgentIdV1,
    n: u64,
) -> Result<Option<String>, String> {
    if reader == author {
        return Ok(Some(format!("The author can't answer for PR #{n}.")));
    }
    if !state
        .store
        .review_agent_present(reader)
        .await
        .map_err(failed)?
    {
        return Err("This reader is no longer here.".into());
    }
    let (a, r) = names(state, author, reader).await?;
    let routes = state.store.notice_parents().await.map_err(failed)?;
    for (child, other, from, to) in [(reader, author, &a, &r), (author, reader, &r, &a)] {
        let mut pending = vec![(child.clone(), false)];
        let mut seen = BTreeSet::new();
        while let Some((at, moved)) = pending.pop() {
            if !seen.insert(at.clone()) {
                continue;
            }
            if seen.len() > 256 {
                return Err(failed(()));
            }
            if &at == other {
                return Ok(Some(if moved {
                    format!("{to} reports to {from}, so {r} can't answer for PR #{n}.")
                } else {
                    format!("{from} started {to}, so {r} can't answer for PR #{n}.")
                }));
            }
            if let Some(parent) = routes.get(&at) {
                pending.push((parent.clone(), true));
            }
            let links = run_parents(&state.store, [at.clone()])
                .await
                .map_err(failed)?;
            if !links.unread.is_empty() {
                return Err("Dure can't tell who started these agents.".into());
            }
            let original = match links.parents.into_iter().next().map(|(_, p)| p) {
                Some(RunParent::Agent(id) | RunParent::Session { lead: Some(id), .. }) => id,
                Some(RunParent::Session {
                    session,
                    lead: None,
                }) => {
                    // A person's own session has no agent. More than one
                    // possible parent, however, cannot prove independence.
                    let owners = state
                        .store
                        .recorded_session_agents(&[session])
                        .await
                        .map_err(failed)?;
                    if owners.iter().filter(|(_, owner)| owner != &at).count() > 1 {
                        return Err("Dure can't tell who started these agents.".into());
                    }
                    first_was_a_persons(state, &at).await?;
                    continue;
                }
                None => {
                    first_was_a_persons(state, &at).await?;
                    continue;
                }
            };
            pending.push((original, moved));
        }
    }
    Ok(None)
}

/// A start can be recorded as an agent's without saying which agent it was.
async fn first_was_a_persons(state: &ServiceState, agent: &AgentIdV1) -> Result<(), String> {
    if state
        .store
        .review_agent_started_by_agent(agent)
        .await
        .map_err(failed)?
    {
        return Err("Dure can't tell who started these agents.".into());
    }
    Ok(())
}

pub(crate) async fn available(
    state: &ServiceState,
    author: &AgentIdV1,
    reader: &AgentIdV1,
) -> Result<(), String> {
    let (_, name) = names(state, author, reader).await?;
    can_answer(state, reader, &name).await
}

async fn supported(state: &ServiceState, reader: &AgentIdV1, name: &str) -> Result<(), String> {
    if !cfg!(any(target_os = "macos", target_os = "linux"))
        || state
            .store
            .agent_runs_in_cloud(reader)
            .await
            .map_err(failed)?
    {
        return Err(format!(
            "{name} can't answer here. Choose a local reader on Linux or macOS."
        ));
    }
    Ok(())
}

async fn can_answer(state: &ServiceState, reader: &AgentIdV1, name: &str) -> Result<(), String> {
    use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
    supported(state, reader, name).await?;
    if let Ok(AgentRuntimeObservedV1::Transitioning { transition, .. }) =
        read_from(&state.store, reader).await
        && transition.is_dormant()
    {
        if transition.dormant_conversation().is_some()
            || crate::agent_runtime_transition_apply::deferred::rests_for_a_message(state, reader)
                .await
                .is_some()
        {
            return Ok(());
        }
        return Err(format!(
            "{name} can't be woken by a message. Start it or choose another reader."
        ));
    }
    if let Ok(root) = agent_process::session_root(state, reader).await {
        #[cfg(test)]
        if state
            .phone_hub
            .secrets
            .test()
            .roots
            .contains_key(reader.as_str())
        {
            return Ok(());
        }
        if tokio::task::spawn_blocking(move || {
            hmux_client::exact_local_process_generation(root.process_id).ok() == Some(root)
        })
        .await
        .unwrap_or(false)
        {
            return Ok(());
        }
    }
    Err(format!(
        "{name} can't answer until it is restarted. Restart it or choose another reader."
    ))
}

async fn owned_files(
    _state: &ServiceState,
    checkout: Option<&str>,
    rev: &HeadRevision,
) -> Option<Vec<String>> {
    let dir = checkout?.to_owned();
    #[cfg(test)]
    _state
        .pull_requests
        .comparisons
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let rev = rev.clone();
    tokio::task::spawn_blocking(move || {
        dure_git_checkout::changed_owned_files(
            Path::new(&dir),
            &rev.base_ref_oid,
            &rev.base_ref_name,
            &rev.head_ref_oid,
        )
    })
    .await
    .ok()
    .flatten()
}

pub(crate) struct Observation {
    pub files: Option<Vec<String>>,
    pub current: Option<Review>,
    pub project: Option<String>,
    pub version: i64,
    pub checkout: Option<String>,
    pub backend: Option<String>,
}

pub(crate) struct Reply<'a> {
    pub old: &'a Review,
    pub choice: &'a str,
    pub reason: Option<String>,
    pub person_head: Option<&'a str>,
}

pub(crate) async fn decide(
    state: &ServiceState,
    event: &PullRequestEventV1,
    reader: &AgentIdV1,
    rev: &HeadRevision,
    mut observation: Observation,
    answer: Option<Reply<'_>>,
) -> Result<Value, String> {
    let store = &state.store;
    let (_, name) = names(state, &event.subject.agent_id, reader).await?;
    let now = crate::now_ms().map_err(failed)?;
    let head = &rev.head_ref_oid;
    let mut reissue = None;
    let mut retried = false;
    let stale = |current: Option<&Review>, person: bool| {
        if let Some(q) = current
            && q.reader == *reader
            && q.by_person == person
            && q.details.base == rev.base_ref_name
            && q.details.proof.is_some()
        {
            return format!(
                "Your yes carried over to {}. To change it, answer question {}.",
                &head[..7],
                q.id
            );
        }
        if let Some(q) = current
            && person
            && q.reader == *reader
            && !q.by_person
            && q.state != "waiting"
            && q.details.base == rev.base_ref_name
        {
            return said(&name, q);
        }
        format!(
            "PR #{} now waits for {name}'s yes on {} against {}.",
            event.pull_request.number,
            &head[..7],
            rev.base_ref_name
        )
    };
    let moved = |q: &Review| {
        json!({"schemaVersion":1,"state":"moved","base":rev.base_ref_name,
            "question":waiting_question(q, &name)})
    };
    let mut follows = false;
    if let Some(reply) = &answer {
        let old = reply.old;
        let person = reply.person_head.is_some();
        if old.by_person && !person {
            return Err(format!(
                "The person already answered for PR #{} at {}.",
                old.details.number,
                &old.head[..7]
            ));
        }
        // The card can be a minute old. The person never saw this answer.
        if person && old.state != "waiting" && !old.by_person {
            return Err(said(&name, old));
        }
        if old.opening != event.event_id || reply.person_head.is_some_and(|shown| shown != old.head)
        {
            return Err(stale(observation.current.as_ref(), person));
        }
        if &old.head != head || old.details.base != rev.base_ref_name {
            // Only the person's card follows the PR, never the answer. The
            // observer may already have asked about the new revision.
            if !person || old.state != "waiting" {
                return Err(stale(observation.current.as_ref(), person));
            }
            if let Some(q) = observation.current.as_ref().filter(|q| {
                q.reader == *reader
                    && q.state == "waiting"
                    && q.delivery != "cancelled"
                    && q.details.base == rev.base_ref_name
            }) {
                return Ok(moved(q));
            }
            if old.revision != observation.version {
                return Err(stale(observation.current.as_ref(), person));
            }
            observation.files = owned_files(state, observation.checkout.as_deref(), rev).await;
            if old.details.project.is_some()
                && observation.files.as_ref().is_some_and(Vec::is_empty)
            {
                store
                    .retire_review(&old.opening, head, Some(old.revision))
                    .await
                    .map_err(failed)?;
                return Err(stale(observation.current.as_ref(), person));
            }
            observation.project = old.details.project.clone();
            observation.backend = old.details.backend.clone();
            follows = true;
        }
    }
    let q = if let Some(Reply {
        old,
        choice,
        reason,
        person_head,
    }) = answer.filter(|_| !follows)
    {
        let person = person_head.is_some();
        if let Some(current) = &observation.current
            && current.id == old.id
            && current.by_person == person
            && current.state == choice
            && current.details.reason == reason
        {
            if current.delivery != "uncertain" || delivering(state, current) {
                return Ok(result(current, &name, false));
            }
            reissue = Some(current.revision);
        }
        let mut q = old.clone();
        q.by_person = person;
        q.state = choice.into();
        q.details.reason = reason;
        q.details.answered = Some(now);
        q.details.proof = None;
        q
    } else {
        let mut q = Review::ask(
            event,
            reader.clone(),
            head.clone(),
            rev.base_ref_name.clone(),
            store
                .unanswered_since(&event.event_id, reader)
                .await
                .map_err(failed)?
                .unwrap_or(now),
        );
        q.details.files = observation.files;
        if let Some(files) = &mut q.details.files
            && files.len() > LISTED_FILES
        {
            q.details.more_files = Some(files.len() - LISTED_FILES);
            files.truncate(LISTED_FILES);
        }
        q.details.backend = observation.backend;
        q.details.project = observation.project;
        if let Some(current) = observation.current {
            if current.reader == *reader && current.details.base == rev.base_ref_name {
                if current.state == "waiting"
                    && matches!(current.delivery.as_str(), "cancelled" | "uncertain")
                    && !delivering(state, &current)
                {
                    reissue = Some(current.revision);
                    retried = current.delivery == "uncertain";
                }
                q.details.previous = current.details.previous;
                q.details.previous_by_person = current.details.previous_by_person;
            }
        } else if let Some(old) = store
            .latest_yes(&event.event_id, reader, &rev.base_ref_name)
            .await
            .map_err(failed)?
        {
            q.details.previous = Some(old.head.clone());
            q.details.previous_by_person = old.by_person;
            if let Some(dir) = observation.checkout
                && !rev.base_ref_name.is_empty()
            {
                let (next, remote) = (head.clone(), rev.base_ref_oid.clone());
                let proof = tokio::task::spawn_blocking(move || {
                    let scratch = tempfile::tempdir().ok()?;
                    dure_git_checkout::clean_review_merge(
                        Path::new(&dir),
                        scratch.path(),
                        &old.head,
                        &next,
                        &remote,
                    )
                })
                .await
                .ok()
                .flatten();
                if let Some((second, tree)) = proof {
                    q.state = "yes".into();
                    q.by_person = old.by_person;
                    q.details.answered = old.details.answered;
                    q.details.proof = Some(
                        json!({"first":q.details.previous,"second":second,"remoteBase":rev.base_ref_oid,"tree":tree}),
                    );
                }
            }
        }
        q
    };
    if !state.is_mutation_authority() {
        return Err(failed(()));
    }
    let saved = store
        .save_review(&q, observation.version, reissue)
        .await
        .map_err(failed)?
        .ok_or("The review changed while Dure checked GitHub. Try again.")?;
    state.pull_requests.review_changed.notify_one();
    if follows {
        return if saved.state == "waiting" {
            Ok(moved(&saved))
        } else {
            Err(stale(Some(&saved), true))
        };
    }
    Ok(result(&saved, &name, retried))
}

fn result(q: &Review, name: &str, retried: bool) -> Value {
    let d = &q.details;
    let mut result = json!({"schemaVersion":1,"id":q.id.to_string(),"number":d.number,"head":q.head,"reader":name,"state":q.state,
        "reason":d.reason,"previous":d.previous,"proof":d.proof,"retried":retried});
    if q.by_person {
        result["answeredBy"] = json!("person");
    }
    if d.previous_by_person {
        result["previousAnsweredBy"] = json!("person");
    }
    result
}

fn message_ids(q: &Review, sequence: i64) -> InboxMessageIds {
    follow::ids(&q.details.url, "manual", sequence)
}

// The durable mark precedes typing. While this Host still owns that
// attempt, a repeated command must leave its message alone.
fn delivering(state: &ServiceState, q: &Review) -> bool {
    match q.delivery.as_str() {
        "waiting" | "retry" => true,
        "uncertain" => matches!(
            state
                .typed_messages
                .attempt(&message_ids(q, q.revision).input_id),
            Attempt::Typing | Attempt::Held | Attempt::Accepted
        ),
        _ => false,
    }
}

fn message(q: &Review, sequence: i64, author: &str, name: &str) -> InboxMessage {
    let d = &q.details;
    let (n, url, head, id) = (d.number, &d.url, &q.head, q.id);
    let flag = d
        .backend
        .as_ref()
        .map(|id| format!(" --backend {id}"))
        .unwrap_or_default();
    let text = match q.state.as_str() {
        "waiting" => format!(
            "{author} asks you to review PR #{n} ({url}) at {head}.\nThis request grants no permission to push or merge.\ndure runs answer {id} yes{flag}\ndure runs answer {id} not-yet \"REASON\"{flag}"
        ),
        "notice" if q.delivery == "uncertain" => format!(
            "Dure can't tell whether {name} got the question about PR #{n} on {}. Don't merge yet. Ask again: dure runs review {} {n} --reader {}{flag}",
            &head[..7],
            d.author,
            q.reader
        ),
        "notice" => format!(
            "PR #{n} waits for {name}'s yes on {}. Don't merge yet.",
            &head[..7]
        ),
        "blocked" => {
            let why = d.reason.as_deref().unwrap_or_default();
            if d.author == q.reader {
                format!("{name} is the reader. {why}")
            } else {
                why.into()
            }
        }
        "yes" if q.by_person => format!("The person said yes to PR #{n} ({url}) at {head}."),
        "yes" => format!("{name} said yes to PR #{n} ({url}) at {head}."),
        _ => format!(
            "Not yet from {} on PR #{n} ({url}) at {head}: \"{}\"",
            if q.by_person { "the person" } else { name },
            d.reason.as_deref().unwrap_or_default()
        ),
    };
    InboxMessage {
        ids: message_ids(q, sequence),
        title: format!("Review of PR #{n}"),
        markdown: text,
        hearing: Hearing::NextTurn,
        from: None,
        chat_notice: None,
    }
}

async fn send(state: &ServiceState, id: i64, q: &Review) -> Result<(), DomainStoreErrorV1> {
    let store = &state.store;
    let agent = if q.state == "waiting" {
        &q.reader
    } else {
        &q.details.author
    };
    let gone = if q.state == "waiting" && q.details.project.is_some() {
        let Ok(ended) = automatic::ended(state, agent).await else {
            return Ok(());
        };
        ended
    } else {
        !store.review_agent_present(agent).await?
    };
    if gone {
        let status = if q.state == "waiting" {
            "reader_ended"
        } else {
            "cancelled"
        };
        store.review_delivery(id, status, 0).await?;
        return Ok(());
    }
    let recipient = ChildParent::Agent {
        agent_id: agent.clone(),
        session: None,
    };
    let inbox = AgentInbox::waking(state, &recipient).await;
    let status = if matches!(&inbox, Err(e) if e.code == "agent_inbox_busy") {
        "waiting"
    } else if let Ok(Some(inbox)) = inbox
        && let Ok((author, reader)) = names(state, &q.details.author, &q.reader).await
    {
        if !state.is_mutation_authority()
            || !matches!(
                store.message_delivery(id).await?.as_deref(),
                Some("waiting" | "retry")
            )
        {
            return Ok(());
        }
        let msg = message(q, id, &author, &reader);
        let key = msg.ids.input_id.clone();
        match inbox
            .deliver_with(state, msg, false, Some(Typing::Review(id)), None)
            .await
        {
            Ok(())
                if state.typed_messages.attempt(&key) != Attempt::Accepted
                    && store.message_delivery(id).await?.as_deref() == Some("uncertain") =>
            {
                return Ok(());
            }
            Ok(()) => "told",
            Err(e) if e.code == "agent_inbox_busy" => "waiting",
            Err(e) if e.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => "uncertain",
            Err(_) => "retry",
        }
    } else {
        "retry"
    };
    if let Ok(now) = crate::now_ms() {
        if store.review_delivery(id, status, now).await?
            && status == "told"
            && q.state == "waiting"
            && q.details.project.is_some()
        {
            state.pull_requests.review_changed.notify_one();
        }
    }
    Ok(())
}

pub(crate) async fn resume(state: &ServiceState) -> Result<(), DomainStoreErrorV1> {
    let Ok(now) = crate::now_ms() else {
        return Ok(());
    };
    let mut held = BTreeSet::new();
    for item in state.store.pending_reviews(now).await? {
        if !state.is_mutation_authority() {
            break;
        }
        // The notice immediately follows its question in queue order.
        // A Host still typing or holding the first prompt owns that attempt.
        let q = &item.question;
        if q.state == "notice" && q.delivery == "uncertain" && delivering(state, q) {
            held.insert(q.reader.clone());
            continue;
        }
        if q.state == "waiting" && q.details.project.is_some() && held.contains(&q.reader) {
            continue;
        }
        send(state, item.id, q).await?;
    }
    Ok(())
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    // Once a day, remove questions and deliveries for pull requests that
    // have remained closed or merged for more than 90 days.
    let mut sweep = 0;
    loop {
        if state.is_mutation_authority() {
            if let Ok(now) = crate::now_ms()
                && now >= sweep
                && state.store.sweep_reviews(now).await.is_ok()
            {
                sweep = now + 86_400_000;
            }
            let _ = resume(&state).await;
        }
        tokio::select! {
            _ = state.pull_requests.review_changed.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(15)) => {},
        }
    }
}
