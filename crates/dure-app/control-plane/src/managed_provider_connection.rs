use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use dure_app::AgentInteractionBindingV1;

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

pub(crate) struct AttachedProviderConnection {
    pub(crate) binding: AgentInteractionBindingV1,
    pub(crate) connection: Arc<dyn ManagedProviderConnection>,
    pub(crate) commands: Arc<dyn AgentProviderCommands>,
    pub(crate) handler: tokio::task::JoinHandle<()>,
}
