//! The hub's own watch over this computer's terminal agents (#1246 S3).
//!
//! It is a reader of the Host pass (`host_pass.rs`). While this backend hosts
//! a home of its own and a paired phone takes alerts, it widens the pass to
//! every open terminal agent and raises, through the alert owner, what each
//! reading is due to tell (`dure_phone_hub::attention`), under the person's
//! rules. What it heard of each agent is kept in the owner's record, not
//! here: a restart reads again and compares again. The approval each
//! reading holds is kept in memory alone, for the hub's catalog to serve
//! while no screen is attached (`dure_phone_hub::watched_approvals`).
//!
//! The pass reads without waiting and raising waits for the push service, so
//! the reader hands what it is given, in order, to a task of its own. While
//! that task is still on one pass, the watch sits the next out: what it is
//! handed never piles up behind a slow push service, and is never older than
//! a pass. So it does with each read between two passes, where a nudge waits
//! for it.
//!
//! Between two passes it reads the agents last read working every 5 s, while
//! no screen is attached, and an agent it is nudged to read at once: one the
//! screen alerted about, or one a phone wrote to through this hub (#1246 S3
//! design 6.3). With a screen attached it keeps the resting pace: the
//! screen's alerts nudge it for the agents the screen shows (question 2).
//!
//! The agents on chat have no Host to read. While the watch runs, a feed of
//! their conversations tells each change (`chat_watch.rs`), and the same task
//! looks at it the same way, under their agent ids.
//!
//! A backend lists it as `alerts.v1`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentRecoveryStore as _, DomainStore as _,
};
use dure_app_sqlite::{NativeTerminalAgentV1, SqliteDomainStore};
use dure_hub_protocol::push::{PushApproval, PushId, PushReply};
use dure_phone_hub::alerts::{
    AgentFacts, Alert, MAX_EVENT_ID_BYTES, Occasion, Producer, Raised, Subject,
};
use dure_phone_hub::attention::{self, Episode, EpisodeKind, Heard, Reading};
use dure_phone_hub::layout::{LayoutState, SidebarLayout};
use dure_phone_hub::seats;
use dure_phone_hub::watched_approvals::{self, WatchedApproval};
use hmux_session_protocol::{AgentApprovalRequest, AgentRuntimeAttention, AgentRuntimeLifecycle};
use serde::Deserialize as _;
use tokio::sync::mpsc;

use super::Alerting;
use super::alerts::{FirstLook, Runtime, WatchPass, now_ms};
use super::chat_watch::{self, ChatFeed, ChatNews, Conversation, Untold};
use crate::agent_conversation_activity::AgentActivityV1;
use crate::agent_conversation_api::AgentConversationApi;
use crate::agent_manager::{self, RowManager};
use crate::agent_spawn_parents::{self, RunParent};
use crate::hmux_session_inspection::AgentRuntimeActivity;
use crate::host_pass::{Between, HostReader, HostReading, Nudges};
use crate::{HmuxToolchainIdentity, ServiceState, query_hmux_sessions};

/// How long a sign-in that account recovery lists but has not taken waits
/// for it, from the watch's first sight: the desktop's
/// `SIGN_OUT_RECOVERY_GRACE_MS`.
const SIGN_OUT_GRACE_MS: u64 = 45_000;
/// The probe of the shell an agent was started from.
const SHELL_PROBE_BUDGET_MS: &str = "2000";

pub(super) type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The watch's reader of the Host pass.
pub(crate) struct AlertWatch {
    /// Whether the watch may run: always in a backend, off in tests of what
    /// the hub does while it does not.
    on: bool,
    now_ms: Clock,
    /// Whether it runs in this pass.
    runs: bool,
    /// The task has not ended the last pass it was told.
    behind: Arc<AtomicBool>,
    told: mpsc::UnboundedSender<Told>,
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
    /// A reading whose state the watch cannot read, of the agent bound to
    /// this session.
    Unshown(String),
    End {
        complete: bool,
    },
    /// Answered once all that was told before is dealt with.
    #[cfg(test)]
    Settled(tokio::sync::oneshot::Sender<()>),
}

