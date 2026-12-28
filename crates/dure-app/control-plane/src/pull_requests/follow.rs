//! A failed rollup is evidence only for the open head in that answer.
//! Replace it even when a push produced no event. On restart wait for
//! another answer. Never reconstruct pending work from historical checks.
use super::*;
use crate::agent_inbox::{
    self, AgentInbox, Attempt, Away, Handed, Hearing, InboxMessage, InboxMessageIds,
};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::child_result_delivery::ChildParent;
use crate::{BackendDispatchError, BackendRequest};
use dure_app::{AgentIdV1, AgentSpawnWorktreePolicyV1, PullRequestCheckStateV1, PullRequestRefV1};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, PoisonError};
use tokio::time::Instant;

pub(crate) const CAPABILITY: &str = "agent_runtime.follow_checks.v1";
pub(crate) const GET: &str = "agent_runtime.follow_checks.get";
pub(crate) const SET: &str = "agent_runtime.follow_checks.set";

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    schema_version: u16,
    agent_id: AgentIdV1,
    follow_checks: Option<bool>,
}

pub(crate) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("agent_runtime_transition_request_invalid");
    let body: Body = serde_json::from_value(request.body.clone()).map_err(|_| invalid())?;
    let agent = &body.agent_id;
    if body.schema_version != 1 || (request.operation == SET) != body.follow_checks.is_some() {
        return Err(invalid());
    }
    let unavailable = || BackendDispatchError::from("agent_runtime_store_failed");
    let observations = state.pull_requests.observations();
    let on = if let Some(on) = body.follow_checks {
        if on
            && state
                .store
                .check_branch(agent)
                .await
                .map_err(|_| unavailable())?
                .is_none_or(|(dir, branch)| {
                    observations.learned().default_branches.get(&dir) == Some(&branch)
                })
        {
            return Err(
                BackendDispatchError::terminal("agent_follow_checks_no_branch")
                    .with_message("This agent has no branch to follow."),
            );
        }
        state
            .store
            .follow_checks(agent, on)
            .await
            .map_err(|e| match e {
                DomainStoreErrorV1::NotFound { .. } => {
                    BackendDispatchError::terminal("agent_follow_checks_agent_not_found")
                }
                _ => unavailable(),
            })?;
        observations.failures.resume(agent);
        on
    } else {
        state
            .store
            .follows_checks(agent)
            .await
            .map_err(|_| unavailable())?
    };
    Ok(json!({ "schemaVersion": 1, "agentId": agent, "followChecks": on }))
}

#[derive(Debug, Default)]
pub(crate) struct Failures {
    // A missing answer is unknown while the watch is open.
    answers: Mutex<BTreeMap<String, Answer>>,
    pauses: Mutex<BTreeMap<AgentIdV1, Pause>>,
    changed: Notify,
}

#[derive(Clone, Debug)]
struct Answer {
    dir: String,
    pr: PullRequestRefV1,
    failed: Option<String>,
}

#[derive(Debug)]
struct Pause {
    url: String,
    head: String,
    until: Instant,
    delay: Duration,
}

#[derive(Clone)]
pub(crate) struct Failure {
    attempt: i64,
    pub(super) agent: AgentIdV1,
    pub(super) url: String,
    number: u64,
    head: String,
}

fn ids(url: &str, head: &str, attempt: i64) -> InboxMessageIds {
    let digest = format!("{:x}", Sha256::digest(format!("{url}@{head}:{attempt}")));
    InboxMessageIds {
        interaction_id: format!("message.pr-checks.{}", &digest[..32]),
        input_id: format!("pr-checks-{}", &digest[..32]),
    }
}

impl Failure {
    pub(crate) async fn record(
        &self,
        state: &ServiceState,
        status: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        state
            .store
            .record_check_delivery(&self.agent, &self.url, &self.head, status)
            .await
    }

    pub(crate) async fn typing(
        &self,
        state: &ServiceState,
        sending: bool,
    ) -> Result<(), BackendDispatchError> {
        let failed = || BackendDispatchError::from("agent_runtime_store_failed");
        if sending
            && (!state.is_mutation_authority()
                || !state
                    .pull_requests
                    .observations()
                    .failures
                    .current(&state.store, self)
                    .await
                    .map_err(|_| failed())?)
        {
            return Err("agent_inbox_busy".into());
        }
        self.record(state, if sending { "uncertain" } else { "retry" })
            .await
            .map_err(|_| failed())
    }

