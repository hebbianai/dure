//! What became of a first prompt a Host was given before its agent could take
//! one, and what its sender does about one the agent never got (#4363).
//!
//! The Host keeps such a prompt and types it once the agent can take it. The
//! one who sent it had long been told that it is held by the time the Host
//! types it or lets it go. The Host says which on the agent's state
//! (`fresh_prompt`), for as long as it answers; it stops soon after its agent
//! exits. So this backend watches each Host that holds a prompt it sent, and
//! remembers the answer while it runs. Nothing is stored: a backend that
//! started since asks the Host, and where that has stopped too, nobody knows
//! whether the agent got the prompt ([`FirstPrompt::Unknown`]).
//!
//! An answer counts only for the start whose terminal it names. After a move
//! to another account or a restart, what became of the old one's prompt says
//! nothing of the new one's.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use dure_app::{OperationIdV1, WorkflowSessionGenerationV1};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use crate::ServiceState;
use crate::agent_inbox::{HeldMessage, HeldNote};
use crate::agent_runtime_transition_apply::HeldNotice;
pub(crate) use crate::hmux_session_inspection::FirstPrompt;
use crate::hmux_session_inspection::HmuxSessionInspection;

/// Whose prompt a Host holds, and with it what is done once the Host answers.
pub(crate) enum HeldFor {
    /// A new agent's own first prompt. Its Run and its first note in Work are
    /// read with the answer; sending it again is up to whoever started it.
    Start,
    Delegation(Box<dure_app::DelegateOnceReceiptV1>),
    /// A message in Work, whose line there says what became of it.
    Note(HeldNote),
    /// A Message nobody has a line for.
    Message(Box<HeldMessage>),
    /// What an agent's new session is told of the change that started it.
    Notice(Box<HeldNotice>),
}

struct HeldPrompt {
    session: WorkflowSessionGenerationV1,
    sender: HeldFor,
}

/// The most answers remembered, the newest.
const ANSWERS_KEPT: usize = 4096;

/// The prompts Hosts hold for this backend, and what became of the others.
#[derive(Default)]
pub(crate) struct FirstPrompts {
    known: Mutex<Known>,
    added: Notify,
    /// The handovers this backend is sending now, by their delivery: what
    /// became of them is not known yet, and no other backend's to say.
    sending: Mutex<HashSet<OperationIdV1>>,
}

#[derive(Default)]
struct Known {
    queue: VecDeque<HeldPrompt>,
    /// By the terminal of the start it was sent to, the oldest first.
    answers: VecDeque<(WorkflowSessionGenerationV1, FirstPrompt)>,
    /// The terminals of the starts whose prompt is watched now.
    starts: HashSet<String>,
}

impl FirstPrompts {
    /// Watches what becomes of the prompt `session`'s Host holds. A start's
    /// is watched once, however often the start is asked for again.
    pub(crate) fn follow(&self, session: WorkflowSessionGenerationV1, sender: HeldFor) {
        let mut known = self.known();
        if matches!(sender, HeldFor::Start | HeldFor::Delegation(_)) {
            let epoch = &session.terminal_epoch;
            let settled = known
                .answers
                .iter()
                .any(|(known, answer)| &known.terminal_epoch == epoch && answer.is_settled());
            if settled || !known.starts.insert(epoch.clone()) {
                return;
            }
        }
        known.queue.push_back(HeldPrompt { session, sender });
        drop(known);
        self.added.notify_one();
    }

    pub(crate) fn sending(&self, delivery: &OperationIdV1) {
        self.handovers().insert(delivery.clone());
    }

    /// Whether it was being sent until now.
    pub(crate) fn sent(&self, delivery: &OperationIdV1) -> bool {
        self.handovers().remove(delivery)
    }

    pub(crate) fn is_sending(&self, delivery: &OperationIdV1) -> bool {
        self.handovers().contains(delivery)
    }

    fn handovers(&self) -> std::sync::MutexGuard<'_, HashSet<OperationIdV1>> {
        self.sending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn next(&self) -> HeldPrompt {
        loop {
            if let Some(held) = self.known().queue.pop_front() {
                return held;
            }
            self.added.notified().await;
        }
    }

    /// Remembers `answer`. One that says nothing, as from a Host that stopped
    /// meanwhile, does not take the place of what the Host had said.
    pub(crate) fn answered(&self, session: &WorkflowSessionGenerationV1, answer: FirstPrompt) {
        let terminal_epoch = &session.terminal_epoch;
        let mut known = self.known();
        known.starts.remove(terminal_epoch);
        if !answer.is_settled()
            && known
                .answers
                .iter()
                .any(|(known, heard)| &known.terminal_epoch == terminal_epoch && heard.is_settled())
        {
            return;
        }
        known
            .answers
            .retain(|(known, _)| &known.terminal_epoch != terminal_epoch);
        if known.answers.len() == ANSWERS_KEPT {
            known.answers.pop_front();
        }
        known.answers.push_back((session.clone(), answer));
    }

