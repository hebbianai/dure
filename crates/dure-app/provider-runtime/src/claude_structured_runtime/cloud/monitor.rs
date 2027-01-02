use super::{CommandError, Journal, destination, digest, failure, github, now_ms};
use crate::provider_turn_boundary::TurnBoundary;
use dure_app::*;
use dure_source_control::forge::Forge;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::{sync::Mutex, task::JoinHandle, time::sleep};

// A queue acknowledgment has no transcript, completion time or exit status.
// An existing provider evidence row carries the exact GitHub observation to
// compare against on reconnect, including a PR opened on an earlier push.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Watch {
    pub(super) repository: String,
    baseline: Option<github::ResultRef>,
}

impl Watch {
    pub(super) fn start(repository: String) -> Self {
        Self {
            repository,
            baseline: None,
        }
    }

    fn from_kind(row: &AgentTimelineRowV1, expected: &str) -> Option<Self> {
        let AgentTimelineItemBodyV1::ProviderEvidence {
            namespace,
            kind,
            value,
        } = &row.item.body
        else {
            return None;
        };
        if namespace != "claude" || kind != expected {
            return None;
        }
        serde_json::from_value(value["watch"].clone()).ok()
    }

    fn from_row(row: &AgentTimelineRowV1) -> Option<Self> {
        Self::from_kind(row, "cloud_delivery")
    }

    fn from_pending(row: &AgentTimelineRowV1) -> Option<Self> {
        Self::from_kind(row, "cloud_watch")
    }
}

