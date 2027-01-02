//! The hub's own watch over this computer's terminal agents (#1246 S3).
//!
//! It is a reader of the Host pass (`host_pass.rs`). While this backend hosts
//! a home of its own and a paired phone takes alerts, or while a desktop
//! reads notices for grouped limits, it widens the pass to
//! every open terminal agent and raises, through the alert owner, what each
//! reading is due to tell (`dure_phone_hub::attention`), under the person's
//! rules. What it heard of each agent is kept in the owner's record, not
//! here: a restart reads again and compares again. Each reading it is handed
//! goes into the hub's rows at once, in memory alone, before its alert is
//! raised: the catalog serves what it shows, the approval among it, on the
//! rows no screen holds (`dure_phone_hub::watched_rows`, `live_states.rs`).
//!
//! The pass reads without waiting and raising waits for the push service, so
//! the reader hands what it is given, in order, to a task of its own. While
//! that task is still on one pass, it sits the next out: what it is handed
//! never piles up behind a slow push service, and is never older than a
//! pass. So it does with each read between two passes, where a nudge waits
//! for it. The pass is still read for the hub's rows meanwhile.
//!
//! Between passes a Host change, a screen alert or a phone write nudges
//! the watch, even with a screen attached. Without a screen it also reads
//! working agents every 5 s when their subscription is unavailable or a
//! change still needs a successful probe.
//!
//! The agents on chat have no Host to read. While the watch runs, a feed of
//! their conversations tells each change (`chat_watch.rs`), and the same task
//! looks at it the same way, under their agent ids.
//!
//! An approval or a question of an agent that another agent started is its
//! lead's to answer first (#4149): the watch looks again until a minute after
//! it began, and tells the person then, or once the lead can't answer it.
//!
//! A backend lists it as `alerts.v1`.

#[path = "answer_alerts.rs"]
mod answer_alerts;
#[path = "limit_notices.rs"]
mod limit_notices;

pub(crate) use limit_notices::{LimitMoves, LimitNotice, owns_limit, owns_limit_for_session};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1, DomainStore as _};
use dure_app_sqlite::{NativeTerminalAgentV1, SqliteDomainStore};
use dure_hub_protocol::push::{PushApproval, PushChatApproval, PushId};
use dure_phone_hub::alerts::{
    AgentFacts, Alert, Approval, MAX_EVENT_ID_BYTES, Occasion, Producer, Raised, Subject,
};
use dure_phone_hub::attention::{self, Episode, EpisodeKind, Heard, Reading};
use dure_phone_hub::layout::SidebarLayout;
use dure_phone_hub::row_state;
use dure_phone_hub::seats;
use dure_phone_hub::watched_rows::{self, Writer};
use hmux_session_protocol::{AgentRuntimeAttention, AgentRuntimeLifecycle};
use serde::Deserialize as _;
use tokio::sync::mpsc;

use super::Alerting;
use super::alerts::{FirstLook, Runtime, WatchPass, now_ms};
use super::chat_watch::{self, ChatFeed, ChatNews, Conversation, Untold};
use super::lead_wait::{Asking, lead_answers_until};
use super::live_states::RowsWriter;
use super::reconcile_wakes::AgentObservation;
use crate::ServiceState;
use crate::agent_conversation_activity::AgentActivityV1;
use crate::agent_conversation_api::{AgentConversationApi, AgentConversationRuntimeRegistry};
use crate::agent_recovery::passing_fault::{self, FaultCallV1};
use crate::backend_log;
use crate::backend_log::event::{AlertUnsent, phone_alert_not_sent};
use crate::host_pass::{Between, HostAbsences, HostReader, HostReading, Nudges};

pub(super) type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The watch's reader of the Host pass.
pub(crate) struct AlertWatch {
    /// Tests may turn off the watch to exercise the hub without it.
    on: bool,
    now_ms: Clock,
    /// Whether it runs in this pass: its task is told the pass.
    runs: bool,
    /// The task has not ended the last pass it was told.
    behind: Arc<AtomicBool>,
    told: mpsc::UnboundedSender<Told>,
    /// Writes each reading into the hub's rows, here in the pass.
    rows: RowsWriter,
}