    /// The first prompt beside the live session returned by `sessions.show`.
    pub(crate) fn shown(&self, session: &Value) -> Option<Value> {
        let epoch = session["terminal_epoch"].as_str()?;
        let known = self.standing(epoch, None);
        // The first published state can already settle a held prompt, before
        // the watcher hears it. A report without that answer settles nothing.
        if known == FirstPrompt::Held
            && let Ok(host) = HmuxSessionInspection::deserialize(session)
            && host
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.is_well_formed(epoch))
        {
            let answer = host.first_prompt(epoch);
            if answer.is_settled() {
                return answer.wire();
            }
        }
        known.wire()
    }

    pub(crate) fn remembered(&self, session: &str, workspace: &str) -> Option<Value> {
        let known = self.known();
        let (key, answer) = known
            .answers
            .iter()
            .rfind(|(key, _)| key.session_id == session && key.workspace_id == workspace)?;
        if !answer.is_settled() {
            return None;
        }
        Some(json!({
            "schemaVersion": 1, "firstPrompt": answer.wire()?,
            "session": {"session_id":session,"workspace_id":workspace,"terminal_epoch":key.terminal_epoch}
        }))
    }

    fn answer(&self, terminal_epoch: &str) -> Option<FirstPrompt> {
        self.known()
            .answers
            .iter()
            .find(|(session, _)| session.terminal_epoch == terminal_epoch)
            .map(|(_, answer)| *answer)
    }

    /// [`Self::standing`] of a start whose agent runs in another terminal by
    /// now, as after a move to another account or a restart. Why the first one
    /// let the prompt go says nothing of the agent there: it may be gone, or
    /// have the prompt from its conversation.
    pub(crate) fn standing_of_replaced(&self, terminal_epoch: &str) -> FirstPrompt {
        match self.answer(terminal_epoch) {
            Some(FirstPrompt::Written) => FirstPrompt::Written,
            _ => FirstPrompt::Unknown,
        }
    }

    /// What is known of the first prompt of the start that ran in
    /// `terminal_epoch`: what its Host says now, or said before it stopped.
    pub(crate) fn standing(
        &self,
        terminal_epoch: &str,
        host: Option<&HmuxSessionInspection>,
    ) -> FirstPrompt {
        if host.is_none() && self.known().starts.contains(terminal_epoch) {
            return FirstPrompt::Held;
        }
        let said = host.map_or(FirstPrompt::NotSaid, |host| {
            host.first_prompt(terminal_epoch)
        });
        match said {
            // Delivery may still hold the inspection from before the follower heard back.
            FirstPrompt::Held => self
                .answer(terminal_epoch)
                .filter(|answer| answer.is_settled())
                .unwrap_or(said),
            FirstPrompt::NotSaid | FirstPrompt::Unknown => {
                self.answer(terminal_epoch).unwrap_or(said)
            }
            said => said,
        }
    }
}

/// Follows each prompt a Host holds until the Host says what became of it.
pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut following = JoinSet::new();
    loop {
        tokio::select! {
            held = state.first_prompts.next() => {
                following.spawn(follow(Arc::clone(&state), held));
            }
            Some(_) = following.join_next() => {}
        }
    }
}

async fn follow(state: Arc<ServiceState>, held: HeldPrompt) {
    let answer = state
        .credential_aware_workflow_launcher
        .follow_first_prompt(held.session.clone())
        .await;
    settle(&state, held, answer).await;
}

async fn settle(state: &ServiceState, held: HeldPrompt, answer: FirstPrompt) {
    state.first_prompts.answered(&held.session, answer);
    match held.sender {
        // Its first note in Work is read with the answer: open lists and
        // pages read again.
        HeldFor::Start => state.phone_hub.personal_progress.invalidate(),
        HeldFor::Delegation(receipt) => {
            if matches!(answer, FirstPrompt::LetGo(_)) {
                // A later read can finish the same recording if this backend stops.
                let _ = crate::delegation_receipt(state, *receipt).await;
            }
        }
        HeldFor::Note(note) => note.settle(state, held.session, answer).await,
        HeldFor::Message(message) => message.settle(state, held.session, answer).await,
        HeldFor::Notice(notice) => notice.settle(state, &held.session, answer).await,
    }
}

