//! A projection of the selected native client's ordered provider events.

use super::CodexConnectionDriverError;
use dure_app::AgentTurnFailureReasonV1;
use hmux_client::{
    AGENT_STATE_REPORT_MAX_WORKING_TTL_MS, AgentRuntimeActivity, AgentRuntimeAttention,
    AgentStartupGate, AgentStateReport, AgentTurnFailure, ProviderConversationIdentity,
    SessionFence,
};
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf};

#[derive(Default)]
pub(crate) struct Lifecycle {
    pub(crate) progress: super::progress::Progress,
    descendants: super::descendants::Descendants,
    pub(crate) own_report: Option<AgentStateReport>,
    pending: HashMap<(u64, String), Pending>,
    selection: Option<(u64, String)>,
    connection: Option<u64>,
    initialized: bool,
    thread: Option<String>,
    thread_path: Option<PathBuf>,
    turn: Option<Turn>,
    goal: Option<String>,
    goal_revision: u64,
    event_revision: u64,
    reconciliation_sequence: u64,
    hook_review: HookReview,
}

/// Codex's question about hooks nobody has approved. It asks once, before its
/// first conversation.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum HookReview {
    #[default]
    Unasked,
    Asking,
    /// Codex went on to a conversation. The Host may still show the question.
    Answered,
    /// Codex went on, and the Host shows no question.
    Over,
}

struct Pending {
    wake_message: Option<String>,
    method: String,
    thread: Option<String>,
    goal_revision: u64,
    event_revision: u64,
}

enum Turn {
    Active(String),
    Successful {
        id: String,
        completion: CompletionDelivery,
    },
    /// A turn that failed or was interrupted, and how its end reads to the
    /// Host.
    Ended(String, Ending),
}

/// How a turn that did not succeed reads to the Host. Every report of the
/// ended turn repeats it: the Host ends a gate or a failure at the first
/// report without it, so a status read after the turn would end it early.
#[derive(Clone, Copy)]
enum Ending {
    /// An ended turn and no more.
    Plain,
    /// The account's login is missing or expired, so Codex is signed out,
    /// mid-conversation or at its start. The Host holds prompts at the
    /// sign-in gate.
    SignedOut,
    /// The turn stopped at the account's limit, so a move to another account
    /// goes at once instead of waiting for the person (#3246).
    Limit(AgentTurnFailure),
    /// A fault that passes cut the turn off, so that recovery goes on with it
    /// (#4529). It ends once the Host was `told` and other work followed: said
    /// again after that, it would read as a new one.
    CutOff { told: bool },
}

impl Ending {
    fn of(turn: &Value) -> Self {
        match crate::codex_timeline_bridge::turn_failure_reason(turn) {
            Some(AgentTurnFailureReasonV1::AuthenticationFailed) => Self::SignedOut,
            Some(AgentTurnFailureReasonV1::UsageLimit) => Self::Limit(AgentTurnFailure::UsageLimit),
            Some(AgentTurnFailureReasonV1::RateLimit) => Self::Limit(AgentTurnFailure::RateLimit),
            Some(AgentTurnFailureReasonV1::ProviderError)
                if crate::codex_timeline_bridge::passing_failure_cause(turn).is_some() =>
            {
                Self::CutOff { told: false }
            }
            _ => Self::Plain,
        }
    }

    fn failed(waiting: AgentStateReport, failure: AgentTurnFailure) -> AgentStateReport {
        AgentStateReport {
            attention: AgentRuntimeAttention::Error,
            turn_failure: Some(failure),
            ..waiting
        }
    }

    fn report(self, waiting: AgentStateReport) -> AgentStateReport {
        match self {
            Self::Plain => waiting,
            Self::SignedOut => AgentStateReport {
                attention: AgentRuntimeAttention::InputRequired,
                startup_gate: Some(AgentStartupGate::Login),
                ..waiting
            },
            Self::Limit(failure) => Self::failed(waiting, failure),
            Self::CutOff { .. } => Self::failed(waiting, AgentTurnFailure::ProviderError),
        }
    }
}