/// What the reader tells the watch's task, in the pass's order.
enum Told {
    /// A pass starts, with the hub it raises through while the watch runs.
    Begin(Option<Alerting>),
    /// The pass listed `agent`, bound to the session `key`.
    Listed {
        key: String,
        agent: AgentIdV1,
    },
    /// The pass listed `agent` and could not read its binding.
    Unread(AgentIdV1),
    Read(Box<Shown>),
    End {
        complete: bool,
    },
    /// Answered once all that was told before is dealt with.
    #[cfg(test)]
    Settled(tokio::sync::oneshot::Sender<()>),
}

/// Where an agent runs.
enum On {
    Terminal,
    Chat(Conversation),
}

/// What one reading shows of an agent.
struct Shown {
    /// The agent's phone key: the Hmux session its current binding names, or
    /// its agent id on chat.
    key: String,
    agent_id: AgentIdV1,
    on: On,
    reading: Reading,
    failure: Option<crate::hmux_session_inspection::AgentRuntimeState>,
    /// The pending request the phone can answer now.
    answer: Option<Approval>,
}

impl Shown {
    /// The feed already names the pending request and its conversation.
    fn chat(activity: &AgentActivityV1) -> Self {
        let (reading, conversation) = chat_watch::reading(activity);
        Self {
            key: activity.agent_id.as_str().to_owned(),
            agent_id: activity.agent_id.clone(),
            on: On::Chat(conversation),
            reading,
            failure: None,
            answer: activity
                .attention_id
                .as_ref()
                .filter(|_| activity.attention == "approval_required")
                .and_then(|id| {
                    Some(Approval::Chat(PushChatApproval {
                        interaction_session_id: activity
                            .interaction_session_id
                            .as_str()
                            .to_owned()
                            .try_into()
                            .ok()?,
                        request_id: id.clone().try_into().ok()?,
                    }))
                }),
        }
    }

    /// The name of `episode`, as the desktop gives it too.
    fn event_id(&self, episode: &Episode) -> String {
        let agent = format!("hmux:{}", self.key);
        episode.event_id(&agent, &self.reading.terminal_epoch)
    }

    fn runtime(&self) -> Runtime {
        match self.on {
            On::Terminal => Runtime::Terminal,
            On::Chat(_) => Runtime::Chat,
        }
    }

    fn of(host: &HostReading) -> Option<Self> {
        let reading = Reading::deserialize(&host.reported).ok()?;
        let epoch = || PushId::try_from(reading.terminal_epoch.clone()).ok();
        let answer = watched_rows::pending(&reading, &host.reported)
            .filter(|(_, request)| !request.offered_choices().is_empty())
            .and_then(|(attention_id, _)| {
                Some(PushApproval {
                    attention_id: PushId::try_from(attention_id.to_owned()).ok()?,
                    terminal_epoch: epoch()?,
                })
            });
        Some(Self {
            key: host.authority.binding.session_id.clone(),
            agent_id: host.agent_id.clone(),
            on: On::Terminal,
            failure: (reading.attention == AgentRuntimeAttention::Error
                || host.runtime.terminal_dialog().is_some())
            .then(|| host.runtime.clone()),
            reading,
            answer: answer.map(Approval::Terminal),
        })
    }
}

/// What a phone is told of `episode`, or nothing: a finished turn alerts
/// nothing by itself (#3124). One that answers what the person typed raises
/// a notice instead (`answer_alerts.rs`).
fn occasion(episode: &Episode, shown: &Shown) -> Option<Occasion> {
    match episode.kind {
        EpisodeKind::Approval => Some(Occasion::Approval {
            answer: shown.answer.clone(),
        }),
        EpisodeKind::Failure => Some(Occasion::Failure),
        EpisodeKind::Question => Some(Occasion::Question),
        EpisodeKind::SignIn => Some(Occasion::SignIn),
        EpisodeKind::TurnFinished => None,
    }
}