/// Where an agent runs.
enum On {
    /// In a terminal of this runtime workspace.
    Terminal {
        workspace_id: String,
    },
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
    /// The request Allow once and Deny answer, when the Host holds one that
    /// can be answered now.
    answer: Option<PushApproval>,
    /// What that request asks, as the hub's catalog serves it.
    asks: Option<WatchedApproval>,
    /// Where a reply goes, while the agent is idle with nothing raised.
    reply: Option<PushReply>,
}

impl Shown {
    /// A chat agent. Its alert answers nothing and takes no reply: both name
    /// a Host. A tap opens the conversation, where the person does either.
    fn chat(activity: &AgentActivityV1) -> Self {
        let (reading, conversation) = chat_watch::reading(activity);
        Self {
            key: activity.agent_id.as_str().to_owned(),
            agent_id: activity.agent_id.clone(),
            on: On::Chat(conversation),
            reading,
            answer: None,
            asks: None,
            reply: None,
        }
    }

    /// The name of `episode`, as the desktop gives it too.
    fn event_id(&self, episode: &Episode) -> String {
        let agent = format!("hmux:{}", self.key);
        episode.event_id(&agent, &self.reading.terminal_epoch)
    }

    fn runtime(&self) -> Runtime {
        match self.on {
            On::Terminal { .. } => Runtime::Terminal,
            On::Chat(_) => Runtime::Chat,
        }
    }

    fn of(host: &HostReading) -> Option<Self> {
        let reading = Reading::deserialize(&host.reported).ok()?;
        let running = reading.lifecycle == AgentRuntimeLifecycle::Running;
        let epoch = || PushId::try_from(reading.terminal_epoch.clone()).ok();
        let (answer, asks) = host
            .reported
            .get("approval_request")
            .and_then(|request| AgentApprovalRequest::deserialize(request).ok())
            .filter(|request| {
                running
                    && reading.attention == AgentRuntimeAttention::ApprovalRequired
                    && request.is_valid()
            })
            .and_then(|request| {
                let attention_id = reading.attention_id.as_deref()?;
                let answer = PushApproval {
                    attention_id: PushId::try_from(attention_id.to_owned()).ok()?,
                    terminal_epoch: epoch()?,
                };
                let answer = (!request.offered_choices().is_empty()).then_some(answer);
                let asks = WatchedApproval {
                    workspace_id: host.authority.runtime_workspace_id.clone(),
                    terminal_epoch: host.terminal_epoch().to_owned(),
                    approval: watched_approvals::approval(attention_id, &request),
                };
                Some((answer, asks))
            })
            .unzip();
        let answer = answer.flatten();
        let idle = running
            && reading.attention == AgentRuntimeAttention::None
            && host.runtime.activity == AgentRuntimeActivity::Waiting;
        let reply = idle
            .then(epoch)
            .flatten()
            .map(|terminal_epoch| PushReply { terminal_epoch });
        Some(Self {
            key: host.authority.binding.session_id.clone(),
            agent_id: host.agent_id.clone(),
            on: On::Terminal {
                workspace_id: host.authority.runtime_workspace_id.clone(),
            },
            reading,
            answer,
            asks,
            reply,
        })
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
}

impl AlertWatch {
    /// The watch of this backend's hub.
    pub(crate) fn new(state: &ServiceState) -> Self {
        Self::start(state, true, Arc::new(now_ms))
    }