pub(super) struct Monitor {
    journal: Arc<Journal>,
    pub(super) cwd: PathBuf,
    pub(super) branch: String,
    pub(super) forge: Forge,
    pub(super) gate: Arc<Mutex<()>>,
    pub(super) interval: Duration,
    task: Option<JoinHandle<()>>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Monitor {
    pub(super) fn new(
        journal: Journal,
        cwd: PathBuf,
        forge: Forge,
        binding: &AgentInteractionBindingV1,
    ) -> Self {
        Self {
            journal: Arc::new(journal),
            cwd,
            branch: destination::result_branch(binding),
            forge,
            gate: Arc::default(),
            interval: Duration::from_secs(15),
            task: None,
        }
    }

    pub(super) async fn restore(
        &mut self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<(), CommandError> {
        let snapshot = self.journal.existing_rows().await?;
        let Some(turn) = snapshot.active_turn else {
            return Ok(());
        };
        if let Some((_, watch)) = snapshot
            .rows
            .iter()
            .filter(|row| row.item.turn_id.as_ref() == Some(&turn.turn_id))
            .filter_map(|row| Some((row.cursor.sequence, Watch::from_row(row)?)))
            .max_by_key(|(sequence, _)| *sequence)
        {
            self.follow(turn, watch);
            return Ok(());
        }
        // Dure ended while sending the message that opened this turn. Never
        // send it again; follow the hosted session if it exists, or close the
        // turn when no session was established.
        let mut rows = vec![draft(
            &turn,
            "unconfirmed",
            AgentTimelineItemBodyV1::Error {
                code: AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into(),
                message: super::unconfirmed().detail,
            },
        )?];
        let has_session = binding
            .provider_conversation_ref
            .as_deref()
            .is_some_and(super::valid_session);
        let watch = has_session
            .then(|| {
                snapshot
                    .rows
                    .iter()
                    .filter(|row| row.item.turn_id.as_ref() == Some(&turn.turn_id))
                    .filter_map(|row| Some((row.cursor.sequence, Watch::from_pending(row)?)))
                    .max_by_key(|(sequence, _)| *sequence)
                    .map(|(_, watch)| watch)
                    .or_else(|| recover_watch(&snapshot.rows, &self.branch))
            })
            .flatten();
        if let Some(watch) = watch {
            self.journal.append_once(rows).await?;
            self.follow(turn, watch);
        } else {
            rows.push(draft(
                &turn,
                "result",
                TurnBoundary::Failed(AgentTurnFailureReasonV1::ProviderError).body(),
            )?);
            self.journal.append_once(rows).await?;
        }
        Ok(())
    }

    pub(super) async fn before_followup(&self) -> Result<Watch, CommandError> {
        let snapshot = self.journal.existing_rows().await?;
        let (_, mut watch) = snapshot
            .rows
            .iter()
            .filter_map(|row| Some((row.cursor.sequence, Watch::from_row(row)?)))
            .max_by_key(|(sequence, _)| *sequence)
            .ok_or_else(|| failure("cloud_claude_session"))?;
        // An earlier push is never evidence for a new request.
        watch.baseline = github::read(&self.cwd, &self.forge, &watch.repository, &self.branch)
            .await?
            .1;
        Ok(watch)
    }

    async fn turn(
        &self,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<AgentTimelineActiveTurnV1, CommandError> {
        let turn = self.journal.existing_rows().await?.active_turn;
        turn.filter(|turn| turn.turn_id == intent.turn_id)
            .ok_or_else(|| failure("cloud_claude_session"))
    }

    /// Persists the pre-send GitHub baseline for a turn start before the CLI
    /// runs so a replacement backend can still follow the turn if Dure ends
    /// before Claude answers.
    pub(super) async fn watching(
        &self,
        intent: &AgentStartTurnIntentV1,
        watch: &Watch,
    ) -> Result<(), CommandError> {
        let turn = self.turn(intent).await?;
        self.journal
            .append_once(vec![draft(
                &turn,
                &format!("watch-{}", intent.client_message_id),
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "claude".into(),
                    kind: "cloud_watch".into(),
                    value: json!({"watch": watch}),
                },
            )?])
            .await
    }

    /// Says what Dure added to a message that Claude didn't confirm.
    pub(super) async fn asked(
        &self,
        intent: &AgentStartTurnIntentV1,
        added: AgentCloudPushRequestV1,
    ) -> Result<(), CommandError> {
        let turn = self.turn(intent).await?;
        self.journal.commit(vec![push_request(&turn, added)?]).await
    }

    pub(super) async fn sent(
        &mut self,
        intent: &AgentStartTurnIntentV1,
        id: &str,
        watch: Watch,
        delivery: &str,
        added: Option<AgentCloudPushRequestV1>,
    ) -> Result<(), CommandError> {
        let mut changes = Vec::new();
        if delivery == "sent" {
            changes.push(AgentTimelineMutationV1::EstablishProviderConversation {
                provider_conversation_ref: id.to_owned(),
                established_at_ms: now_ms()?,
            });
        }
        let turn = self.turn(intent).await?;
        changes.push(append(
            &turn,
            &format!("delivery-{}", intent.client_message_id),
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "claude".into(),
                kind: "cloud_delivery".into(),
                value: json!({"delivery":delivery,"watch":watch}),
            },
        )?);
        if let Some(added) = added {
            changes.push(push_request(&turn, added)?);
        }
        self.journal.commit(changes).await?;
        self.follow(turn, watch);
        Ok(())
    }

    fn follow(&mut self, turn: AgentTimelineActiveTurnV1, watch: Watch) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        let (journal, forge, cwd, branch, gate) = (
            self.journal.clone(),
            // Only the watch is a read nobody waits on. A start and a message ask
            // at normal priority: macOS can hold a background gh past the budget.
            self.forge.clone().in_background(),
            self.cwd.clone(),
            self.branch.clone(),
            self.gate.clone(),
        );
        let interval = self.interval;
        self.task = Some(tokio::spawn(async move {
            let mut delay = interval;
            let mut pushed = None;
            loop {
                sleep(delay).await;
                delay = (delay + interval).min(Duration::from_secs(300));
                if matches!(journal.runs_turn(&turn.client_message_id).await, Ok(false)) {
                    return;
                }
                let Ok((_, Some(result))) =
                    github::read(&cwd, &forge, &watch.repository, &branch).await
                else {
                    continue;
                };
                if !result.advances(watch.baseline.as_ref()) {
                    continue;
                }
                // Give the PR a chance to arrive after its push.
                if result.pull.is_none() && pushed.as_ref() != Some(&result) {
                    pushed = Some(result);
                    delay = interval;
                    continue;
                }
                let brought =
                    destination::bring_result(&cwd, &branch, &result.sha, &forge, &journal).await;
                // The agent pushed again since GitHub was read: read it again.
                if brought.state == AgentCloudResultStateV1::Different {
                    delay = interval;
                    continue;
                }
                let link = result.link(&watch.repository, &branch);
                let _sending = gate.lock().await;
                if record(&journal, &turn, &link, brought).await.is_ok() {
                    return;
                }
            }
        }));
    }
}