impl Alerting {
    /// Whether a paired phone takes alerts this computer can send: the push
    /// service took it. A phone's subscription is kept without that, and the
    /// service is asked again about it here, at the pass's pace.
    fn reaches_a_phone(&self, clock: &Clock) -> bool {
        if !self.push.configured() {
            return false;
        }
        let Ok(phones) = self.registry.load() else {
            return false;
        };
        self.registrations
            .ask(&self.registry, &self.push, &phones, clock);
        phones.iter().any(|phone| phone.alerted().is_some())
    }

    /// As [`Self::reaches_a_phone`], without asking the push service again.
    fn reached_a_phone(&self) -> bool {
        self.push.configured()
            && self
                .registry
                .load()
                .is_ok_and(|phones| phones.iter().any(|phone| phone.alerted().is_some()))
    }
}

impl AlertWatch {
    /// The watch of this backend's hub.
    pub(crate) fn new(state: &Arc<ServiceState>) -> Self {
        Self::start(state, Arc::downgrade(state), Arc::new(now_ms))
    }

    fn start(state: &ServiceState, backend: std::sync::Weak<ServiceState>, now_ms: Clock) -> Self {
        let (told, heard) = mpsc::unbounded_channel();
        let behind = Arc::new(AtomicBool::new(false));
        let mut watch = Watch::new(state, Arc::clone(&now_ms), Arc::clone(&behind));
        watch.backend = backend;
        tokio::spawn(watch.run(heard));
        Self {
            on: true,
            now_ms,
            runs: false,
            behind,
            told,
            rows: RowsWriter::new(Writer::Alerts),
        }
    }

    /// Once all that was told so far is dealt with.
    #[cfg(test)]
    async fn settled(&self) {
        let (settled, done) = tokio::sync::oneshot::channel();
        let _ = self.told.send(Told::Settled(settled));
        let _ = done.await;
    }
}

impl HostReader for AlertWatch {
    /// It runs while the hub hosts a home of its own that a paired phone
    /// takes alerts from, and then reads every open terminal agent. While
    /// its task is still on the last pass, the task sits this one out, and
    /// the pass is read for the hub's rows alone: an approval a phone may
    /// answer from an alert it already has stays served.
    fn widens(&mut self, state: &ServiceState) -> bool {
        if self.on && self.behind.load(Ordering::Acquire) {
            self.runs = false;
            let alerting = state.phone_hub.alerting().filter(Alerting::reached_a_phone);
            self.rows
                .begin(alerting.as_ref().map(|alerting| &alerting.rows));
            return self.rows.writes();
        }
        let alerting = state
            .phone_hub
            .alerting()
            .filter(|alerting| self.on && alerting.reaches_a_phone(&self.now_ms));
        self.rows
            .begin(alerting.as_ref().map(|alerting| &alerting.rows));
        self.runs = self.on && (alerting.is_some() || state.phone_hub.notices.subscribers() > 0);
        self.behind.store(self.runs, Ordering::Release);
        let _ = self.told.send(Told::Begin(alerting));
        self.runs
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        let Some(authority) = authority.filter(|_| self.runs || self.rows.writes()) else {
            return false;
        };
        self.rows.listed(&authority.binding.session_id);
        if self.runs {
            let _ = self.told.send(Told::Listed {
                key: authority.binding.session_id.clone(),
                agent: agent.agent_id.clone(),
            });
        }
        true
    }

    fn unread(&mut self, _: &ServiceState, agent: &NativeTerminalAgentV1) {
        self.rows.unread();
        if self.runs {
            let _ = self.told.send(Told::Unread(agent.agent_id.clone()));
        }
    }

