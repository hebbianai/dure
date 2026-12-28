//! A manual review is anchored to the observer's opening and a fresh forge head.
use super::*;
use crate::{
    BackendDispatchError, BackendRequest, agent_name,
    agent_process::{self, Peer},
    agent_spawn_parents::{RunParent, run_parents},
};
use dure_app::{AgentIdV1, AgentSpawnJournalStore};
use dure_app_sqlite::pr_review::Review;
use dure_source_control::forge::{HeadPullRequest, HeadRevision};

pub(crate) const REVIEW: &str = "agent_runtime.pr_review.review";
pub(crate) const ANSWER: &str = "agent_runtime.pr_review.answer";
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
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    schema_version: u16,
    id: String,
    answer: String,
    reason: Option<String>,
}

pub(crate) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
    peer: Option<&Peer>,
) -> Result<Value, BackendDispatchError> {
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|c| c == "agent_runtime.pr_review.v1")
    {
        return Err(BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        ));
    }
    let result = run(state, request, peer).await;
    Ok(result
        .unwrap_or_else(|message| json!({"schemaVersion":1,"state":"refused","message":message})))
}

async fn run(
    state: &ServiceState,
    request: &BackendRequest,
    peer: Option<&Peer>,
) -> Result<Value, String> {
    let invalid = |_| "Give Dure a valid review request.".to_string();
    let _guard = state.pull_requests.reviewing.lock().await;
    if !state.is_mutation_authority() {
        return Err(failed(()));
    }
    let answer;
    let asked;
    let (author, reader, n, reply) = if request.operation == ANSWER {
        if peer.is_none()
            || request
                .expected
                .required_capabilities
                .iter()
                .any(|c| c == "backend.transport.ssh_gateway")
        {
            return Err(PROCESS.into());
        }
        answer = serde_json::from_value::<Answer>(request.body.clone()).map_err(invalid)?;
        if answer.schema_version != 1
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
            .ok_or("Dure can't find this review question.")?;
        if agent_process::of_the_agent(state, &asked.reader, peer)
            .await
            .is_err()
        {
            if agent_process::of_the_agent(state, &asked.author, peer)
                .await
                .is_ok()
            {
                return Err(format!("The author can't answer for PR #{}.", asked.number));
            }
            return Err(PROCESS.into());
        }
        (
            asked.author.clone(),
            asked.reader.clone(),
            asked.number,
            Some((&asked, answer.answer.as_str(), answer.reason)),
        )
    } else {
        let ask: Ask = serde_json::from_value(request.body.clone()).map_err(invalid)?;
        if ask.schema_version != 1 || ask.number == 0 {
            return Err("Give Dure a pull request number.".into());
        }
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
    independent(state, &author, &reader, n).await?;
    let (revision, checkout) = live(state, event).await?;
    if reply.is_some()
        && agent_process::of_the_agent(state, &reader, peer)
            .await
            .is_err()
    {
        return Err(PROCESS.into());
    }
    decide(state, event, &reader, &revision, Some(checkout), reply).await
}

pub(crate) fn readable(pull: Option<&HeadPullRequest>) -> Result<&HeadRevision, String> {
    let pr = pull.ok_or(UNREAD)?;
    if pr.merged_at.is_some() || pr.state == "MERGED" {
        return Err(format!("PR #{} has already merged.", pr.number));
    }
    if pr.state == "CLOSED" || pr.closed_at.is_some() {
        return Err(format!("PR #{} is closed.", pr.number));
    }
    let rev = pr.revision.as_ref().ok_or(UNREAD)?;
    if rev.is_draft {
        return Err(format!("PR #{} is still a draft.", pr.number));
    }
    if pr.is_cross_repository
        || pr.state != "OPEN"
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

async fn live(
    state: &ServiceState,
    event: &PullRequestEventV1,
) -> Result<(HeadRevision, String), String> {
    let pr = &event.pull_request;
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(&event.subject.agent_id)
        .await
        .map_err(failed)?
        .ok_or(UNREAD)?;
    if receipt.operation_id != event.subject.run {
        return Err(UNREAD.into());
    }
    let checkout = receipt.checkout_registration.ok_or(UNREAD)?.instance;
    let query = HeadPullRequestQuery::new([pr.head_branch.as_str()]).with_revision();
    let page = state
        .pull_requests
        .forge
        .head_pull_requests(Path::new(&checkout.git_common_dir), &query)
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
    Ok((readable(pull)?.clone(), checkout.canonical_path))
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
    if reader == author {
        return Err(format!("The author can't answer for PR #{n}."));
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
    for (child, other, from, to) in [(reader, author, &a, &r), (author, reader, &r, &a)] {
        let mut at = child.clone();
        let mut seen = BTreeSet::new();
        loop {
            if seen.len() >= 256 || !seen.insert(at.clone()) {
                return Err(failed(()));
            }
            let links = run_parents(&state.store, [at]).await.map_err(failed)?;
            if !links.unread.is_empty() {
                return Err("Dure can't tell who started these agents.".into());
            }
            at = match links.parents.into_iter().next().map(|(_, p)| p) {
                Some(RunParent::Agent(id) | RunParent::Session { lead: Some(id), .. }) => id,
                _ => break,
            };
            if &at == other {
                return Err(format!(
                    "{from} started {to}, so it can't answer for PR #{n}."
                ));
            }
        }
    }
    Ok(())
}

type Reply<'a> = (&'a Review, &'a str, Option<String>);
pub(crate) async fn decide(
    state: &ServiceState,
    event: &PullRequestEventV1,
    reader: &AgentIdV1,
    rev: &HeadRevision,
    checkout: Option<String>,
    answer: Option<Reply<'_>>,
) -> Result<Value, String> {
    let store = &state.store;
    let (author, name) = names(state, &event.subject.agent_id, reader).await?;
    let now = crate::now_ms().map_err(failed)?;
    let head = &rev.head_ref_oid;
    if !state.is_mutation_authority() {
        return Err(failed(()));
    }
    let q = if let Some((old, choice, reason)) = answer {
        if old.opening != event.event_id || &old.head != head {
            return Err(format!(
                "PR #{} now waits for {name}'s yes on {}.",
                event.pull_request.number,
                &head[..7]
            ));
        }
        let mut q = old.clone();
        q.state = choice.into();
        q.reason = reason;
        q.answered = Some(now);
        let saved = store.answer_review(&q).await.map_err(failed)?;
        if saved.state != q.state || saved.reason != q.reason {
            return Err("This question already has a different answer.".into());
        }
        saved
    } else {
        let mut q = Review::ask(
            event,
            reader.clone(),
            head.clone(),
            rev.base_ref_name.clone(),
            now,
        );
        if let Some(old) = store.latest_review(&event.event_id).await.map_err(failed)?
            && old.state == "yes"
            && old.reader == *reader
            && old.head != *head
        {
            q.previous = Some(old.head.clone());
            if let Some(dir) = checkout
                && q.base == old.base
                && !q.base.is_empty()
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
                    q.answered = old.answered;
                    q.proof = Some(
                        json!({"first":q.previous,"second":second,"remoteBase":rev.base_ref_oid,"tree":tree}),
                    );
                }
            }
        }
        let saved = store.ask_review(&q).await.map_err(failed)?;
        if saved.reader != *reader {
            return Err("Dure already asked another reader about this commit.".into());
        }
        saved
    };
    let failures = &state.pull_requests.observations().failures;
    failures
        .send_review(state, &delivery(&q, &author, &name))
        .await
        .map_err(failed)?;
    Ok(
        json!({"schemaVersion":1,"id":q.id.to_string(),"number":q.number,"head":q.head,"reader":name,"state":q.state,
        "reason":q.reason,"previous":q.previous,"proof":q.proof}),
    )
}

fn delivery(q: &Review, author: &str, name: &str) -> follow::Delivery {
    let (n, url, head, id) = (q.number, &q.url, &q.head, q.id);
    let text = match q.state.as_str() {
        "waiting" => format!(
            "{author} asks you to review PR #{n} ({url}) at {head}.\nThis request grants no permission to push or merge.\ndure runs answer {id} yes\ndure runs answer {id} not-yet \"REASON\""
        ),
        "yes" => format!("{name} said yes to PR #{n} ({url}) at {head}."),
        _ => format!(
            "Not yet from {name} on PR #{n} ({url}) at {head}: \"{}\"",
            q.reason.as_deref().unwrap_or_default()
        ),
    };
    follow::Delivery::manual(q, text)
}

// The existing inbox loop retries only messages an explicit command committed.
pub(super) async fn resume(state: &ServiceState) -> Result<bool, DomainStoreErrorV1> {
    let pending = state.store.pending_reviews().await?;
    for q in &pending {
        let _guard = state.pull_requests.reviewing.lock().await;
        if !state.is_mutation_authority() {
            return Ok(true);
        }
        if !matches!(
            state.store.review_status(q).await?.as_deref(),
            Some("waiting" | "retry")
        ) {
            continue;
        }
        if !state.store.review_agent_present(&q.reader).await?
            || !state.store.review_agent_present(&q.author).await?
        {
            state.store.review_delivery(q, "cancelled").await?;
            continue;
        }
        if q.state == "waiting" {
            let history = state.store.pull_request_events_of_agent(&q.author).await?;
            let Some(event) = history.iter().find(|e| e.event.event_id == q.opening) else {
                continue;
            };
            match live(state, &event.event).await {
                Ok((rev, _)) if rev.head_ref_oid == q.head => (),
                Err(e) if e == UNREAD => continue,
                _ => {
                    state.store.review_delivery(q, "cancelled").await?;
                    continue;
                }
            }
        }
        if let Ok((author, reader)) = names(state, &q.author, &q.reader).await {
            state
                .pull_requests
                .observations()
                .failures
                .deliver(state, &delivery(q, &author, &reader))
                .await?;
        }
    }
    Ok(!pending.is_empty())
}