async fn record(
    journal: &Journal,
    turn: &AgentTimelineActiveTurnV1,
    link: &str,
    brought: AgentCloudResultV1,
) -> Result<(), CommandError> {
    if !journal.runs_turn(&turn.client_message_id).await? {
        return Ok(());
    }
    journal
        .commit(vec![
            append(
                turn,
                "github",
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown: format!("<{link}>"),
                },
            )?,
            append(turn, "branch", brought.into_body())?,
            append(turn, "result", TurnBoundary::Completed.body())?,
        ])
        .await
}

fn push_request(
    turn: &AgentTimelineActiveTurnV1,
    added: AgentCloudPushRequestV1,
) -> Result<AgentTimelineMutationV1, CommandError> {
    append(turn, "push-request", added.into_body())
}

/// Reconstructs a baseline watch from prior rows when an interrupted turn start
/// left no `cloud_watch` row (e.g. upgrading from v0.3.84; removable in 0.4.0).
fn recover_watch(rows: &[AgentTimelineRowV1], branch: &str) -> Option<Watch> {
    let (watch_seq, mut watch) = rows
        .iter()
        .filter_map(|row| Some((row.cursor.sequence, Watch::from_row(row)?)))
        .max_by_key(|(sequence, _)| *sequence)?;
    if let Some((result_seq, result, turn_id)) = rows
        .iter()
        .filter_map(|row| {
            let result = AgentCloudResultV1::read(&row.item.body)?;
            (result.branch == branch).then_some((
                row.cursor.sequence,
                result,
                row.item.turn_id.as_ref(),
            ))
        })
        .max_by_key(|(sequence, _, _)| *sequence)
        && result_seq > watch_seq
    {
        let pull = turn_id.and_then(|id| recorded_pull(rows, id, &watch.repository));
        watch.baseline = Some(github::ResultRef {
            sha: result.commit,
            pull,
        });
    }
    Some(watch)
}

fn recorded_pull(rows: &[AgentTimelineRowV1], turn_id: &AgentTurnIdV1, repo: &str) -> Option<u64> {
    let prefix = format!("<https://github.com/{repo}/pull/");
    rows.iter()
        .filter(|row| row.item.turn_id.as_ref() == Some(turn_id))
        .filter_map(|row| {
            let AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } = &row.item.body
            else {
                return None;
            };
            let number = markdown
                .strip_prefix(&prefix)?
                .strip_suffix('>')?
                .parse::<u64>()
                .ok()?;
            (number > 0).then_some((row.cursor.sequence, number))
        })
        .max_by_key(|(sequence, _)| *sequence)
        .map(|(_, number)| number)
}

fn draft(
    turn: &AgentTimelineActiveTurnV1,
    key: &str,
    body: AgentTimelineItemBodyV1,
) -> Result<AgentTimelineItemDraftV1, CommandError> {
    Ok(AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(digest(&format!(
            "claude-cloud-{}-{key}",
            turn.turn_id
        )))
        .map_err(|_| failure("cloud_claude_session"))?,
        turn_id: Some(turn.turn_id.clone()),
        client_message_id: Some(turn.client_message_id.clone()),
        provider_message_id: None,
        body,
        created_at_ms: now_ms()?,
    })
}

fn append(
    turn: &AgentTimelineActiveTurnV1,
    key: &str,
    body: AgentTimelineItemBodyV1,
) -> Result<AgentTimelineMutationV1, CommandError> {
    Ok(AgentTimelineMutationV1::Append {
        item: draft(turn, key, body)?,
    })
}