    /// The reading is in the hub's rows before the task hears of it: a phone
    /// reads what an approval asks as its alert arrives.
    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        self.rows.read(reading);
        if let Some(shown) = Shown::of(reading).filter(|_| self.runs) {
            let _ = self.told.send(Told::Read(Box::new(shown)));
        }
    }

    fn finish(&mut self, complete: bool) {
        self.rows.finish(complete);
        if self.runs {
            let _ = self.told.send(Told::End { complete });
        }
    }

    /// Between two passes it reads while it ran in the last one and its
    /// task has dealt with what it was told: the working agents only while
    /// no screen is attached, and what it is nudged to read.
    fn reads_between(&mut self, state: &ServiceState, between: Between) -> bool {
        if self.behind.load(Ordering::Acquire) {
            return false;
        }
        // A listed pass while behind wrote only the rows. The task has
        // caught up now and can take the phone's waiting read again.
        self.runs |= self.on && self.rows.writes();
        if !self.runs {
            return false;
        }
        if between == Between::Quick
            && state
                .phone_hub
                .alerting()
                .is_none_or(|alerting| alerting.screen.attached())
        {
            return false;
        }
        self.behind.store(true, Ordering::Release);
        true
    }

    /// On every reading it understands while it runs: its task looks at
    /// each, and tells whoever awaits that look (`AlertOwner::looked`).
    fn acts_on(&self, reading: &HostReading) -> bool {
        self.runs && Shown::of(reading).is_some()
    }

    fn defers_nudges(&self) -> bool {
        self.on && self.behind.load(Ordering::Acquire)
    }

    fn answers_here(&self) -> bool {
        self.runs
    }

    fn reads_working(&self) -> bool {
        self.runs
    }
}

/// The watch's task.
struct Watch {
    backend: std::sync::Weak<ServiceState>,
    home: std::path::PathBuf,
    credential_profiles: Arc<
        crate::provider_credential_profile::ProviderCredentialProfileRegistry<SqliteDomainStore>,
    >,
    limits: limit_notices::LimitNotices,
    answers: answer_alerts::AnswerAlerts,
    store: Arc<SqliteDomainStore>,
    /// Announces each change to a conversation.
    conversations: Arc<AgentConversationApi<SqliteDomainStore>>,
    /// What runtime recovery keeps of each conversation's own login.
    runtimes: Arc<AgentConversationRuntimeRegistry>,
    /// The feed of the chat agents, while the watch runs.
    chats: Option<ChatFeed>,
    opening_chats: bool,
    /// The chat agents whose alert did not get out yet.
    untold: Untold,
    /// The agents whose Host is gone.
    host_absences: Arc<HostAbsences>,
    /// Until when the request of each agent, by its phone key, is its lead's
    /// to answer, in Unix milliseconds.
    with_leads: BTreeMap<String, u64>,
    now_ms: Clock,
    /// The hub this pass raises through, while the watch runs.
    alerting: Option<Alerting>,
    /// What this pass went through so far.
    pass: WatchPass,
    /// Cleared as each pass ends here.
    behind: Arc<AtomicBool>,
    /// The pass's, woken once this caught up, for a nudge that waits.
    nudges: Nudges,
}

impl Watch {
    fn new(state: &ServiceState, now_ms: Clock, behind: Arc<AtomicBool>) -> Self {
        Self {
            backend: Default::default(),
            home: state.home.clone(),
            credential_profiles: Arc::clone(&state.credential_profiles),
            limits: Default::default(),
            answers: Default::default(),
            store: Arc::clone(&state.store),
            conversations: Arc::clone(&state.agent_conversations),
            runtimes: Arc::clone(&state.agent_conversation_runtimes),
            chats: None,
            opening_chats: false,
            untold: Untold::new(),
            host_absences: Arc::clone(&state.host_absences),
            with_leads: BTreeMap::new(),
            now_ms,
            alerting: None,
            pass: WatchPass::default(),
            behind,
            nudges: state.phone_hub.nudges(),
        }
    }

    async fn run(mut self, mut told: mpsc::UnboundedReceiver<Told>) {
        loop {
            let told = tokio::select! {
                told = told.recv() => told,
                news = next_of(self.chats.as_ref()) => {
                    self.chat_news(news).await;
                    continue;
                }
                () = self.a_lead_ran_out_of_time() => {
                    self.look_after_leads().await;
                    continue;
                }
            };
            let Some(told) = told else {
                break;
            };
            match told {
                Told::Begin(alerting) => self.begin(alerting),
                Told::Listed { key, agent } => {
                    self.pass.bound.insert(key);
                    self.pass.agents.insert(agent);
                }
                Told::Unread(agent) => {
                    self.pass.agents.insert(agent);
                    self.pass.binding_unread = true;
                }
                Told::Read(shown) => {
                    self.look(&shown).await;
                }
                Told::End { complete } => {
                    self.end(complete).await;
                    self.tell_chats_again().await;
                    if complete && let Some(state) = self.backend.upgrade() {
                        self.include_opening_chats().await;
                        self.limits.announce(&state, (self.now_ms)() as i64).await;
                    }
                    self.behind.store(false, Ordering::Release);
                    self.nudges.wake();
                }
                #[cfg(test)]
                Told::Settled(settled) => {
                    let _ = settled.send(());
                }
            }
        }
        // The pass stopped: the screen's alerts go out again.
        self.begin(None);
    }

