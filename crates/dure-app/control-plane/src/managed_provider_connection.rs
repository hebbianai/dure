use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionBindingV1, AgentInterruptTurnRequestV1,
    AgentStartTurnIntentV1, AgentTurnIdV1,
};
use tokio::time::{Duration, Instant};

use crate::agent_conversation::AgentProviderCommands;
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::provider_turn_settings::ProviderTurnSettings;

/// What a connection reports its provider doing ([`ManagedProviderConnection::activity`]).
pub(crate) type ActivityFuture<'a> =
    Pin<Box<dyn Future<Output = Option<AgentActivityEvidence>> + Send + 'a>>;

/// Provider-owned liveness and admission on one exact managed generation.
/// Process retirement remains the managed runtime's responsibility.
pub(crate) trait ManagedProviderConnection: AgentProviderCommands {
    fn is_connected(&self) -> bool;
    fn begin_idle_drain(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
    fn cancel_drain(&self);

    /// What the provider is doing now, read without draining, so an
    /// idle-only transition refuses a busy source before admission with the
    /// reason it shows (#2662). Each provider computes this in one place
    /// that its [`Self::begin_idle_drain`] refuses on too, so admission and
    /// the stop agree. `None` when the provider can't answer now: its idle
    /// drain then refuses when the stop comes.
    fn activity(&self) -> ActivityFuture<'_>;

    /// Whether the provider takes a model and effort with each turn it
    /// starts, so a pick of them reaches its next turn without a restart
    /// (#2718). A connection that can't is replaced for a pick.
    fn takes_turn_settings(&self) -> bool {
        false
    }

    /// Starts every later turn with `settings`' model and effort. `false`
    /// when the connection can't ([`Self::takes_turn_settings`]).
    fn take_turn_settings(&self, _settings: &ProviderTurnSettings) -> bool {
        false
    }

    /// The provider process of this attached connection has just started,
    /// where an attach may also find one that runs since an earlier backend.
    /// What a provider decides as it starts can be asked for from here on;
    /// the launch doesn't wait for it.
    fn provider_started(self: Arc<Self>) {}

    /// Lets go of the provider as a backend that goes away, leaving it
    /// running for the next backend, and resolves once what reached this
    /// backend is handled (#2467). `None` for a connection that can't: it
    /// ends with the backend's process, as before.
    fn detach(&self) -> Option<Pin<Box<dyn Future<Output = ()> + Send + '_>>> {
        None
    }

    /// Whether the connection ended because this backend let go of it.
    fn detached(&self) -> bool {
        false
    }

    /// How many incoming messages reached this backend and aren't handled.
    fn unhandled(&self) -> u64 {
        0
    }
}

/// Repeat only a read whose answer is still missing. The owner of the
/// connection drops this future when it leaves. Writes never go through it.
pub(crate) async fn retry_read<T, E, F: Future<Output = Result<T, E>>>(
    mut read: impl FnMut() -> F,
    unanswered: impl Fn(&E) -> bool,
) -> Result<T, E> {
    let mut pause = Duration::from_secs(1);
    loop {
        match read().await {
            Err(error) if unanswered(&error) => {
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(30));
            }
            answer => return answer,
        }
    }
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn json_rpc_read_backoff_grows_to_thirty_seconds_and_stops_on_an_answer() {
    let began = Instant::now();
    let mut attempts = Vec::new();
    let answer = retry_read(
        || {
            attempts.push(began.elapsed().as_secs());
            std::future::ready(if attempts.len() == 8 { Ok(42) } else { Err(()) })
        },
        |_| true,
    )
    .await;
    assert_eq!(answer, Ok(42));
    assert_eq!(attempts, [0, 1, 3, 7, 15, 31, 61, 91]);
}

/// A timed-out prompt hands its ID to this connection's event handler.
/// The handler owns the lookup, so it cannot outlive the connection or
/// hold up the caller of Start.
#[derive(Default)]
pub(crate) struct StartChecks {
    sender: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<AgentClientMessageIdV1>>,
    waiting: std::sync::Mutex<Option<(AgentTurnIdV1, AgentClientMessageIdV1)>>,
}