#[derive(PartialEq)]
enum CompletionDelivery {
    Pending,
    Admitted,
    Superseded,
}

impl Turn {
    fn id(&self) -> &str {
        match self {
            Self::Active(id) | Self::Successful { id, .. } | Self::Ended(id, _) => id,
        }
    }
}

pub(super) fn identifier(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| {
        !value.is_empty()
            && value.len() <= 256
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._:+-".contains(&byte))
    })
}

impl Lifecycle {
    pub(crate) fn admitted(&mut self, report: &AgentStateReport) {
        // Work ahead of rest (`host_reports`) settles nothing yet: the rest has
        // to arrive as well.
        if self.hook_review == HookReview::Answered
            && !report.identity_only
            && (report.activity == AgentRuntimeActivity::Waiting || self.has_active_turn())
        {
            self.hook_review = HookReview::Over;
        }
        if let Some(Turn::Ended(_, ending @ Ending::CutOff { .. })) = &mut self.turn
            && !report.identity_only
        {
            if report.turn_failure.is_some() {
                *ending = Ending::CutOff { told: true };
            } else if matches!(ending, Ending::CutOff { told: true }) {
                *ending = Ending::Plain;
                if let Some(previous) = &mut self.own_report {
                    previous.attention = AgentRuntimeAttention::None;
                    previous.turn_failure = None;
                }
            }
            return;
        }
        let Some(Turn::Successful { id, completion }) = &mut self.turn else {
            return;
        };
        if report.turn_completion_id.as_deref() == Some(id) {
            *completion = CompletionDelivery::Admitted;
        } else if !report.identity_only
            && report.turn_completion_id.is_none()
            && *completion == CompletionDelivery::Admitted
        {
            // The Host retires an admitted completion when later activity
            // supersedes it. Replaying that ID would deduplicate the entire
            // report, including a resource's subsequent return to waiting.
            *completion = CompletionDelivery::Superseded;
            if let Some(previous) = &mut self.own_report
                && previous.turn_completion_id.as_deref() == Some(id)
            {
                previous.turn_completed = false;
                previous.turn_completion_id = None;
            }
        }
    }

    pub(crate) fn client(
        &mut self,
        connection: u64,
        message: &Value,
    ) -> Result<(), CodexConnectionDriverError> {
        let Some(
            method @ ("initialize"
            | "account/read"
            | "hooks/list"
            | "thread/start"
            | "thread/resume"
            | "thread/fork"
            | "thread/goal/get"
            | "thread/read"
            | "turn/start"
            | "mcpServer/tool/call"),
        ) = message.get("method").and_then(Value::as_str)
        else {
            return Ok(());
        };
        if method == "thread/read" && !Self::owns_request_id(message) {
            return Ok(());
        }
        // Fork to Codex launches a new session. A fork inside an existing
        // session cannot replace the Host's bound conversation identity.
        if method == "thread/fork" && self.thread.is_some() {
            return Ok(());
        }
        let creates_thread = matches!(method, "thread/start" | "thread/fork");
        if creates_thread && super::is_side_thread(message) {
            return Ok(());
        }
        let id = message
            .get("id")
            .ok_or_else(|| CodexConnectionDriverError::new("request_id_invalid"))?;
        if self.pending.len() >= 32 {
            return Err(CodexConnectionDriverError::new("native_request_capacity"));
        }
        // Native helper clients independently allocate the same JSON-RPC IDs.
        // Scope observation only; the wire payload remains untouched.
        let key = (connection, id.to_string());
        if self.pending.contains_key(&key) {
            return Err(CodexConnectionDriverError::new("native_request_id_in_use"));
        }
        if creates_thread || method == "thread/resume" {
            self.selection = Some(key.clone());
            self.event_revision += 1;
        }
        if matches!(method, "turn/start" | "mcpServer/tool/call") {
            self.event_revision += 1;
        }
        self.pending.insert(
            key,
            Pending {
                wake_message: (method == "turn/start")
                    .then(|| super::progress::wake_message(message))
                    .flatten(),
                method: method.into(),
                thread: message
                    .pointer("/params/threadId")
                    .and_then(identifier)
                    .map(str::to_owned),
                goal_revision: self.goal_revision,
                event_revision: self.event_revision,
            },
        );
        Ok(())
    }