    /// A pass begins. The owner hears when the watch starts or stops reading
    /// for it.
    fn begin(&mut self, alerting: Option<Alerting>) {
        self.limits.begin();
        let before = self.alerting.take();
        let desktop = self
            .backend
            .upgrade()
            .is_some_and(|state| state.phone_hub.notices.subscribers() > 0);
        let same = (desktop && before.is_none() && alerting.is_none())
            || before
                .as_ref()
                .zip(alerting.as_ref())
                .is_some_and(|(before, now)| Arc::ptr_eq(&before.owner, &now.owner));
        if !same {
            if let Some(before) = before {
                before.owner.watch_stops();
            }
            if let Some(now) = &alerting {
                now.owner.watch_starts();
            }
            self.chats = None;
            self.untold.clear();
            self.with_leads.clear();
        }
        // One that failed starts over, with a list of every agent. It writes
        // the hub's chat rows too, so they need no feed of their own.
        if (desktop || alerting.is_some()) && self.chats.as_ref().is_none_or(ChatFeed::ended) {
            let changes = self.conversations.state_notifications();
            self.opening_chats = true;
            self.chats = Some(ChatFeed::open(
                Arc::clone(&self.store),
                Arc::clone(&self.runtimes),
                changes,
                alerting
                    .as_ref()
                    .map(|now| (Arc::clone(&now.rows), Writer::Alerts)),
            ));
        }
        self.alerting = alerting;
        self.pass = WatchPass::default();
    }

    /// A pass ended, or a read between two passes, which is never complete:
    /// it drops nothing and ends no first look (`AlertOwner::end_pass`).
    async fn end(&mut self, complete: bool) {
        let pass = std::mem::take(&mut self.pass);
        let Some(alerting) = &self.alerting else {
            return;
        };
        alerting.owner.end_pass(complete, pass).await;
    }

    /// The Hosts may finish before the first chat snapshot. Give it a pass
    /// to join the count, but never let an unavailable feed block the Hosts.
    async fn include_opening_chats(&mut self) {
        use tokio::time::{Duration, Instant, timeout_at};
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.opening_chats {
            let Ok(news) = timeout_at(deadline, next_of(self.chats.as_ref())).await else {
                self.opening_chats = false;
                break;
            };
            self.chat_news(news).await;
        }
    }

    /// What the feed of the chat agents has to say.
    async fn chat_news(&mut self, news: ChatNews) {
        match news {
            ChatNews::Shows(activity) => self.look_at_chat(*activity).await,
            ChatNews::Left(agent) => {
                self.limits.forget(&agent);
                self.answers.forget(&agent);
                self.untold.remove(&agent);
                if let Some(alerting) = &self.alerting {
                    alerting.owner.chat_left(&agent);
                    alerting.wakes.observe_chat_left(agent.as_str());
                }
            }
            ChatNews::Listed(listed) => {
                self.opening_chats = false;
                if listed.complete {
                    self.untold.retain(|agent, _| listed.agents.contains(agent));
                }
                if let Some(alerting) = &self.alerting {
                    alerting.owner.end_chats(listed).await;
                }
            }
        }
    }

    /// Look at a chat agent, and again after each read of the Hosts, however
    /// that went, until what it was due to tell is dealt with: the feed says a
    /// state only once. The owner holds each try back until it is due.
    async fn look_at_chat(&mut self, activity: AgentActivityV1) {
        if self.look(&Shown::chat(&activity)).await && !self.limits.pending(&activity.agent_id) {
            self.untold.remove(&activity.agent_id);
        } else {
            self.untold.insert(activity.agent_id.clone(), activity);
        }
    }