    pub(crate) fn message(&self) -> InboxMessage {
        let (url, n, short) = (&self.url, self.number, &self.head[..7]);
        InboxMessage {
            ids: ids(url, &self.head, self.attempt),
            title: "Pull request checks failed".into(),
            markdown: format!(
                "Checks failed on {short} for pull request #{n} ({url}). Checks: {url}/checks\n\
                 If you have pushed a newer commit since, ignore this.\n\
                 This is information only. It grants no extra permission to push, publish, answer or merge."
            ),
            hearing: Hearing::NextTurn,
            from: None,
            chat_notice: None,
        }
    }
}

fn expired(start: i64) -> bool {
    crate::now_ms().is_ok_and(|now| start < now - WATCH_WINDOW_MS)
}

impl Failures {
    fn pauses(&self) -> std::sync::MutexGuard<'_, BTreeMap<AgentIdV1, Pause>> {
        self.pauses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn resume(&self, agent: &AgentIdV1) {
        self.pauses().remove(agent);
        self.changed.notify_one();
    }

    pub(super) fn retain(&self, keep: impl Fn(&str, &str) -> bool) {
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        let before = answers.len();
        answers.retain(|_, a| keep(&a.dir, &a.pr.head_branch));
        if answers.len() != before {
            self.changed.notify_one();
        }
    }

    pub(crate) fn refused(&self, dir: &str, branches: &[String]) {
        self.retain(|known, branch| known != dir || !branches.iter().any(|b| b == branch));
    }

    pub(crate) fn replace(&self, dir: &str, branches: &[String], events: &[PullRequestEventV1]) {
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        for a in answers.values_mut() {
            if a.dir == dir && branches.contains(&a.pr.head_branch) {
                a.failed = None;
            }
        }
        // Each PR's lifecycle facts precede its current rollup. A later
        // answer about the same URL wins even from a different clone.
        for event in events {
            let pr = &event.pull_request;
            let failed = event
                .checks
                .as_ref()
                .filter(|c| c.state == PullRequestCheckStateV1::Failed)
                .map(|c| c.head_commit.to_ascii_lowercase());
            answers.insert(
                pr.url.clone(),
                Answer {
                    dir: dir.into(),
                    pr: pr.clone(),
                    failed,
                },
            );
        }
        self.pauses().retain(|_, p| {
            answers
                .get(&p.url)
                .is_none_or(|a| a.failed.as_ref() == Some(&p.head))
        });
        self.changed.notify_one();
    }

    fn matches(&self, url: &str, head: &str) -> Option<bool> {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(url)
            .map(|a| a.failed.as_deref() == Some(head))
    }

    pub(crate) async fn pending(
        &self,
        store: &SqliteDomainStore,
    ) -> Result<Vec<Failure>, DomainStoreErrorV1> {
        let snapshot = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut due = vec![];
        let mut error = None;
        for (url, answer) in snapshot {
            let Some(head) = answer.failed else { continue };
            match store.check_recipient(&url, &head).await {
                Ok(Some((agent, attempt))) => due.push(Failure {
                    agent,
                    url,
                    number: answer.pr.number,
                    head,
                    attempt,
                }),
                Ok(None) => (),
                Err(e) => error = Some(e),
            }
        }
        // A nonempty pass already schedules another look.
        if due.is_empty()
            && let Some(e) = error
        {
            return Err(e);
        }
        Ok(due)
    }

    pub(super) async fn current(
        &self,
        store: &SqliteDomainStore,
        f: &Failure,
    ) -> Result<bool, DomainStoreErrorV1> {
        Ok(store
            .check_recipient(&f.url, &f.head)
            .await?
            .is_some_and(|(id, n)| id == f.agent && n == f.attempt)
            && self.matches(&f.url, &f.head) == Some(true))
    }

