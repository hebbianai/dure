//! A failed rollup is evidence only for the open head in that answer.
//! Replace it even when a push produced no event. On restart wait for
//! another answer. Never reconstruct pending work from historical checks.
use super::*;
use crate::agent_inbox::{
    self, AgentInbox, Attempt, Away, Handed, Hearing, InboxMessage, InboxMessageIds,
};
use crate::child_result_delivery::ChildParent;
use crate::{BackendDispatchError, BackendRequest};
use dure_app::{AgentIdV1, AgentSpawnWorktreePolicyV1, PullRequestCheckStateV1, PullRequestRefV1};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, PoisonError};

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
    let invalid = || BackendDispatchError::terminal("backend_request_invalid");
    let body: Body = serde_json::from_value(request.body.clone()).map_err(|_| invalid())?;
    let agent = &body.agent_id;
    if body.schema_version != 1 || (request.operation == SET) != body.follow_checks.is_some() {
        return Err(invalid());
    }
    let unavailable = || BackendDispatchError::from("agent_runtime_store_failed");
    let on = if let Some(on) = body.follow_checks {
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
        state
            .pull_requests
            .observations()
            .failures
            .changed
            .notify_one();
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
    // URL -> shared directory, validated pull request and failed head.
    open: Mutex<BTreeMap<String, (String, PullRequestRefV1, String)>>,
    changed: Notify,
}

pub(crate) struct Failure {
    pub(super) agent: AgentIdV1,
    pub(super) url: String,
    number: u64,
    head: String,
}

fn ids(url: &str, head: &str) -> InboxMessageIds {
    let digest = format!("{:x}", Sha256::digest(format!("{url}@{head}")));
    InboxMessageIds {
        interaction_id: format!("message.pr-checks.{}", &digest[..32]),
        input_id: format!("pr-checks-{}", &digest[..32]),
    }
}

impl Failure {
    pub(crate) fn message(&self) -> InboxMessage {
        let (url, n, short) = (&self.url, self.number, &self.head[..7]);
        InboxMessage {
            ids: ids(url, &self.head),
            title: "Pull request checks failed".into(),
            markdown: format!(
                "Checks failed on {short} for pull request #{n} ({url}). Checks: {url}/checks\n\
                 This is information only. It grants no extra permission to push, publish, answer or merge."
            ),
            hearing: Hearing::NextTurn,
            from: None,
            chat_notice: None,
        }
    }
}