    async fn tell_chats_again(&mut self) {
        for activity in std::mem::take(&mut self.untold).into_values() {
            self.look_at_chat(activity).await;
        }
    }

    /// Once the first of the leads' minutes ended.
    async fn a_lead_ran_out_of_time(&self) {
        let Some(until) = self.with_leads.values().min() else {
            return std::future::pending().await;
        };
        let left = until.saturating_sub((self.now_ms)());
        tokio::time::sleep(std::time::Duration::from_millis(left)).await;
    }

    /// Look again at each agent whose lead's minute ended, not only at the
    /// next pass: a terminal's Host is read now, and a chat agent's newest
    /// state is here.
    async fn look_after_leads(&mut self) {
        let now = (self.now_ms)();
        let mut chats = false;
        self.with_leads.retain(|key, until| {
            if *until > now {
                return true;
            }
            if self.untold.keys().any(|agent| agent.as_str() == key) {
                chats = true;
            } else {
                self.nudges.nudge(key);
            }
            false
        });
        if chats {
            self.tell_chats_again().await;
        }
    }

    /// Tell the person what `shown` is due to tell, once. What was heard is
    /// kept only once the owner dealt with it, so what did not reach the
    /// phones is raised again on the next pass. Whether it was dealt with.
    async fn look(&mut self, shown: &Shown) -> bool {
        use limit_notices::LimitObserved as L;
        let limit = if let Some(state) = self.backend.upgrade() {
            self.answers.observe(&state, shown, &self.now_ms);
            let Some(limit) = self
                .limits
                .observe(&state, shown, (self.now_ms)() as i64)
                .await
            else {
                // The chat feed publishes an unchanged error only once.
                return false;
            };
            limit
        } else {
            L::None
        };
        self.with_leads.remove(&shown.key);
        let Some(alerting) = self.alerting.clone() else {
            return true;
        };
        let (is_chat, interaction_session_id) = match &shown.on {
            On::Terminal => (false, None),
            On::Chat(chat) => (true, Some(chat.interaction_session_id.as_str())),
        };
        alerting.wakes.observe_agent(&AgentObservation {
            key: &shown.key,
            is_chat,
            interaction_session_id,
            lifecycle: shown.reading.lifecycle,
            activity: shown.reading.activity,
            attention: shown.reading.attention,
            signed_out: shown.reading.startup_gate
                == Some(hmux_session_protocol::AgentStartupGate::Login),
            background_work: shown.reading.background_work,
            terminal_epoch: &shown.reading.terminal_epoch,
            attention_id: shown.reading.attention_id.as_deref(),
            at_limit: limit != L::None
                || shown
                    .reading
                    .turn_failure
                    .is_some_and(hmux_session_protocol::AgentTurnFailure::is_provider_limit),
        });
        let runtime = shown.runtime();
        let owner = &alerting.owner;
        // A conversation is heard of once its agent runs. Before that it may
        // still gain history, and its timeline is no known one yet.
        if runtime == Runtime::Chat && shown.reading.lifecycle != AgentRuntimeLifecycle::Running {
            owner.chat_rests(&shown.agent_id);
            owner.looked(&shown.key);
            return true;
        }
        let known = owner.heard(runtime, &shown.key);
        let first = owner.first_look(runtime, &shown.agent_id);
        let (mut due, mut heard) = compare(&shown.reading, known.as_ref(), first);
        // With "Messages from agents" off, keep old alerts once not moving (#4724).
        let phone_notice = owner.rules().agent_messages;
        let suppress = limit == L::Moving || (limit == L::Stopped && phone_notice);
        let call = match limit {
            L::Moving | L::Stopped if phone_notice => FaultCallV1::Never,
            L::Moving => FaultCallV1::NotYet,
            L::Stopped => FaultCallV1::Now,
            L::None => match due.as_ref().map(|episode| episode.kind) {
                Some(EpisodeKind::SignIn) if self.recovery_takes(shown).await => {
                    FaultCallV1::NotYet
                }
                Some(EpisodeKind::Failure) => self.episode_calls(shown, false).await,
                Some(EpisodeKind::Question) => self.episode_calls(shown, true).await,
                _ => FaultCallV1::Now,
            },
        };
        if call == FaultCallV1::Never {
            due = None;
        }
        if call == FaultCallV1::NotYet {
            // Not a wait yet: the reading tells what else it shows.
            let mut reading = shown.reading.clone();
            reading.attention = AgentRuntimeAttention::None;
            reading.attention_id = None;
            (due, heard) = compare(&reading, known.as_ref(), first);
        }
        // A first look takes what it finds as told before. What somebody
        // raised and no phone got yet was not: the screen does while the push
        // service has not taken the phone, and the watch starts after that.
        if due.is_none() && first != FirstLook::Record {
            let (shows, _) = attention::due(&shown.reading, known.as_ref());
            due = shows.filter(|episode| owner.is_pending(&shown.event_id(episode)));
        }
        // A finished turn alerts nothing by itself (#3124): an agent that has
        // something for the person writes to them, and that alerts. It is
        // heard all the same, so it is never told later.
        let mut due = due
            .filter(|_| !suppress)
            .and_then(|episode| Some((occasion(&episode, shown)?, episode)));
        if let (Some((_, episode)), On::Chat(conversation)) = (&due, &shown.on) {
            let now = (self.now_ms)();
            let past = conversation
                .already_past(&self.store, &shown.reading, episode, known.as_ref(), now)
                .await;
            if past {
                due = None;
            }
        }
        let Some((occasion, episode)) = due else {
            owner.hear(runtime, &shown.key, &shown.agent_id, heard);
            owner.looked(&shown.key);
            return true;
        };
        let event_id = shown.event_id(&episode);
        let unsendable = event_id.len() > MAX_EVENT_ID_BYTES;
        if unsendable {
            backend_log::record(phone_alert_not_sent(AlertUnsent::NameTooLong));
        }
        // The screen told it first.
        if unsendable || owner.was_sent(&event_id) {
            owner.hear(runtime, &shown.key, &shown.agent_id, heard);
            owner.looked(&shown.key);
            return true;
        }
        // Not heard, so it is due again at each look until then.
        if let Some(until) = lead_answers_until(
            &self.store,
            &self.host_absences,
            &alerting.rows,
            Asking {
                key: &shown.key,
                agent_id: &shown.agent_id,
                reading: &shown.reading,
            },
            (self.now_ms)(),
        )
        .await
            && until > (self.now_ms)()
        {
            self.with_leads.insert(shown.key.clone(), until);
            owner.looked(&shown.key);
            return false;
        }
        let facts = AgentFacts {
            muted: alerting.muted(&shown.key, shown.agent_id.as_str()),
        };
        let provider = self
            .store
            .agent(&shown.agent_id)
            .await
            .ok()
            .flatten()
            .map(|agent| agent.provider_id.as_str().to_owned());
        let alert = Alert {
            event_id: event_id.clone(),
            about: PushId::try_from(shown.key.clone())
                .ok()
                .map(|key| Subject { key, provider }),
            occasion,
        };
        let raised = owner
            .raise(
                Arc::clone(&alerting.registry),
                Arc::clone(&alerting.push),
                alert,
                Producer::Watch,
                facts,
                &[],
            )
            .await;
        let dealt_with = match raised {
            Raised::Sent { .. } | Raised::Held(_) | Raised::NoPhone => true,
            // Sent before, or being sent now by another producer, whose send
            // may still fail: heard once the record holds it.
            Raised::AlreadySent => owner.was_sent(&event_id),
            Raised::Failed(_) | Raised::NotHosted => false,
        };
        if dealt_with {
            owner.hear(runtime, &shown.key, &shown.agent_id, heard);
        }
        if matches!(raised, Raised::Held(_)) {
            owner.keep_heard().await;
        }
        owner.looked(&shown.key);
        dealt_with
    }