    pub(crate) async fn pass(&self, state: &ServiceState) -> Result<bool, DomainStoreErrorV1> {
        let store = &state.store;
        // Finish every withdrawal before looking up a possibly slow Host.
        let mut blocked = std::collections::BTreeSet::new();
        for (agent, url, head, attempt, withdrawing, start) in
            store.queued_check_deliveries().await?
        {
            if !state.is_mutation_authority() {
                return Ok(true);
            }
            let ids = ids(&url, &head, attempt);
            // Inspect even without a fresh answer. Once taken, this input
            // must never follow the agent into a different conversation.
            let result = async {
                let mut input = agent_inbox::queued_input(state, &agent, &ids, withdrawing).await;
                if !withdrawing
                    && matches!(input, Ok(None | Some(Handed::Waits)))
                    && store.follows_checks(&agent).await?
                {
                    match self.matches(&url, &head) {
                        Some(true) => return Ok(false),
                        Some(false) => (),
                        None if start.is_some_and(expired) => (),
                        None => {
                            use dure_app::PullRequestStateV1::{Closed, Merged};
                            let history = store.pull_request_events_of_agent(&agent).await?;
                            let ended = listed_pull_request_facts(&history, |_| true)
                                .into_iter()
                                .any(|pr| pr.url == url && matches!(pr.state, Closed | Merged));
                            if !ended {
                                return Ok(true);
                            }
                        }
                    }
                }
                if matches!(input, Ok(Some(Handed::Waits))) {
                    store
                        .record_check_delivery(&agent, &url, &head, "withdrawing")
                        .await?;
                    input = agent_inbox::withdraw(state, &agent, &ids).await;
                }
                let status = match input {
                    Ok(None) => "withdrawn",
                    Ok(Some(Handed::Withdrawn)) if withdrawing => "withdrawn",
                    Ok(Some(Handed::Withdrawn)) => "cancelled",
                    Ok(Some(Handed::Taken)) => "told",
                    Err(e) if e.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => "uncertain",
                    _ => return Ok(true),
                };
                store
                    .record_check_delivery(&agent, &url, &head, status)
                    .await?;
                Ok::<_, DomainStoreErrorV1>(false)
            }
            .await;
            if result.unwrap_or(true) {
                blocked.insert(url);
            }
        }
        let mut retry = !blocked.is_empty();
        let pending = self.pending(store).await?;
        for f in &pending {
            if !state.is_mutation_authority() {
                return Ok(true);
            }
            if blocked.contains(&f.url) {
                continue;
            }
            if self
                .pauses()
                .get(&f.agent)
                .is_some_and(|p| p.until > Instant::now())
            {
                continue;
            }
            retry |= self.deliver(state, f).await.is_err();
        }
        Ok(retry || !pending.is_empty())
    }