impl Failures {
    pub(super) fn retain(&self, keep: impl Fn(&str, &str) -> bool) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let before = open.len();
        open.retain(|_, (dir, pr, _)| keep(dir, &pr.head_branch));
        if before != open.len() {
            self.changed.notify_one();
        }
    }

    pub(crate) fn replace(&self, dir: &str, branches: &[String], events: &[PullRequestEventV1]) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|_, (known, pr, _)| known != dir || !branches.contains(&pr.head_branch));
        for event in events {
            if let Some(checks) = &event.checks
                && checks.state == PullRequestCheckStateV1::Failed
            {
                let pr = &event.pull_request;
                open.insert(
                    pr.url.clone(),
                    (
                        dir.into(),
                        pr.clone(),
                        checks.head_commit.to_ascii_lowercase(),
                    ),
                );
            }
        }
        self.changed.notify_one();
    }

    fn matches(&self, url: &str, head: &str) -> bool {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(url)
            .is_some_and(|(_, _, current)| head == current)
    }

    pub(crate) async fn pending(
        &self,
        store: &SqliteDomainStore,
    ) -> Result<Vec<Failure>, DomainStoreErrorV1> {
        let snapshot = self
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut due = vec![];
        for (url, (_, pr, head)) in snapshot {
            if let Some(agent) = store.check_recipient(&url, &head).await? {
                due.push(Failure {
                    agent,
                    url,
                    number: pr.number,
                    head,
                });
            }
        }
        Ok(due)
    }

    pub(super) async fn current(
        &self,
        store: &SqliteDomainStore,
        f: &Failure,
    ) -> Result<bool, DomainStoreErrorV1> {
        Ok(
            store.check_recipient(&f.url, &f.head).await?.as_ref() == Some(&f.agent)
                && self.matches(&f.url, &f.head),
        )
    }

    pub(crate) async fn pass(&self, state: &ServiceState) -> Result<bool, DomainStoreErrorV1> {
        let store = &state.store;
        let mut retry = false;
        // Only a sleeping Chat can still have a message waiting in an inbox.
        for (agent, url, head) in store.queued_check_deliveries().await? {
            if self.matches(&url, &head) && store.follows_checks(&agent).await? {
                continue;
            }
            let status = match agent_inbox::withdraw(state, &agent, &ids(&url, &head)).await {
                Ok(None) => "withdrawn",
                Ok(Some(Handed::Taken)) => "told",
                _ => {
                    retry = true;
                    continue;
                }
            };
            store
                .record_check_delivery(&agent, &url, &head, status)
                .await?;
        }
        let pending = self.pending(store).await?;
        for f in &pending {
            if store.check_delivery(&f.url, &f.head).await?.is_none() {
                store
                    .record_check_delivery(&f.agent, &f.url, &f.head, "waiting")
                    .await?;
            }
            let recipient = ChildParent::Agent {
                agent_id: f.agent.clone(),
                session: None,
            };
            let inbox = AgentInbox::waking(state, &recipient).await;
            // The Host lookup can be slow. Neither the choice nor the head
            // we found before asking it authorizes a handoff now.
            if !state.is_mutation_authority() || !self.current(store, f).await? {
                continue;
            }
            let record = async |status: &'static str| {
                store
                    .record_check_delivery(&f.agent, &f.url, &f.head, status)
                    .await
            };
            let status = match inbox {
                Ok(None) => "unavailable",
                Err(e) if Away::of(&e) == Some(Away::Unavailable) => "unavailable",
                Err(_) => "retry",
                Ok(Some(inbox)) => {
                    let typed = matches!(&inbox, AgentInbox::Terminal(_))
                        || matches!(&inbox, AgentInbox::Resting(r) if !r.has_inbox);
                    // Only typed text lacks durable inbox IDs. A crash after
                    // this point needs a person, never a second typing.
                    if typed {
                        record("uncertain").await?;
                        if !store.follows_checks(&f.agent).await? || !self.matches(&f.url, &f.head)
                        {
                            record("waiting").await?;
                            continue;
                        }
                    }
                    let message = f.message();
                    let key = message.ids.input_id.clone();
                    match inbox.hand(state, message).await {
                        Ok(Handed::Taken)
                            if typed && state.typed_messages.attempt(&key) == Attempt::Unknown =>
                        {
                            "uncertain"
                        }
                        Ok(Handed::Taken) => "told",
                        Ok(Handed::Waits) => "queued",
                        Ok(Handed::Withdrawn) => "withdrawn",
                        Err(e) if e.code == "agent_inbox_busy" => "waiting",
                        Err(e) if e.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => {
                            "uncertain"
                        }
                        Err(_) => "retry",
                    }
                }
            };
            record(status).await?;
        }
        Ok(retry || !pending.is_empty())
    }
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let failures = &state.pull_requests.observations().failures;
    let mut retry = false;
    loop {
        tokio::select! {
            () = failures.changed.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(15)), if retry => {}
        }
        retry = state.is_mutation_authority() && failures.pass(&state).await.unwrap_or(true);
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
        {
            info["branch"] = json!(branch);
        }
        if let Some(Some((url, head, status))) = entry
            && let Some(pr) = run["pullRequests"]
                .as_array()
                .and_then(|prs| prs.iter().find(|pr| pr["url"] == *url))
        {
            let status = if matches!(
                status.as_str(),
                "waiting" | "retry" | "unavailable" | "queued"
            ) && !observations.failures.matches(url, head)
            {
                "withdrawn"
            } else {
                status
            };
            info["lastFailure"] =
                json!({ "number": pr["number"], "headCommit": head, "state": status });
        }
        run["followChecks"] = info;
    }
}