impl StartChecks {
    /// Pi and OpenCode can only abort the current session. Until the
    /// prompt is confirmed, there may be nothing there to abort.
    pub(crate) async fn track<T>(
        &self,
        intent: &AgentStartTurnIntentV1,
        send: impl Future<Output = Result<T, crate::agent_conversation::AgentProviderCommandErrorV1>>,
    ) -> Result<T, crate::agent_conversation::AgentProviderCommandErrorV1> {
        *self.waiting.lock().unwrap() =
            Some((intent.turn_id.clone(), intent.client_message_id.clone()));
        let answer = send.await;
        if answer
            .as_ref()
            .is_err_and(|error| error.code == "request_timeout")
        {
            self.check(&intent.client_message_id);
        } else {
            self.resolved(&intent.client_message_id);
        }
        answer
    }

    pub(crate) fn waiting_for(&self, request: &AgentInterruptTurnRequestV1) -> bool {
        self.waiting
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(turn, message)| {
                turn == &request.turn_id && message == &request.client_message_id
            })
    }

    pub(crate) fn resolved(&self, message: &AgentClientMessageIdV1) {
        self.waiting
            .lock()
            .unwrap()
            .take_if(|(_, id)| id == message);
    }

    pub(crate) fn listen(
        &self,
    ) -> impl futures_util::Stream<Item = AgentClientMessageIdV1> + use<> {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        self.sender.set(sender).expect("one handler per connection");
        futures_util::stream::poll_fn(move |cx| receiver.poll_recv(cx))
    }

    pub(crate) fn check(&self, message: &AgentClientMessageIdV1) {
        if let Some(sender) = self.sender.get() {
            let _ = sender.send(message.clone());
        }
    }
}

/// How long a request to a provider usually waits for its answer.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a provider that was already running has to answer an attach that
/// serves its Chat. One that is busy with a turn can take longer than a
/// request usually waits, and a recovery that gives up on it stops it, turn
/// and all (#2512). The attach waits on rather than trying again: a Codex
/// connection has taken the messages the connection driver kept, and the next
/// one would miss them. One that says nothing for this long counts as hung. The
/// recovery is answered for up to twice as long, which leaves time to replace
/// it.
const RUNNING_PROVIDER_PATIENCE: Duration = Duration::from_secs(90);

/// Whether an attach to a running provider that began at `began` and failed
/// by now got an answer, as a refusal or a connection that closed, rather
/// than counting as hung for saying nothing ([`RUNNING_PROVIDER_PATIENCE`]).
pub(crate) fn running_provider_answered(began: Instant) -> bool {
    began.elapsed() < RUNNING_PROVIDER_PATIENCE
}

/// How long a connection's requests wait for their answers.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RequestPatience {
    /// Until when they wait, if longer than they usually do.
    until: Option<Instant>,
}

impl RequestPatience {
    /// Requests have until `until` to be answered, all of them together, and
    /// each at least its usual time.
    pub(crate) fn until(until: Instant) -> Self {
        Self { until: Some(until) }
    }

    /// How long a request made now waits for its answer.
    pub(crate) fn request_timeout(self) -> Duration {
        self.until.map_or(REQUEST_TIMEOUT, |until| {
            until
                .saturating_duration_since(Instant::now())
                .max(REQUEST_TIMEOUT)
        })
    }
}

/// What an attach confirms of the login its provider runs on.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AttachLogin<'a> {
    /// The connection serves the Chat: its provider must run on the login
    /// the binding names, whose folder is `home` (`None`: the provider's
    /// own default home). One that was `running` before this attach may be
    /// in the middle of a turn.
    Serves {
        home: Option<&'a Path>,
        running: bool,
    },
    /// The connection only stops a provider whose login a switch leaves
    /// behind because it failed (#2662). It asks nothing of that login and
    /// records no ready session for it: it reads only whether a turn runs
    /// and the history up to there, from the login's own folder `home`,
    /// which no other home stands in for.
    StopsOnly { home: &'a Path },
}

impl AttachLogin<'_> {
    /// How long the requests of an attach that starts now wait.
    pub(crate) fn patience(&self) -> RequestPatience {
        match self {
            Self::Serves { running: true, .. } => {
                RequestPatience::until(Instant::now() + RUNNING_PROVIDER_PATIENCE)
            }
            Self::Serves { running: false, .. } | Self::StopsOnly { .. } => {
                RequestPatience::default()
            }
        }
    }
}

pub(crate) struct AttachedProviderConnection {
    pub(crate) binding: AgentInteractionBindingV1,
    pub(crate) connection: Arc<dyn ManagedProviderConnection>,
    pub(crate) commands: Arc<dyn AgentProviderCommands>,
    pub(crate) handler: tokio::task::JoinHandle<()>,
}