/// Settles every prompt held now as if its Host had said `answer`. How many.
#[cfg(test)]
pub(crate) async fn settle_all(state: &ServiceState, answer: FirstPrompt) -> usize {
    let held = std::mem::take(&mut state.first_prompts.known().queue);
    let count = held.len();
    for held in held {
        settle(state, held, answer).await;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_session_protocol::FreshPromptLetGoReason;

    fn said(value: Value) -> FirstPrompt {
        FirstPrompt::of(Some(&serde_json::from_value(value).unwrap()))
    }

    #[test]
    fn a_state_or_reason_this_backend_does_not_know_reads_as_not_said() {
        assert_eq!(FirstPrompt::of(None), FirstPrompt::NotSaid);
        assert_eq!(said(json!({"state": "held"})), FirstPrompt::Held);
        assert_eq!(said(json!({"state": "written"})), FirstPrompt::Written);
        for (token, reason) in [
            ("person_prompt", FreshPromptLetGoReason::PersonPrompt),
            ("agent_exited", FreshPromptLetGoReason::AgentExited),
            ("write_failed", FreshPromptLetGoReason::WriteFailed),
        ] {
            let answer = said(json!({"state": "let_go", "reason": token}));
            assert_eq!(answer, FirstPrompt::LetGo(reason));
            assert_eq!(
                answer.wire(),
                Some(json!({"state": "let_go", "reason": token}))
            );
        }
        for unknown in [
            json!({"state": "handed_over"}),
            json!({"state": "let_go"}),
            json!({"state": "let_go", "reason": "moon_phase"}),
        ] {
            assert_eq!(said(unknown), FirstPrompt::NotSaid);
        }
        assert_eq!(FirstPrompt::NotSaid.wire(), None);
    }

    fn session() -> WorkflowSessionGenerationV1 {
        serde_json::from_value::<WorkflowSessionGenerationV1>(json!({
            "sessionId": "session", "workspaceId": "workspace", "providerId": "claude",
            "runnerPrincipal": "runner", "runnerInstance": "instance", "channelEpoch": "1",
            "hostInstanceId": "host", "terminalEpoch": "terminal-1",
        }))
        .unwrap()
    }

    #[test]
    fn geminis_first_windows_report_shows_the_held_message_as_written_before_exit() {
        let prompts = FirstPrompts::default();
        let mut start = session();
        start.provider_id = dure_app::ProviderIdV1::new("gemini").unwrap();
        let mut shown = json!({
            "schema_version": 1, "session_id": start.session_id, "workspace_id": start.workspace_id,
            "session_class": "managed", "provider_id": start.provider_id, "lifecycle": "ready",
            "health": "healthy", "runner_principal": start.runner_principal,
            "runner_instance": start.runner_instance, "channel_epoch": start.channel_epoch,
            "host_instance_id": start.host_instance_id, "terminal_epoch": start.terminal_epoch,
            "output_seq": "1"
        });
        // The Host typed the message before it could publish any agent state.
        // Its first projection can reach sessions.show ahead of the watcher.
        prompts.follow(start, HeldFor::Start);
        assert_eq!(prompts.shown(&shown), Some(json!({"state": "held"})));
        shown["agentRuntimeState"] = json!({
            "terminal_epoch": "terminal-1", "revision": "1", "observed_through_output_seq": "1",
            "source": "provider_event", "activity": "working", "attention": "none",
            "lifecycle": "running", "turn_completed_count": "0", "fresh_prompt": {"state": "written"}
        });
        assert_eq!(prompts.shown(&shown), Some(json!({"state": "written"})));

        // Neither activity alone nor another terminal proves this message was typed.
        for (field, value) in [
            ("terminal_epoch", json!("another-terminal")),
            ("revision", json!("invalid")),
            ("fresh_prompt", Value::Null),
        ] {
            let mut uncertain = shown.clone();
            uncertain["agentRuntimeState"][field] = value;
            assert_eq!(prompts.shown(&uncertain), Some(json!({"state": "held"})));
        }
        // Gemini may instead be working on a line the person typed first.
        let dropped = json!({"state": "let_go", "reason": "person_prompt"});
        shown["agentRuntimeState"]["fresh_prompt"] = dropped.clone();
        assert_eq!(prompts.shown(&shown), Some(dropped));
    }

    #[test]
    fn an_answer_counts_for_its_own_start_only() {
        let prompts = FirstPrompts::default();
        let gone = FirstPrompt::LetGo(FreshPromptLetGoReason::AgentExited);
        prompts.answered(&session(), gone);
        assert_eq!(prompts.standing("terminal-1", None), gone);
        assert_eq!(prompts.standing("terminal-2", None), FirstPrompt::NotSaid);
    }

    #[test]
    fn a_start_asked_for_again_is_watched_once_and_keeps_what_its_host_said() {
        let prompts = FirstPrompts::default();
        let waiting = || prompts.known().queue.len();
        prompts.follow(session(), HeldFor::Start);
        prompts.follow(session(), HeldFor::Start);
        assert_eq!(waiting(), 1);
        assert_eq!(prompts.standing("terminal-1", None), FirstPrompt::Held);

        // Nobody could say: asked for again, its Host is asked again.
        prompts.answered(&session(), FirstPrompt::Unknown);
        prompts.follow(session(), HeldFor::Start);
        assert_eq!(waiting(), 2);

        let gone = FirstPrompt::LetGo(FreshPromptLetGoReason::AgentExited);
        prompts.answered(&session(), gone);
        prompts.follow(session(), HeldFor::Start);
        assert_eq!(waiting(), 2);
        prompts.answered(&session(), FirstPrompt::Unknown);
        assert_eq!(prompts.standing("terminal-1", None), gone);
    }
}
