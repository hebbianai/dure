use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use dure_app::{
    AgentIdV1, OperationIdV1, PullRequestEventKindV1 as Kind, PullRequestFactV1,
    PullRequestStateV1 as PrState, QueueItemIdV1, QueuedStartRecordV1,
    QueuedStartWaitReasonV1 as Wait, pull_request_facts,
};
use dure_app_sqlite::{ClaimRun, ClaimRuntime};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{ServiceState, hmux_session_inspection::AgentRuntimeLifecycle, host_pass};

// Only advance on positive evidence. Missing observations rule out a
// negative answer, but cannot undo a known merge.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    NoWorker,
    WaitingForRoom,
    Running,
    InReview,
    Merged,
    Released,
    Unknown,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Running,
    Idle,
    Ended,
    Interrupted,
    Unknown,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Evidence<'a> {
    Claim {
        agent_id: &'a AgentIdV1,
    },
    QueuedStart {
        queue_id: &'a QueueItemIdV1,
        reason: &'static str,
        interrupted: bool,
    },
    Run {
        agent_id: &'a AgentIdV1,
        operation_id: &'a OperationIdV1,
        status: Status,
    },
    PullRequest {
        agent_id: &'a AgentIdV1,
        operation_id: &'a OperationIdV1,
        number: u64,
        url: &'a str,
        state: PrState,
    },
    Release {
        tag: String,
        merge_commit: &'a str,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress<'a> {
    repository: &'a str,
    issue: &'a str,
    lead: &'a AgentIdV1,
    claimed_at_ms: i64,
    state: State,
    owner: Option<&'a AgentIdV1>,
    evidence: Vec<Evidence<'a>>,
}

impl<'a> Progress<'a> {
    fn advance(&mut self, state: State, owner: Option<&'a AgentIdV1>) {
        if state > self.state {
            self.state = state;
            self.owner = owner;
        }
    }
    fn queued(&mut self, queued: &'a QueuedStartRecordV1) {
        let wait = queued.wait_reason.as_ref();
        let interrupted = matches!(
            wait,
            Some(Wait::StartBlocked {
                from_launch: true,
                ..
            })
        );
        self.evidence.push(Evidence::QueuedStart {
            queue_id: &queued.queue_id,
            reason: reason(wait),
            interrupted,
        });
        if !interrupted {
            self.advance(State::WaitingForRoom, None);
        }
    }

    fn run(&mut self, run: &'a ClaimRun, status: Status) {
        let agent = &run.agent;
        if agent != self.lead {
            self.evidence.push(Evidence::Claim { agent_id: agent });
        }
        self.evidence.push(Evidence::Run {
            agent_id: agent,
            operation_id: &run.operation,
            status,
        });
        if status == Status::Running {
            self.advance(State::Running, Some(agent));
        }
    }

    async fn pull_request(
        &mut self,
        run: &'a ClaimRun,
        fact: &'a PullRequestFactV1,
        commit: Option<&'a str>,
        releases: &mut BTreeMap<(&'a str, &'a str), Option<String>>,
    ) {
        if fact.state == PrState::Closed {
            return;
        }
        self.evidence.push(Evidence::PullRequest {
            agent_id: &run.agent,
            operation_id: &run.operation,
            number: fact.number,
            url: &fact.url,
            state: fact.state,
        });
        if fact.state != PrState::Merged {
            self.advance(State::InReview, Some(&run.agent));
            return;
        }
        self.advance(State::Merged, None);
        let Some(sha) = commit else {
            return;
        };
        let tag = match releases.entry((self.repository, sha)) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(release(self.repository, sha).await)
            }
        };
        if let Some(tag) = tag {
            self.evidence.push(Evidence::Release {
                tag: tag.clone(),
                merge_commit: sha,
            });
            self.advance(State::Released, None);
        }
    }
}

// A reason's kind is public. Its account name, model and launch details are not.
fn reason(wait: Option<&Wait>) -> &'static str {
    match wait {
        None => "starting",
        Some(Wait::ComputerBusy { .. }) => "computer_busy",
        Some(Wait::UsageLimit { .. }) => "usage_limit",
        Some(Wait::SignInRequired { .. }) => "sign_in_required",
        Some(Wait::AccountRemoved { .. }) => "account_removed",
        Some(Wait::PermissionRemoved { .. }) => "permission_removed",
        Some(Wait::ModelUnavailable { .. }) => "model_unavailable",
        Some(Wait::FolderUnavailable { .. }) => "folder_unavailable",
        Some(Wait::StartBlocked { .. }) => "start_blocked",
        Some(Wait::Unknown) => "unknown",
    }
}