    async fn episode_calls(&self, shown: &Shown, dialog: bool) -> FaultCallV1 {
        let attention_id = if dialog {
            shown.failure.as_ref().and_then(|r| r.terminal_dialog())
        } else {
            shown.reading.attention_id.as_deref().filter(|_| {
                shown.failure.as_ref().is_some_and(|r| {
                    r.settled_reason().map(|(r, _)| r)
                        == Some(dure_app::AgentTurnFailureReasonV1::ProviderError)
                })
            })
        };
        let (Some(att), Some(alerting), Some(state)) =
            (attention_id, &self.alerting, self.backend.upgrade())
        else {
            return FaultCallV1::Now;
        };
        if dialog && !state.phone_hub.notices.on() {
            return FaultCallV1::Now;
        }
        let rows = &alerting.rows;
        let now_ms = rows.now_ms();
        let (ep, age, now) = (
            &shown.reading.terminal_epoch,
            rows.wait_age(&shown.key, &shown.reading, now_ms),
            i64::try_from(now_ms).unwrap_or(i64::MAX),
        );
        if dialog {
            passing_fault::dialog_calls_person(&state, &shown.agent_id, ep, att, age, now).await
        } else {
            passing_fault::calls_person(&state, &shown.agent_id, ep, att, age, now).await
        }
        .unwrap_or(FaultCallV1::Now)
    }