    fn start(state: &ServiceState, on: bool, now_ms: Clock) -> Self {
        let (told, heard) = mpsc::unbounded_channel();
        let behind = Arc::new(AtomicBool::new(false));
        let watch = Watch::new(state, Arc::clone(&now_ms), Arc::clone(&behind));
        tokio::spawn(watch.run(heard));
        Self {
            on,
            now_ms,
            runs: false,
            behind,
            told,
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
    /// takes alerts from, and then reads every open terminal agent. It sits
    /// the pass out while its task is still on the last one.
    fn widens(&mut self, state: &ServiceState) -> bool {
        if self.behind.load(Ordering::Acquire) {
            self.runs = false;
            return false;
        }
        let alerting = self
            .on
            .then(|| state.phone_hub.alerting())
            .flatten()
            .filter(|alerting| alerting.reaches_a_phone(&self.now_ms));
        self.runs = alerting.is_some();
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
        let Some(authority) = authority.filter(|_| self.runs) else {
            return false;
        };
        let _ = self.told.send(Told::Listed {
            key: authority.binding.session_id.clone(),
            agent: agent.agent_id.clone(),
        });
        true
    }

    fn unread(&mut self, _: &ServiceState, agent: &NativeTerminalAgentV1) {
        if self.runs {
            let _ = self.told.send(Told::Unread(agent.agent_id.clone()));
        }
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        let told = match Shown::of(reading) {
            Some(shown) => Told::Read(Box::new(shown)),
            None => Told::Unshown(reading.authority.binding.session_id.clone()),
        };
        let _ = self.told.send(told);
    }

    fn finish(&mut self, complete: bool) {
        if self.runs {
            let _ = self.told.send(Told::End { complete });
        }
    }

    /// Between two passes it reads while it ran in the last one and its
    /// task has dealt with what it was told: the working agents only while
    /// no screen is attached, and what it is nudged to read.
    fn reads_between(&mut self, state: &ServiceState, between: Between) -> bool {
        if !self.runs || self.behind.load(Ordering::Acquire) {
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

    /// On every reading it understands: its task looks at each, and tells
    /// whoever awaits that look (`AlertOwner::looked`).
    fn acts_on(&self, reading: &HostReading) -> bool {
        Shown::of(reading).is_some()
    }

    fn reads_working(&self) -> bool {
        self.runs
    }
}

/// The watch's task.
struct Watch {
    store: Arc<SqliteDomainStore>,
    /// Announces each change to a conversation.
    conversations: Arc<AgentConversationApi<SqliteDomainStore>>,
    /// The feed of the chat agents, while the watch runs.
    chats: Option<ChatFeed>,
    /// The chat agents whose alert did not get out yet.
    untold: Untold,
    hmux: HmuxToolchainIdentity,
    now_ms: Clock,
    /// The hub this pass raises through, while the watch runs.
    alerting: Option<Alerting>,
    /// What this pass went through so far.
    pass: WatchPass,
    /// For each agent at a sign-in recovery lists and has not taken: that
    /// episode, and when the watch first saw it.
    signing_out: HashMap<String, (String, u64)>,
    /// Cleared as each pass ends here.
    behind: Arc<AtomicBool>,
    /// The pass's, woken once this caught up, for a nudge that waits.
    nudges: Nudges,
}

impl Watch {
    fn new(state: &ServiceState, now_ms: Clock, behind: Arc<AtomicBool>) -> Self {
        Self {
            store: Arc::clone(&state.store),
            conversations: Arc::clone(&state.agent_conversations),
            chats: None,
            untold: Untold::new(),
            hmux: state.hmux_identity.clone(),
            now_ms,
            alerting: None,
            pass: WatchPass::default(),
            signing_out: HashMap::new(),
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
                // It shows no approval the watch can read.
                Told::Unshown(key) => {
                    if let Some(alerting) = &self.alerting {
                        alerting.approvals.read(&key, None);
                    }
                }
                Told::End { complete } => {
                    self.end(complete).await;
                    self.tell_chats_again().await;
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
        let before = self.alerting.take();
        let same = before
            .as_ref()
            .zip(alerting.as_ref())
            .is_some_and(|(before, now)| Arc::ptr_eq(&before.owner, &now.owner));
        if !same {
            if let Some(before) = before {
                before.owner.watch_stops();
                before.approvals.clear();
            }
            if let Some(now) = &alerting {
                now.owner.watch_starts();
            }
            self.chats = None;
            self.untold.clear();
        }
        // One that failed starts over, with a list of every agent.
        if alerting.is_some() && self.chats.as_ref().is_none_or(ChatFeed::ended) {
            let changes = self.conversations.notifications();
            self.chats = Some(ChatFeed::open(Arc::clone(&self.store), changes));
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
        if complete && !pass.binding_unread {
            self.signing_out.retain(|key, _| pass.bound.contains(key));
            alerting.approvals.keep_only(&pass.bound);
        }
        alerting.owner.end_pass(complete, pass).await;
    }

    /// What the feed of the chat agents has to say.
    async fn chat_news(&mut self, news: ChatNews) {
        match news {
            ChatNews::Shows(activity) => self.look_at_chat(activity).await,
            ChatNews::Left(agent) => {
                self.untold.remove(&agent);
                if let Some(alerting) = &self.alerting {
                    alerting.owner.chat_left(&agent);
                }
            }
            ChatNews::Listed(listed) => {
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
        if self.look(&Shown::chat(&activity)).await {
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

    /// Tell the person what `shown` is due to tell, once. What was heard is
    /// kept only once the owner dealt with it, so what did not reach the
    /// phones is raised again on the next pass. Whether it was dealt with.
    async fn look(&mut self, shown: &Shown) -> bool {
        let Some(alerting) = self.alerting.clone() else {
            return true;
        };
        let runtime = shown.runtime();
        if runtime == Runtime::Terminal {
            // Before the alert goes: a phone reads what it asks as it arrives.
            alerting.approvals.read(&shown.key, shown.asks.clone());
        }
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
        if due
            .as_ref()
            .is_some_and(|episode| episode.kind == EpisodeKind::SignIn)
            && self.recovery_takes(shown).await
        {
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
        if let (Some(episode), On::Chat(conversation)) = (&due, &shown.on) {
            let now = (self.now_ms)();
            let past = conversation
                .already_past(&self.store, &shown.reading, episode, known.as_ref(), now)
                .await;
            if past {
                due = None;
            }
        }
        let Some(episode) = due else {
            owner.hear(runtime, &shown.key, &shown.agent_id, heard);
            owner.looked(&shown.key);
            return true;
        };
        let event_id = shown.event_id(&episode);
        let unsendable = event_id.len() > MAX_EVENT_ID_BYTES;
        if unsendable {
            eprintln!("[phone-hub] An agent's alert has too long a name to be sent");
        }
        // The screen told it first.
        if unsendable || owner.was_sent(&event_id) {
            owner.hear(runtime, &shown.key, &shown.agent_id, heard);
            owner.looked(&shown.key);
            return true;
        }
        let occasion = match episode.kind {
            EpisodeKind::Approval => Occasion::Approval {
                answer: shown.answer.clone(),
            },
            EpisodeKind::Question => Occasion::Question,
            EpisodeKind::SignIn => Occasion::SignIn,
            EpisodeKind::TurnFinished => Occasion::TurnFinished {
                reply: shown.reply.clone(),
            },
        };
        let facts = self.facts(&alerting.layout, shown, &occasion).await;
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

    /// What the person's rules read of the agent: only what can hold
    /// `occasion` back. A fact the store cannot read now holds nothing back.
    async fn facts(&self, layout: &LayoutState, shown: &Shown, occasion: &Occasion) -> AgentFacts {
        let finished = matches!(occasion, Occasion::TurnFinished { .. });
        AgentFacts {
            muted: muted(&layout.get(), &shown.key, shown.agent_id.as_str()),
            dispatched_worker: (finished || *occasion == Occasion::Question)
                && match &shown.on {
                    On::Terminal { workspace_id } => {
                        self.store
                            .delegate_once_worker_session(&shown.key, workspace_id)
                            .await
                    }
                    On::Chat(_) => self.store.delegate_once_worker_agent(&shown.agent_id).await,
                }
                .unwrap_or(false),
            managed: finished
                && managed_by_an_agent(&self.store, &self.hmux, &shown.agent_id).await,
        }
    }

    /// Whether account recovery takes this sign-in, so it is no wait yet: it
    /// is moving it, or lists it and has not taken it, for
    /// [`SIGN_OUT_GRACE_MS`] from the watch's first sight. The one it stopped
    /// on waits for a person. When recovery cannot be read, it is a wait.
    async fn recovery_takes(&mut self, shown: &Shown) -> bool {
        let Some(attention_id) = shown.reading.attention_id.as_deref() else {
            return false;
        };
        let now = (self.now_ms)();
        let switch = self
            .store
            .agent_signed_out_switches(i64::try_from(now).unwrap_or(i64::MAX))
            .await
            .ok()
            .and_then(|switches| {
                switches.into_iter().find(|switch| {
                    switch.agent_id == shown.agent_id
                        && switch.terminal_epoch == shown.reading.terminal_epoch
                })
            });
        let Some(switch) = switch else {
            return false;
        };
        if switch.stopped_attention_id.as_deref() == Some(attention_id) {
            return false;
        }
        if switch.moving_attention_id.as_deref() == Some(attention_id) {
            return true;
        }
        let episode = format!("{}:{attention_id}", shown.reading.terminal_epoch);
        let (seen, since) = self
            .signing_out
            .entry(shown.key.clone())
            .or_insert_with(|| (episode.clone(), now));
        if *seen != episode {
            *seen = episode;
            *since = now;
        }
        now.saturating_sub(*since) < SIGN_OUT_GRACE_MS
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

/// Whether another agent manages `agent_id`, by this backend's records:
/// another Agent, or the plain shell its Run was started from while a
/// provider runs there, as the desktop reads it. A record that cannot be read
/// names no manager.
pub(crate) async fn managed_by_an_agent(
    store: &SqliteDomainStore,
    hmux: &HmuxToolchainIdentity,
    agent_id: &AgentIdV1,
) -> bool {
    match agent_manager::row_manager_of(store, agent_id).await {
        Ok(Some(RowManager::Agent(_))) => true,
        Ok(Some(RowManager::Session(_))) => provider_runs_in_its_shell(store, hmux, agent_id).await,
        Ok(None) | Err(_) => false,
    }
}

async fn provider_runs_in_its_shell(
    store: &SqliteDomainStore,
    hmux: &HmuxToolchainIdentity,
    agent_id: &AgentIdV1,
) -> bool {
    let Ok(parents) = agent_spawn_parents::run_parents(store, [agent_id.clone()]).await else {
        return false;
    };
    let Some((_, RunParent::Session { session, .. })) = parents.parents.into_iter().next() else {
        return false;
    };
    let target = serde_json::json!([{
        "sessionId": session.session_id,
        "workspaceId": session.workspace_id,
    }]);
    let Ok(receipt) = query_hmux_sessions(
        hmux,
        &[
            "session".into(),
            "probe-batch".into(),
            "--targets-json".into(),
            target.to_string(),
            "--probe-budget-ms".into(),
            SHELL_PROBE_BUDGET_MS.into(),
            "--include-runtime-state".into(),
        ],
    )
    .await
    else {
        return false;
    };
    receipt["results"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|probe| {
            probe["sessionId"] == session.session_id.as_str()
                && probe["status"] == "healthy"
                && probe["agentRuntimeState"]["lifecycle"] == "running"
        })
}

/// Whether the person muted the agent, by its seat in the sidebar.
pub(super) fn muted(layout: &SidebarLayout, key: &str, agent_id: &str) -> bool {
    seats::seat_of(layout, key, agent_id)
        .and_then(|seat| seat.presentation.as_ref()?.notifications_muted)
        .unwrap_or(false)
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