async fn statuses(state: &ServiceState, runs: &[ClaimRun]) -> BTreeMap<AgentIdV1, Status> {
    let terminals = runs
        .iter()
        .filter_map(|run| match &run.runtime {
            ClaimRuntime::Terminal(auth) if !run.interrupted => Some(auth.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let readings = host_pass::read_terminal_hosts(state, &terminals).await;
    runs.iter()
        .map(|run| {
            let status = if run.interrupted {
                Status::Interrupted
            } else {
                match &run.runtime {
                    ClaimRuntime::Ended => Status::Ended,
                    ClaimRuntime::Unknown => Status::Unknown,
                    ClaimRuntime::Chat { binding, active } => {
                        if state.agent_conversation_runtimes.resolve(binding).is_err() {
                            Status::Unknown
                        } else if run.worker || *active {
                            Status::Running
                        } else {
                            Status::Idle
                        }
                    }
                    ClaimRuntime::Terminal(_) => match readings.get(&run.agent) {
                        None => Status::Unknown,
                        Some(None) => Status::Ended,
                        Some(Some(r)) if r.runtime.lifecycle == AgentRuntimeLifecycle::Exited => {
                            Status::Ended
                        }
                        Some(Some(r)) if run.worker || r.working() => Status::Running,
                        Some(Some(_)) => Status::Idle,
                    },
                }
            };
            (run.agent.clone(), status)
        })
        .collect()
}

// Disable lazy object fetching in partial clones. A missing object, older
// Git or an inaccessible clone leaves the merge as the strongest proof.
async fn release(repository: &str, commit: &str) -> Option<String> {
    if !Path::new(repository).is_absolute()
        || !matches!(commit.len(), 40 | 64)
        || !commit.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let output = crate::workspace_git::process::git_output(
        Path::new(repository),
        [
            "--git-dir=.",
            "--no-lazy-fetch",
            "--no-replace-objects",
            "tag",
            "--list",
            "--contains",
            commit,
            "v*",
        ],
        None,
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .find(|name| {
            name.strip_prefix('v')
                .is_some_and(crate::control_plane_build_identity::release_number)
        })
        .map(str::to_owned)
}

pub(super) async fn read(state: &ServiceState, repository: Option<&str>) -> Value {
    let store = &state.store;
    // Queue removal and the worker claim commit together. Read in this
    // order so a launch between the two reads never looks like no worker.
    let queue = store.queued_issue_starts(repository).await;
    let Ok(claims) = store.issue_claims(repository).await else {
        return json!({"schemaVersion":1,"complete":false,"items":[]});
    };
    let mut groups = BTreeMap::<_, BTreeMap<_, i64>>::new();
    let mut agents = BTreeSet::new();
    for record in &claims {
        let (Some(agent), Some(issue)) = (&record.agent_id, record.claim.issue.as_deref()) else {
            continue;
        };
        agents.insert(agent.as_str());
        let key = (record.claim.repository.as_str(), issue);
        groups
            .entry(key)
            .or_default()
            .entry(agent)
            .and_modify(|first| *first = (*first).min(record.claimed_at_ms))
            .or_insert(record.claimed_at_ms);
    }
    if agents.is_empty() {
        return json!({"schemaVersion":1,"complete":true,"items":[]});
    }
    let ids = agents.into_iter().collect::<Vec<_>>();
    let (runs, history) = tokio::join!(
        store.claim_runs(&ids),
        store.pull_request_events_of_agents(&ids)
    );
    let mut complete = runs.is_ok() && queue.is_ok() && history.is_ok();
    let runs = runs.unwrap_or_default();
    let statuses = statuses(state, &runs).await;
    let by_agent = runs
        .iter()
        .map(|r| (&r.agent, r))
        .collect::<BTreeMap<_, _>>();
    let history = history.unwrap_or_default();
    let events = history.iter().map(|row| &row.event);
    let facts = pull_request_facts(events.clone());
    let facts = facts
        .iter()
        .map(|f| (f.url.as_str(), f))
        .collect::<BTreeMap<_, _>>();
    let mut links = BTreeMap::<_, BTreeSet<_>>::new();
    let mut merges = BTreeMap::new();
    for event in events {
        if matches!(event.kind, Kind::Opened | Kind::Merged) {
            links
                .entry((&event.subject.agent_id, &event.subject.run))
                .or_default()
                .insert(event.pull_request.url.as_str());
        }
        if event.kind == Kind::Merged
            && let Some(sha) = state
                .pull_requests
                .observations()
                .merge_commit(&event.pull_request.url)
        {
            merges.insert(event.pull_request.url.as_str(), sha);
        }
    }
    let mut releases = BTreeMap::new();
    let queue = queue.unwrap_or_default();
    let mut waiting = BTreeMap::<_, Vec<_>>::new();
    for queued in &queue {
        if let Some(issue) = &queued.request.issue {
            waiting
                .entry((issue.repository.as_str(), issue.issue.as_str()))
                .or_default()
                .push(queued);
        }
    }
    let records_read = complete;
    let mut items = Vec::new();
    for (key @ (repository, issue), members) in groups {
        for (&lead, &claimed_at_ms) in &members {
            if by_agent.get(lead).is_some_and(|run| run.worker) {
                continue;
            }
            let mut item = Progress {
                repository,
                issue,
                lead,
                claimed_at_ms,
                state: State::NoWorker,
                owner: None,
                evidence: vec![Evidence::Claim { agent_id: lead }],
            };
            let mut missing = !records_read;
            for queued in waiting.get(&key).into_iter().flatten() {
                missing |= matches!(queued.wait_reason, Some(Wait::Unknown));
                item.queued(queued);
            }
            for &agent in members.keys() {
                let Some(&run) = by_agent.get(agent) else {
                    continue;
                };
                if (agent != lead && !run.worker)
                    || run
                        .repository
                        .as_deref()
                        .is_some_and(|repo| repo != repository)
                {
                    continue;
                }
                let status = statuses[agent];
                missing |= status == Status::Unknown;
                item.run(run, status);
                for &url in links.get(&(agent, &run.operation)).into_iter().flatten() {
                    item.pull_request(
                        run,
                        facts[url],
                        merges.get(url).map(String::as_str),
                        &mut releases,
                    )
                    .await;
                }
            }
            if missing {
                complete = false;
                if item.state < State::Running {
                    item.advance(State::Unknown, None);
                }
            }
            items.push(item);
        }
    }
    json!({"schemaVersion":1,"complete":complete,"items":items})
}