    /// Whether account recovery takes this sign-in, so it is no wait yet:
    /// it is moving it, or lists it and has not taken it, for
    /// [`row_state::SIGN_OUT_RECOVERY_GRACE_MS`] from the readers' first
    /// sight of it, kept with the hub's rows. A row reads it by the same
    /// rule (`row_state::recovery_moves`) and the same first sight: it says
    /// recovery is moving the agent until that grace ends, and the alert goes
    /// at the watch's first look after. The one recovery stopped on waits
    /// for a person. When recovery cannot be read, it is a wait.
    async fn recovery_takes(&self, shown: &Shown) -> bool {
        let Some(alerting) = &self.alerting else {
            return false;
        };
        let now = (self.now_ms)();
        let now_i64 = i64::try_from(now).unwrap_or(i64::MAX);
        let identities = match self.backend.upgrade() {
            Some(state) => {
                crate::agent_recovery::observe_grouped_provider_identities(&state, now_i64).await
            }
            None => std::collections::HashMap::new(),
        };
        let switch = crate::project_accounts::signed_out_switches_on(
            &self.home,
            &self.store,
            &self.credential_profiles,
            now_i64,
            &identities,
        )
        .await
        .ok()
        .and_then(|switches| {
            switches
                .into_iter()
                .find(|switch| switch.agent_id == shown.agent_id)
        });
        let Some(switch) = switch else {
            return false;
        };
        let rows = &alerting.rows;
        let age = rows.wait_age(&shown.key, &shown.reading, rows.now_ms());
        row_state::recovery_moves(
            &shown.reading,
            Some((&super::recovery::sign_out_move(switch), age)),
        )
    }
}

/// The next news of the chat agents, if their feed is open.
async fn next_of(chats: Option<&ChatFeed>) -> ChatNews {
    match chats {
        Some(chats) => chats.next().await,
        None => std::future::pending().await,
    }
}

/// What `reading` is due to tell after what was heard of the agent, and what
/// is heard once it was told, as the watch first looks at it.
fn compare(reading: &Reading, known: Option<&Heard>, first: FirstLook) -> (Option<Episode>, Heard) {
    match first {
        FirstLook::Record => attention::due(reading, known),
        FirstLook::Seed => (None, attention::due(reading, known).1),
        FirstLook::WaitsOnly => {
            let mut taken = known
                .filter(|heard| heard.epoch == reading.terminal_epoch)
                .cloned()
                .unwrap_or_else(|| Heard {
                    epoch: reading.terminal_epoch.clone(),
                    ..Heard::default()
                });
            taken.turns = taken.turns.max(reading.turn_completed_count);
            attention::due(reading, Some(&taken))
        }
    }
}

/// Whether the person muted the agent, by its seat in the sidebar
/// (`Alerting::muted` reads the other ways too).
pub(super) fn muted(layout: &SidebarLayout, key: &str, agent_id: &str) -> bool {
    seats::seat_of(layout, key, agent_id)
        .and_then(|seat| seat.presentation.as_ref()?.notifications_muted)
        .unwrap_or(false)
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