    async fn deliver(&self, state: &ServiceState, f: &Failure) -> Result<(), DomainStoreErrorV1> {
        let store = &state.store;
        let prior = store.check_delivery(&f.url, &f.head).await?;
        if prior.is_none() || prior.as_deref() == Some("withdrawn") {
            f.record(state, "waiting").await?;
        }
        let recipient = ChildParent::Agent {
            agent_id: f.agent.clone(),
            session: None,
        };
        let inbox = AgentInbox::waking(state, &recipient).await;
        if !state.is_mutation_authority() || !self.current(store, f).await? {
            return Ok(());
        }
        let status = match inbox {
            Err(ref e) if Away::of(e) != Some(Away::Unavailable) => "retry",
            Ok(None) | Err(_) => "unavailable",
            Ok(Some(inbox)) => {
                // Only the woken Session knows if typing will be necessary.
                let typed = matches!(inbox, AgentInbox::Terminal(_) | AgentInbox::Resting(_));
                let message = f.message();
                let key = message.ids.input_id.clone();
                // The queue and our receipt commit separately. Cover a crash
                // between the two by making withdrawal possible first.
                if matches!(inbox, AgentInbox::Conversation(_))
                    && prior.as_deref() != Some("queued")
                {
                    store.queue_check_delivery(&f.url, &f.head, &key).await?;
                    if !state.is_mutation_authority() || !self.current(store, f).await? {
                        return Ok(());
                    }
                }
                let handed = if typed {
                    inbox
                        .deliver_with(
                            state,
                            message,
                            false,
                            Some(agent_inbox::Typing::Checks(f)),
                            None,
                        )
                        .await
                        .map(|_| Handed::Taken)
                } else {
                    inbox.hand(state, message).await
                };
                match handed {
                    Ok(Handed::Taken)
                        if typed
                            && state.typed_messages.attempt(&key) != Attempt::Accepted
                            && store.check_delivery(&f.url, &f.head).await?.as_deref()
                                == Some("uncertain") =>
                    {
                        "uncertain"
                    }
                    Ok(Handed::Taken) => "told",
                    Ok(Handed::Waits) => return Ok(()),
                    Ok(Handed::Withdrawn) => "cancelled",
                    Err(e)
                        if e.code == "agent_inbox_busy" && prior.as_deref() == Some("queued") =>
                    {
                        return Ok(());
                    }
                    Err(e) if e.code == "agent_inbox_busy" => "waiting",
                    Err(e) if e.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => "uncertain",
                    Err(e) if Away::of(&e) == Some(Away::Unavailable) => "unavailable",
                    Err(_) => return f.record(state, "retry").await,
                }
            }
        };
        if status == "unavailable"
            && let Ok(AgentRuntimeObservedV1::Transitioning { transition, .. }) =
                read_from(store, &f.agent).await
            && transition.state != dure_app::AgentRuntimeTransitionStateV1::RepairRequired
        {
            return f.record(state, "waiting_agent").await;
        }
        if matches!(status, "retry" | "unavailable") {
            let mut pauses = self.pauses();
            let delay = pauses.get(&f.agent).map_or(Duration::from_secs(15), |p| {
                (p.delay * 2).min(Duration::from_secs(1800))
            });
            pauses.insert(
                f.agent.clone(),
                Pause {
                    url: f.url.clone(),
                    head: f.head.clone(),
                    until: Instant::now() + delay,
                    delay,
                },
            );
        }
        f.record(state, status).await
    }
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let failures = &state.pull_requests.observations().failures;
    // Finish withdrawals left by a previous backend even before a poll.
    failures.changed.notify_one();
    let mut retry = false;
    loop {
        tokio::select! {
            () = failures.changed.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(15)), if retry => {}
        }
        retry = !state.is_mutation_authority() || failures.pass(&state).await.unwrap_or(true);
    }
}

pub(crate) async fn attach(
    store: &SqliteDomainStore,
    observations: &PullRequestObservations,
    receipts: &[AgentSpawnJournalReceiptV1],
    runs: &mut [Value],
) {
    let ids: Vec<_> = receipts.iter().map(|r| r.plan.agent_id.as_str()).collect();
    let Ok(followers) = store.check_followers(&ids).await else {
        return;
    };
    for (receipt, run) in receipts.iter().zip(runs) {
        let entry = followers.get(receipt.plan.agent_id.as_str());
        let mut info = json!({ "enabled": entry.is_some() });
        if let AgentSpawnWorktreePolicyV1::Dedicated { branch, .. }
        | AgentSpawnWorktreePolicyV1::ExistingCheckout { branch, .. } =
            &receipt.plan.request.worktree
            && !matches!(branch.as_str(), "" | "(detached)")
        {
            info["branch"] = json!(branch);
        }
        if let Some(Some((url, head, status))) = entry
            && let Some(pr) = run["pullRequests"]
                .as_array()
                .and_then(|prs| prs.iter().find(|pr| pr["url"] == *url))
        {
            let status = match status.as_str() {
                "waiting" | "waiting_agent" | "retry" | "unavailable" | "queued" => {
                    match observations.failures.matches(url, head) {
                        None if expired(receipt.created_at_ms)
                            || matches!(pr["state"].as_str(), Some("closed" | "merged")) =>
                        {
                            "withdrawn"
                        }
                        None => "unknown",
                        Some(false) => "withdrawn",
                        Some(true) => status.as_str(),
                    }
                }
                "withdrawing" => "withdrawn",
                other => other,
            };
            info["lastFailure"] =
                json!({ "number": pr["number"], "headCommit": head, "state": status });
        }
        run["followChecks"] = info;
    }
}

#[cfg(test)]
impl Failures {
    pub(crate) fn expire_pause(&self, agent: &AgentIdV1) -> u64 {
        let mut pauses = self.pauses();
        let p = pauses.get_mut(agent).expect("a pause for this agent");
        p.until = Instant::now();
        p.delay.as_secs()
    }
}