    pub(super) fn owns_request_id(message: &Value) -> bool {
        message
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("dure/native-state/"))
    }

    pub(crate) fn is_selected_connection(&self, connection: u64) -> bool {
        self.connection == Some(connection)
    }

    pub(crate) fn disconnected(&mut self, connection: u64) {
        // A helper disappearing does not prove that its tool stopped. The
        // relay drains the owned upstream response before releasing this work.
        self.pending.retain(|(owner, _), pending| {
            *owner != connection || pending.method == "mcpServer/tool/call"
        });
        if self
            .selection
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection)
        {
            self.selection = None;
        }
        if self.is_selected_connection(connection) {
            self.connection = None;
        }
    }

    pub(crate) fn has_pending_tools(&self, connection: u64) -> bool {
        self.pending.iter().any(|((owner, _), pending)| {
            *owner == connection && pending.method == "mcpServer/tool/call"
        })
    }

    pub(crate) fn tool_call_report(
        &mut self,
        connection: u64,
        message: &Value,
        fence: &SessionFence,
    ) -> Option<AgentStateReport> {
        if message.get("method").and_then(Value::as_str) != Some("mcpServer/tool/call") {
            return None;
        }
        let key = (connection, message.get("id")?.to_string());
        if self.pending.get(&key)?.method != "mcpServer/tool/call" {
            return None;
        }
        let mut report = self.protect_report(
            self.own_report
                .clone()
                .unwrap_or_else(|| self.report(fence, AgentRuntimeActivity::Working, None, false)),
        );
        report.progress = self.progress.take(std::time::Instant::now(), true);
        Some(report)
    }

    pub(crate) fn reject_unforwarded_tool(&mut self, connection: u64, message: &Value) {
        if let Some(id) = message.get("id") {
            let key = (connection, id.to_string());
            if self
                .pending
                .get(&key)
                .is_some_and(|pending| pending.method == "mcpServer/tool/call")
            {
                self.pending.remove(&key);
                self.event_revision += 1;
            }
        }
    }

    pub(crate) fn reconciliation_request(&mut self, connection: u64) -> Option<Value> {
        if !self.is_selected_connection(connection) {
            return None;
        }
        let thread = self.thread.as_ref()?;
        // One metadata read may be outstanding. Retired replies stay private
        // by their reserved namespace, but can never consume a newer request.
        self.pending
            .retain(|_, pending| pending.method != "thread/read");
        if self.pending.len() >= 32 {
            return None;
        }
        self.reconciliation_sequence += 1;
        let request = json!({
            "id": format!("dure/native-state/{}", self.reconciliation_sequence),
            "method": "thread/read", "params": {"threadId": thread, "includeTurns": false}
        });
        self.client(connection, &request).ok()?;
        Some(request)
    }

    pub(crate) fn provider(
        &mut self,
        connection: u64,
        message: &Value,
        fence: &SessionFence,
    ) -> Result<Option<AgentStateReport>, CodexConnectionDriverError> {
        let now = std::time::Instant::now();
        let progress_event = self.is_selected_connection(connection)
            && self
                .thread
                .as_deref()
                .is_some_and(|thread| self.progress.observe(message, thread, now));
        // Token/output deltas are not lifecycle evidence. Keep the ancestry
        // walk off the high-volume native transport path.
        if let Some(method) = message.get("method").and_then(Value::as_str)
            && !progress_event
            && !matches!(
                method,
                "thread/started"
                    | "thread/status/changed"
                    | "thread/closed"
                    | "turn/started"
                    | "turn/completed"
                    | "thread/goal/updated"
                    | "thread/goal/cleared"
            )
        {
            return Ok(None);
        }
        let previous_thread = self.thread.clone();
        let previously_working = self.resource_working();
        if self.is_selected_connection(connection) {
            self.descendants.observe(message);
        }
        let own_report = self.selected_provider(connection, message, fence)?;
        if self.thread != previous_thread {
            self.own_report = None;
            self.progress.reset();
        }
        if let Some(report) = &own_report {
            if message.get("method").and_then(Value::as_str) == Some("thread/status/changed")
                && self.is_selected_connection(connection)
                && message.pointer("/params/threadId").and_then(Value::as_str)
                    == self.thread.as_deref()
            {
                self.progress
                    .activity(report.activity == AgentRuntimeActivity::Working);
            }
            match &mut self.own_report {
                Some(previous) if report.identity_only => {
                    // A picker refresh updates identity, not the ordered turn state.
                    previous.conversation_identity = report.conversation_identity.clone();
                }
                _ => self.own_report = Some(report.clone()),
            }
        }
        let working = self.resource_working();
        let report = match own_report {
            Some(report) => report,
            None if working != previously_working || self.progress.dirty() => {
                match &self.own_report {
                    Some(report) => {
                        let mut report = report.clone();
                        // This is an ordered resource transition, not a picker
                        // refresh. It must settle the activity we previously held.
                        report.identity_only = false;
                        if working == previously_working {
                            report.turn_completed = false;
                            report.turn_completion_id = None;
                        }
                        report
                    }
                    None => return Ok(None),
                }
            }
            None => return Ok(None),
        };
        let mut report = self.protect_report(report);
        if !report.identity_only {
            report.progress = self.progress.take(now, working);
            // The Host refuses an edge beside a finished turn or an attention,
            // and either of them ends a compaction there by itself.
            report.compaction = self.progress.compaction_edge.take().filter(|_| {
                !report.turn_completed && report.attention == AgentRuntimeAttention::None
            });
        }
        Ok(Some(report))
    }

    pub(crate) fn protect_report(&self, mut report: AgentStateReport) -> AgentStateReport {
        if self.resource_working() || self.pending_turn_start() {
            // Completion belongs to the whole selected subtree. Preserve the
            // parent's ordered result until its last working descendant settles.
            report.activity = AgentRuntimeActivity::Working;
            report.identity_only = false;
            report.turn_completed = false;
            report.turn_completion_id = None;
            report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
            // A gate, a turn's failure and their attention are reported only
            // while the provider waits; the Host refuses them beside work. The
            // kept report repeats them once the work settles.
            if report.startup_gate.take().is_some()
                || report.attention == AgentRuntimeAttention::Error
            {
                report.attention = AgentRuntimeAttention::None;
            }
            report.turn_failure = None;
        }
        report
    }

    fn resource_working(&self) -> bool {
        self.descendants_working()
            || self
                .pending
                .values()
                .any(|pending| pending.method == "mcpServer/tool/call")
    }

    fn descendants_working(&self) -> bool {
        self.thread
            .as_deref()
            .is_some_and(|thread| self.descendants.working(thread))
    }

    fn pending_turn_start(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.method == "turn/start" && pending.thread == self.thread)
    }

    fn selected_provider(
        &mut self,
        connection: u64,
        message: &Value,
        fence: &SessionFence,
    ) -> Result<Option<AgentStateReport>, CodexConnectionDriverError> {
        if message.get("method").is_none()
            && message
                .get("id")
                .and_then(|id| self.pending.get(&(connection, id.to_string())))
                .is_some_and(|pending| pending.method == "mcpServer/tool/call")
            && !((message.get("result").is_some() && message.get("error").is_none())
                || (message.get("result").is_none()
                    && message.get("error").is_some_and(Value::is_object)))
        {
            // An ID alone is not an observed tool completion.
            return Ok(None);
        }
        if message.get("method").is_none()
            && let Some(pending) = message
                .get("id")
                .and_then(|id| self.pending.remove(&(connection, id.to_string())))
        {
            if message.get("error").is_some() {
                return Ok(None);
            }
            if pending.method == "turn/start"
                && self.is_selected_connection(connection)
                && pending.thread == self.thread
            {
                if let (Some(interaction), Some(turn)) = (
                    pending.wake_message,
                    message.pointer("/result/turn/id").and_then(identifier),
                ) {
                    self.progress.correlate(interaction, turn);
                }
                return Ok(None);
            }
            if matches!(
                pending.method.as_str(),
                "turn/start" | "mcpServer/tool/call"
            ) {
                return Ok(None);
            }
            if pending.method == "thread/read" {
                return Ok(self.reconciled_report(message, &pending, fence));
            }
            if pending.method == "initialize" {
                // This driver owns a fresh app-server with no loaded thread.
                // Admit its ready boundary before the TUI can accept input;
                // otherwise the first Enter cannot clear Host draft tracking.
                if self.initialized || self.thread.is_some() || message.get("result").is_none() {
                    return Ok(None);
                }
                self.initialized = true;
                return Ok(Some(self.report(
                    fence,
                    AgentRuntimeActivity::Waiting,
                    None,
                    false,
                )));
            }
            if pending.method == "account/read" {
                return Ok(self.sign_in_report(message, fence));
            }
            if pending.method == "hooks/list" {
                return Ok(self.hook_review_report(message, fence));
            }
            if pending.method == "thread/goal/get" {
                if !self.is_selected_connection(connection)
                    || pending.thread != self.thread
                    || pending.goal_revision != self.goal_revision
                {
                    return Ok(None);
                }
                let goal = message.pointer("/result/goal");
                if goal == Some(&Value::Null) {
                    self.goal = Some("none".into());
                } else if let Some(goal) = goal {
                    self.adopt_goal(goal);
                }
                self.event_revision += 1;
                return Ok(self.completion_report(fence));
            }
            self.end_hook_review();
            if message.get("id").map(|id| (connection, id.to_string())) != self.selection {
                return Ok(None);
            }
            if message
                .pointer("/result/thread/ephemeral")
                .and_then(Value::as_bool)
                == Some(true)
                || message
                    .pointer("/result/thread/parentThreadId")
                    .is_some_and(|value| !value.is_null())
            {
                return Ok(self.unsettled_hook_review(fence));
            }
            let thread = message
                .pointer("/result/thread/id")
                .and_then(identifier)
                .ok_or_else(|| CodexConnectionDriverError::new("native_thread_invalid"))?;
            let thread_path = Self::resumable_thread_path(message);
            self.connection = Some(connection);
            if self.thread.as_deref() != Some(thread) {
                self.event_revision += 1;
                self.thread = Some(thread.into());
                self.thread_path = thread_path;
                self.turn = message
                    .pointer("/result/thread/turns")
                    .and_then(Value::as_array)
                    .and_then(|turns| turns.last())
                    .and_then(|turn| {
                        Some((
                            turn.get("id").and_then(identifier)?,
                            turn.get("status")?.as_str()?,
                        ))
                    })
                    .map(|(id, status)| {
                        if status == "inProgress" {
                            Turn::Active(id.into())
                        } else {
                            // A resumed thread's last turn ended before this
                            // session, maybe on the account a limit moved it
                            // off: how it ended is not this session's to say.
                            Turn::Ended(id.into(), Ending::Plain)
                        }
                    });
                // Only a resume waits for a goal read. A fork starts with no goal.
                self.goal = (pending.method != "thread/resume").then(|| "none".into());
                self.goal_revision += 1;
            } else if thread_path.is_some() {
                self.thread_path = thread_path;
            }
            let active = message
                .pointer("/result/thread/status/type")
                .and_then(Value::as_str)
                == Some("active");
            let report = if active {
                self.active_report(fence, &message["result"]["thread"]["status"])
            } else {
                let identity_only = self.hook_review != HookReview::Answered;
                self.report(fence, AgentRuntimeActivity::Waiting, None, identity_only)
            };
            if report.identity_only && report.conversation_identity.is_none() {
                return Ok(None);
            }
            return Ok(Some(report));
        }
        let Some(params) = message.get("params") else {
            return Ok(None);
        };
        if !self.is_selected_connection(connection)
            || params.get("threadId").and_then(Value::as_str) != self.thread.as_deref()
            || self.thread.is_none()
        {
            return Ok(None);
        }
        let report = match message.get("method").and_then(Value::as_str) {
            Some("thread/status/changed")
                if params.pointer("/status/type").and_then(Value::as_str) == Some("active") =>
            {
                self.event_revision += 1;
                Some(self.active_report(fence, &params["status"]))
            }
            Some("thread/goal/updated") => {
                self.event_revision += 1;
                self.goal_revision += 1;
                if let Some(goal) = params.get("goal") {
                    self.adopt_goal(goal);
                }
                self.completion_report(fence)
            }
            Some("thread/goal/cleared") => {
                self.event_revision += 1;
                self.goal_revision += 1;
                self.goal = Some("none".into());
                self.completion_report(fence)
            }
            Some("turn/started") => {
                let turn_id = params
                    .pointer("/turn/id")
                    .and_then(identifier)
                    .ok_or_else(|| CodexConnectionDriverError::new("native_turn_invalid"))?;
                if self.turn.as_ref().is_some_and(|turn| turn.id() == turn_id) {
                    return Ok(None);
                }
                self.turn = Some(Turn::Active(turn_id.into()));
                self.event_revision += 1;
                Some(self.report(fence, AgentRuntimeActivity::Working, None, false))
            }
            Some("turn/completed") => {
                let turn = params
                    .get("turn")
                    .ok_or_else(|| CodexConnectionDriverError::new("native_turn_invalid"))?;
                let turn_id = turn
                    .get("id")
                    .and_then(identifier)
                    .ok_or_else(|| CodexConnectionDriverError::new("native_turn_invalid"))?;
                if !matches!(&self.turn, Some(Turn::Active(id)) if id == turn_id) {
                    return Ok(None);
                }
                match turn.get("status").and_then(Value::as_str) {
                    Some("failed" | "interrupted") => {
                        self.event_revision += 1;
                        self.turn = Some(Turn::Ended(turn_id.into(), Ending::of(turn)));
                        Some(self.ended_report(fence))
                    }
                    Some("completed") => {
                        self.event_revision += 1;
                        self.turn = Some(Turn::Successful {
                            id: turn_id.into(),
                            completion: CompletionDelivery::Pending,
                        });
                        self.completion_report(fence)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        Ok(report)
    }

    /// Codex reads the account before it starts a session and shows its
    /// sign-in screen when the app-server has no usable login, a missing one
    /// and an expired one alike (observed on Codex 0.166.0). Codex then waits
    /// for a person and reads no input, including a prompt its launch command
    /// carried. Only an explicit signed-out reading before any conversation
    /// exists claims that; the first turn after sign-in clears the attention.
    /// The report names the sign-in gate, so a Codex that exits from that
    /// screen leaves the Host a typed cause instead of a bare exit status.
    fn sign_in_report(&self, message: &Value, fence: &SessionFence) -> Option<AgentStateReport> {
        let signed_out = self.thread.is_none()
            && message
                .get("result")
                .is_some_and(dure_provider_adapter::codex_account_signed_out);
        signed_out.then(|| {
            Ending::SignedOut.report(self.report(fence, AgentRuntimeActivity::Waiting, None, false))
        })
    }

    /// Codex lists its hooks before it starts, resumes or forks a conversation.
    /// With one that nobody has approved, or that changed since, it shows
    /// "Hooks need review" and waits for a person, a prompt its launch command
    /// carried behind it. That holds for a hook that is switched off as well
    /// (observed on Codex 0.142.5 and 0.179.0). A signed-out Codex lists them
    /// only after the sign-in. Later a list is the person's own look at the
    /// hooks.
    fn hook_review_report(
        &mut self,
        message: &Value,
        fence: &SessionFence,
    ) -> Option<AgentStateReport> {
        let needs_review = message
            .pointer("/result/data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|folder| folder.get("hooks")?.as_array())
            .flatten()
            .any(|hook| {
                matches!(
                    hook.get("trustStatus").and_then(Value::as_str),
                    Some("untrusted" | "modified")
                )
            });
        let before_any_conversation = self.selection.is_none()
            && matches!(self.hook_review, HookReview::Unasked | HookReview::Asking);
        if !needs_review || !before_any_conversation {
            return None;
        }
        self.hook_review = HookReview::Asking;
        self.unsettled_hook_review(fence)
    }

    /// Codex is in a conversation: the person has answered, if it asked.
    fn end_hook_review(&mut self) {
        self.hook_review = match self.hook_review {
            HookReview::Unasked | HookReview::Over => HookReview::Over,
            HookReview::Asking | HookReview::Answered => HookReview::Answered,
        };
    }

    /// What only the driver can tell the Host about the question, first and in
    /// recovery. In a conversation it follows, that is for the conversation's
    /// own reports: they know of its turns.
    pub(crate) fn unsettled_hook_review(&self, fence: &SessionFence) -> Option<AgentStateReport> {
        let attention = match self.hook_review {
            HookReview::Asking => AgentRuntimeAttention::InputRequired,
            HookReview::Answered if self.thread.is_none() => AgentRuntimeAttention::None,
            _ => return None,
        };
        Some(AgentStateReport {
            attention,
            ..self.report(fence, AgentRuntimeActivity::Waiting, None, false)
        })
    }

    /// `report` as the Host has to hear it. A report of rest alone keeps a
    /// question open there, as some providers send one while they still ask. So
    /// the first after Codex's question about hooks follows one of work: Codex
    /// has started its conversation, and a launch without a prompt, a resume or
    /// a fork has no turn that would say so.
    pub(crate) fn host_reports(
        &self,
        report: AgentStateReport,
        fence: &SessionFence,
    ) -> Vec<AgentStateReport> {
        let rests_after_question = self.hook_review == HookReview::Answered
            && !report.identity_only
            && report.activity == AgentRuntimeActivity::Waiting
            && report.attention == AgentRuntimeAttention::None;
        rests_after_question
            .then(|| self.report(fence, AgentRuntimeActivity::Working, None, false))
            .into_iter()
            .chain([report])
            .collect()
    }

    /// Whether the Host may lack the question or its end.
    pub(crate) fn hook_review_is_unsettled(&self) -> bool {
        matches!(self.hook_review, HookReview::Asking | HookReview::Answered)
    }

    fn has_active_turn(&self) -> bool {
        matches!(self.turn, Some(Turn::Active(_)))
    }

    fn reconciled_report(
        &self,
        message: &Value,
        pending: &Pending,
        fence: &SessionFence,
    ) -> Option<AgentStateReport> {
        if pending.thread != self.thread
            || pending.event_revision != self.event_revision
            || message.pointer("/result/thread/id").and_then(identifier) != self.thread.as_deref()
        {
            return None;
        }
        match message
            .pointer("/result/thread/status/type")
            .and_then(Value::as_str)
        {
            Some("active") => {
                Some(self.active_report(fence, &message["result"]["thread"]["status"]))
            }
            Some("idle" | "systemError") if self.pending_turn_start() => None,
            // Codex retains systemError after a failed native turn. That is
            // not an end proof by itself; the exact ordered terminal event is.
            Some("systemError") if matches!(self.turn, Some(Turn::Ended(..))) => {
                Some(self.ended_report(fence))
            }
            Some("idle") => match &self.turn {
                Some(Turn::Ended(..)) => Some(self.ended_report(fence)),
                Some(Turn::Successful { .. }) => self.completion_report(fence),
                // The stream has not confirmed termination. A metadata read
                // alone must not manufacture an end or clear a protected draft.
                Some(Turn::Active(_)) => None,
                None => Some(self.report(fence, AgentRuntimeActivity::Waiting, None, false)),
            },
            _ => None,
        }
    }

    pub(crate) fn completion_report(&self, fence: &SessionFence) -> Option<AgentStateReport> {
        let Some(Turn::Successful {
            id: turn,
            completion,
        }) = &self.turn
        else {
            return None;
        };
        // A resume whose goal has not arrived is not an idle proof. Goal reads
        // and updates share this ordered connection and settle this boundary.
        let working = !matches!(
            self.goal.as_deref(),
            Some("none" | "complete" | "paused" | "blocked" | "usageLimited" | "budgetLimited")
        );
        Some(
            self.report(
                fence,
                if working {
                    AgentRuntimeActivity::Working
                } else {
                    AgentRuntimeActivity::Waiting
                },
                (*completion != CompletionDelivery::Superseded
                    && matches!(self.goal.as_deref(), Some("none" | "complete")))
                .then(|| turn.clone()),
                false,
            ),
        )
    }

    /// The ended turn's report, with how it ended.
    fn ended_report(&self, fence: &SessionFence) -> AgentStateReport {
        let waiting = self.report(fence, AgentRuntimeActivity::Waiting, None, false);
        match &self.turn {
            Some(Turn::Ended(_, ending)) => ending.report(waiting),
            _ => waiting,
        }
    }

    /// Codex owns the complete active flags, including concurrent approvals.
    /// A waiting active turn is not a completed turn or an idle stop boundary.
    fn active_report(&self, fence: &SessionFence, status: &Value) -> AgentStateReport {
        let flags = status.get("activeFlags").and_then(Value::as_array);
        let has_flag = |flag: &str| {
            flags.is_some_and(|flags| flags.iter().any(|value| value.as_str() == Some(flag)))
        };
        let attention = if has_flag("waitingOnApproval") {
            AgentRuntimeAttention::ApprovalRequired
        } else if has_flag("waitingOnUserInput") {
            AgentRuntimeAttention::InputRequired
        } else {
            AgentRuntimeAttention::None
        };
        let activity = if attention == AgentRuntimeAttention::None {
            AgentRuntimeActivity::Working
        } else {
            AgentRuntimeActivity::Waiting
        };
        AgentStateReport {
            attention,
            ..self.report(fence, activity, None, false)
        }
    }

    fn adopt_goal(&mut self, goal: &Value) {
        if goal.get("threadId").and_then(Value::as_str) == self.thread.as_deref() {
            self.goal = goal
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }

    fn resumable_thread_path(message: &Value) -> Option<PathBuf> {
        let path = PathBuf::from(message.pointer("/result/thread/path")?.as_str()?);
        path.is_absolute().then_some(path)
    }

    fn conversation_identity(&self, fence: &SessionFence) -> Option<ProviderConversationIdentity> {
        let thread = self.thread.as_ref()?;
        let path = self.thread_path.as_ref()?;
        path.is_file().then(|| ProviderConversationIdentity {
            provider_id: "codex".into(),
            conversation_id: thread.clone(),
            previous_conversation_id: None,
            expected_fence: Some(fence.clone()),
        })
    }

    fn report(
        &self,
        fence: &SessionFence,
        activity: AgentRuntimeActivity,
        completion: Option<String>,
        identity_only: bool,
    ) -> AgentStateReport {
        AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            identity_only,
            activity,
            attention: AgentRuntimeAttention::None,
            turn_completed: completion.is_some(),
            turn_completion_id: completion,
            causality: None,
            working_ttl_ms: (activity == AgentRuntimeActivity::Working)
                .then_some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS),
            conversation_identity: self.conversation_identity(fence),
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        }
    }
}
