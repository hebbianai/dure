use super::*;
use screen::Progress;
use std::sync::Weak;

#[derive(Clone)]
pub(super) struct Turn {
    pub(super) journal: Arc<Journal>,
    pub(super) turn: AgentTimelineActiveTurnV1,
}

impl Turn {
    fn draft(
        &self,
        key: &str,
        body: AgentTimelineItemBodyV1,
    ) -> Result<AgentTimelineItemDraftV1, CommandError> {
        Ok(AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(digest(&format!(
                "remote-{}-{key}",
                self.turn.turn_id
            )))
            .map_err(|_| lost())?,
            turn_id: Some(self.turn.turn_id.clone()),
            client_message_id: Some(self.turn.client_message_id.clone()),
            provider_message_id: None,
            body,
            created_at_ms: now_ms()?,
        })
    }

    pub(super) async fn evidence(
        &self,
        delivery: &str,
        name: Option<&str>,
    ) -> Result<(), CommandError> {
        self.journal
            .append_once(vec![self.draft(
                delivery,
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "antigravity".into(),
                    kind: "cloud_delivery".into(),
                    value: json!({"delivery":delivery,"projectName":name}),
                },
            )?])
            .await
    }

    pub(super) async fn record_error(&self, error: &CommandError, otherwise: &str) {
        let status = if error.code == "cloud_owner_required" {
            "waiting_owner"
        } else {
            otherwise
        };
        let _ = self.evidence(status, None).await;
    }
}

pub(super) struct Running {
    pub(super) client: Terminal,
    view: Terminal,
    project: String,
    pub(super) name: String,
    pub(super) id: String,
    turn: Turn,
    working: bool,
    interrupted: bool,
    mismatches: u8,
}

impl Running {
    pub(super) fn new(
        client: Terminal,
        view: Terminal,
        project: String,
        name: String,
        id: String,
        turn: Turn,
    ) -> Self {
        Self {
            client,
            view,
            project,
            name,
            id,
            turn,
            working: false,
            interrupted: false,
            mismatches: 0,
        }
    }

    pub(super) fn matches(&self, request: &AgentInterruptTurnRequestV1) -> bool {
        self.turn.turn.turn_id == request.turn_id
            && self.turn.turn.client_message_id == request.client_message_id
    }

    pub(super) async fn verify_ready(&mut self) -> Result<String, CommandError> {
        let (frame, _) = stable_prompt(&mut self.client, &self.project, Some(&self.id)).await?;
        let view = self.view.changed("").await?;
        screen::inspect(&view)?;
        if view.trim_end()
            != format!(
                "Remote project: {}\nConversation: {}\nIdle",
                self.project, self.id
            )
        {
            return Err(lost());
        }
        Ok(frame)
    }

    async fn read(&mut self) -> Result<(String, Option<Progress>), CommandError> {
        let frame = self.client.read().await?;
        let view = self.view.read().await?;
        let status = screen::progress(&frame, &view, &self.project, &self.id)?;
        Ok((frame, status))
    }

    pub(super) async fn interrupt(&mut self) -> Result<(), CommandError> {
        if !self.interrupted {
            let (frame, status) = self.read().await?;
            if status != Some(Progress::Working) {
                return Err(lost());
            }
            self.client.send(frame, Input::Interrupt).await?;
            self.interrupted = true;
            self.turn
                .evidence("stop_requested", Some(&self.name))
                .await?;
        }
        Ok(())
    }

    async fn observe(&mut self) -> Result<bool, CommandError> {
        let (_, status) = self.read().await?;
        let mut changes = Vec::new();
        let boundary = match status {
            None if self.mismatches < 3 => {
                self.mismatches += 1;
                return Ok(false);
            }
            Some(Progress::Working) => {
                if !self.working && !self.interrupted {
                    self.turn.evidence("working", Some(&self.name)).await?;
                }
                self.mismatches = 0;
                self.working = true;
                return Ok(false);
            }
            // A result still on screen from the preceding turn is not
            // evidence of completion for a follow-up.
            Some(Progress::Completed(markdown)) if self.working => {
                changes.push(self.turn.draft(
                    "answer",
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::Assistant,
                        markdown,
                    },
                )?);
                TurnBoundary::Completed
            }
            Some(Progress::Canceled) if self.interrupted || self.working => TurnBoundary::Canceled,
            _ => return Err(lost()),
        };
        changes.push(self.turn.draft(boundary.row_name(), boundary.body())?);
        self.turn.journal.append_once(changes).await?;
        Ok(true)
    }

    pub(super) fn follow(slot: Weak<Mutex<Option<Self>>>) {
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_millis(750)).await;
                let Some(active) = slot.upgrade() else { return };
                let mut locked = active.lock().await;
                let Some(running) = locked.as_mut() else {
                    return;
                };
                match running.observe().await {
                    Ok(false) => continue,
                    Ok(true) => (),
                    Err(error) => running.turn.record_error(&error, "unconfirmed").await,
                }
                *locked = None;
                return;
            }
        });
    }
}
