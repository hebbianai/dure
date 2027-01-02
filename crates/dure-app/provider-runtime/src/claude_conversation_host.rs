use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use dure_app::{
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1,
    AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, AgentTimelineStore,
    ProviderPermissionModeV1,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex as AsyncMutex, RwLock, broadcast};

use crate::activity::AgentActivityEvidence;
use crate::agent_conversation::AgentConversationService;
use crate::agent_conversation::registry::{
    AgentConversationApiErrorV1, AgentConversationRuntimeRegistry,
};
use crate::claude_sdk_host_client::{
    AttachedClaudeDch1Client, ClaudeDch1Client, ClaudeDch1HostIdentity,
    ClaudeDch1ProviderRetirementAuthority, ClaudeDch1ProviderRetirementPhase,
    ClaudeDch1QueryIdentity,
};
use crate::claude_sdk_host_supervisor::{
    ClaudeSdkHostSupervisor, ClaudeSdkHostSupervisorConfiguration,
};
use crate::claude_timeline_bridge::{
    ClaudeQueryMoves, ClaudeTimelineBridge, ClaudeTimelineBridgeError,
};
use crate::managed_conversation_identity::ProviderConversationObserver;

mod predecessor_hosts;
use predecessor_hosts::{PredecessorHosts, QueryProvenance};

#[derive(Clone)]
pub struct ClaudeConversationProcessBindingV1 {
    pub relay_capability: String,
    pub relay_endpoint: PathBuf,
}

impl fmt::Debug for ClaudeConversationProcessBindingV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaudeConversationProcessBindingV1")
            .field("relay_capability", &"<redacted>")
            .field("relay_endpoint", &self.relay_endpoint)
            .finish()
    }
}

#[derive(Clone)]
pub struct ClaudeConversationAttachmentV1 {
    pub binding: AgentInteractionBindingV1,
    pub cwd: PathBuf,
    pub environment: BTreeMap<String, String>,
    pub launch_settings: Map<String, Value>,
    pub permission_mode: ProviderPermissionModeV1,
    pub model: Option<AgentSpawnModelSelectionV1>,
    pub effort: Option<AgentSpawnEffortSelectionV1>,
    pub process: Option<ClaudeConversationProcessBindingV1>,
    pub relay_id: String,
    pub replacement_authority: Option<ClaudeDch1ProviderRetirementAuthority>,
    /// Told each Claude conversation the Query's timeline records.
    pub conversation_observer: Option<Arc<dyn ProviderConversationObserver>>,
}

impl ClaudeConversationAttachmentV1 {
    /// A launch still holding its relay's unclaimed capability: the relay
    /// accepts one host connection, and none took it yet.
    fn provenance(&self) -> QueryProvenance {
        if self.process.is_some() {
            QueryProvenance::Unclaimed
        } else {
            QueryProvenance::MayBeBound
        }
    }
}

impl fmt::Debug for ClaudeConversationAttachmentV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaudeConversationAttachmentV1")
            .field("binding", &self.binding)
            .field("cwd", &self.cwd)
            .field(
                "environment_keys",
                &self.environment.keys().collect::<Vec<_>>(),
            )
            .field(
                "launch_settings_keys",
                &self.launch_settings.keys().collect::<Vec<_>>(),
            )
            .field("permission_mode", &self.permission_mode)
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("process", &self.process)
            .field("relay_id", &self.relay_id)
            .field("replacement_authority", &self.replacement_authority)
            .field(
                "conversation_observer",
                &self.conversation_observer.is_some(),
            )
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeConversationAttachmentReceiptV1 {
    pub binding: AgentInteractionBindingV1,
    pub host_process_id: u32,
    pub host_identity: ClaudeDch1HostIdentity,
    pub identity: ClaudeDch1QueryIdentity,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryBindReceiptV1 {
    host_identity: ClaudeDch1HostIdentity,
    identity: ClaudeDch1QueryIdentity,
    state: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ClaudeQueryRetirementOutcomeV1 {
    Retired,
    AlreadyRetired,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ClaudeQueryRetirementRecoveryOutcomeV1 {
    Recovered,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryRetirementReceiptV1 {
    authority: ClaudeDch1ProviderRetirementAuthority,
    identity: ClaudeDch1QueryIdentity,
    outcome: ClaudeQueryRetirementOutcomeV1,
    replay_committed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryRetirementRecoveryReceiptV1 {
    authority: ClaudeDch1ProviderRetirementAuthority,
    identity: ClaudeDch1QueryIdentity,
    outcome: ClaudeQueryRetirementRecoveryOutcomeV1,
    replay_committed: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ClaudeQueryRetirementReleaseOutcomeV1 {
    Released,
    AlreadyReleased,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryRetirementReleaseReceiptV1 {
    authority: ClaudeDch1ProviderRetirementAuthority,
    outcome: ClaudeQueryRetirementReleaseOutcomeV1,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ClaudeQueryRetirementConfirmOutcomeV1 {
    Confirmed,
    AlreadyAbsent,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryRetirementConfirmReceiptV1 {
    authority: ClaudeDch1ProviderRetirementAuthority,
    outcome: ClaudeQueryRetirementConfirmOutcomeV1,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ClaudeQueryReplacementCommitOutcomeV1 {
    TargetBound,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryReplacementCommitReceiptV1 {
    authority: ClaudeDch1ProviderRetirementAuthority,
    outcome: ClaudeQueryReplacementCommitOutcomeV1,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ClaudeQueryRetirementRetargetOutcomeV1 {
    Retargeted,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaudeQueryRetirementRetargetReceiptV1 {
    authority: ClaudeDch1ProviderRetirementAuthority,
    outcome: ClaudeQueryRetirementRetargetOutcomeV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeConversationHostErrorV1 {
    attach_effect: ClaudeConversationAttachEffectV1,
    kind: ClaudeConversationHostFailureKindV1,
    reason: String,
    /// Free-form evidence behind `reason` (the host's stderr tail, say).
    /// Recorded alongside the reason so a persisted failure says why, not just
    /// which code. Never machine-matched.
    detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClaudeConversationHostFailureKindV1 {
    Other,
    SourceBusy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaudeConversationAttachEffectV1 {
    NoQuery,
    QueryRetired(Box<ClaudeDch1ProviderRetirementAuthority>),
    Unknown,
}

/// The attach failures whose cause someone must fix first. A launch journal
/// records them by these reasons.
pub(crate) const NO_ROOM_REASON: &str = "bind_remote_runtime_provision_no_room";
pub(crate) const PROGRAM_CHANGED_REASON: &str = "bind_remote_runtime_executable_digest_mismatch";

impl ClaudeConversationHostErrorV1 {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            attach_effect: ClaudeConversationAttachEffectV1::NoQuery,
            kind: ClaudeConversationHostFailureKindV1::Other,
            reason: reason.into(),
            detail: None,
        }
    }

    fn source_busy(reason: impl Into<String>) -> Self {
        Self {
            attach_effect: ClaudeConversationAttachEffectV1::NoQuery,
            kind: ClaudeConversationHostFailureKindV1::SourceBusy,
            reason: reason.into(),
            detail: None,
        }
    }

    fn attach_unknown(reason: impl Into<String>) -> Self {
        Self {
            attach_effect: ClaudeConversationAttachEffectV1::Unknown,
            kind: ClaudeConversationHostFailureKindV1::Other,
            reason: reason.into(),
            detail: None,
        }
    }

    fn attach_retired(
        reason: impl Into<String>,
        authority: ClaudeDch1ProviderRetirementAuthority,
    ) -> Self {
        Self {
            attach_effect: ClaudeConversationAttachEffectV1::QueryRetired(Box::new(authority)),
            kind: ClaudeConversationHostFailureKindV1::Other,
            reason: reason.into(),
            detail: None,
        }
    }

    /// Attaches the evidence behind an already-classified failure.
    fn with_detail(mut self, detail: Option<impl Into<String>>) -> Self {
        self.detail = detail.map(Into::into);
        self
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    pub fn attach_effect(&self) -> &ClaudeConversationAttachEffectV1 {
        &self.attach_effect
    }

    /// The host has no room for Claude's chat runtime; `detail` has the numbers.
    pub fn is_without_room(&self) -> bool {
        self.reason == NO_ROOM_REASON
    }

    /// Claude's installed program is not the one Dure installed; `detail` says what to do.
    pub fn is_program_changed(&self) -> bool {
        self.reason == PROGRAM_CHANGED_REASON
    }

    pub fn is_source_busy(&self) -> bool {
        self.kind == ClaudeConversationHostFailureKindV1::SourceBusy
    }
}

impl fmt::Display for ClaudeConversationHostErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "dure_claude_conversation_host_{}", self.reason)
    }
}

impl std::error::Error for ClaudeConversationHostErrorV1 {}

struct ConversationRoute<S>
where
    S: AgentTimelineStore + 'static,
{
    /// The host that runs this route's Query.
    host: ConnectedClaudeSdkHost,
    bridge: Arc<ClaudeTimelineBridge<S, ClaudeDch1Client>>,
    interaction_session_id: AgentInteractionSessionIdV1,
    permission_mode: ProviderPermissionModeV1,
    /// The model and effort its Query's selection names: what it started
    /// with, or the pick committed since (#3902).
    turn_settings: Mutex<TurnSettings>,
    reconcile_lock: AsyncMutex<()>,
}

/// A Query's model and effort.
type TurnSettings = (
    Option<AgentSpawnModelSelectionV1>,
    Option<AgentSpawnEffortSelectionV1>,
);

impl<S> ConversationRoute<S>
where
    S: AgentTimelineStore + 'static,
{
    async fn reconcile(&self) -> Result<(), ClaudeTimelineBridgeError> {
        let _guard = self.reconcile_lock.lock().await;
        self.bridge.reconcile().await
    }

    async fn ingest(
        &self,
        frame: &crate::claude_sdk_host_client::ClaudeDch1EventFrame,
    ) -> Result<(), ClaudeTimelineBridgeError> {
        let _guard = self.reconcile_lock.lock().await;
        self.bridge.ingest_pushed(frame).await.map(|_| ())
    }

    fn turn_settings(&self) -> std::sync::MutexGuard<'_, TurnSettings> {
        self.turn_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether `asked` is what its Query's selection names.
    fn is_selected(&self, asked: &TurnSettings) -> bool {
        *self.turn_settings() == *asked
    }

    /// Makes `asked` its Query's selection and has the Query run it without
    /// a restart. `false` when its host refused or did not answer. A session
    /// that did not take it is told again by its host when its next turn
    /// starts.
    async fn take_turn_settings(
        &self,
        identity: &ClaudeDch1QueryIdentity,
        asked: &TurnSettings,
    ) -> bool {
        *self.turn_settings() = asked.clone();
        request_turn_settings(&self.host.client, identity, asked).await
    }
}

/// Asks the host to have `identity`'s Query run `asked` from Claude's next
/// call to its model. A pick the Query runs already costs its session
/// nothing.
async fn request_turn_settings(
    client: &ClaudeDch1Client,
    identity: &ClaudeDch1QueryIdentity,
    asked: &TurnSettings,
) -> bool {
    let mut settings = Map::new();
    if let Some(model) = asked.0.as_ref() {
        settings.insert("model".into(), Value::String(model.as_str().into()));
    }
    if let Some(effort) = asked.1.as_ref() {
        settings.insert("effort".into(), Value::String(effort.as_str().into()));
    }
    client
        .request(
            "take_turn_settings",
            json!({ "identity": identity, "settings": settings }),
        )
        .await
        .is_ok()
}

/// Whether a host's `snapshot` lists `identity` as a live Query that takes a
/// pick of its model and effort. A host that predates the pick lists none.
fn lists_query_that_takes_turn_settings(
    snapshot: Value,
    identity: &ClaudeDch1QueryIdentity,
) -> bool {
    listed_query(snapshot, identity)
        .ok()
        .flatten()
        .is_some_and(|query| query.is_live() && query.takes_turn_settings)
}

type RouteMap<S> = BTreeMap<ClaudeDch1QueryIdentity, Arc<ConversationRoute<S>>>;

#[derive(Clone)]
struct ConnectedClaudeSdkHost {
    client: ClaudeDch1Client,
    host_identity: ClaudeDch1HostIdentity,
    process_id: u32,
}

/// One backend-owned Claude SDK host and one DCH1 connection shared by every
/// attached Claude conversation. Per-interaction bridges hold no Node process
/// or socket of their own. Every new Query binds on the host this build
/// launches; a host an earlier build left running keeps only the Queries it
/// already runs, and is let go once it runs none.
pub struct ClaudeConversationHost<S>
where
    S: AgentTimelineStore + 'static,
{
    attach_lock: AsyncMutex<()>,
    client: AsyncMutex<Option<ConnectedClaudeSdkHost>>,
    client_attach_count: AtomicU32,
    client_generation: String,
    predecessors: AsyncMutex<PredecessorHosts>,
    routes: Arc<RwLock<RouteMap<S>>>,
    pub(crate) runtime_registry: Arc<AgentConversationRuntimeRegistry>,
    service: Arc<AgentConversationService<S>>,
    supervisor: Mutex<ClaudeSdkHostSupervisor>,
    moves: Arc<ClaudeQueryMoves>,
}

impl<S> ClaudeConversationHost<S>
where
    S: AgentTimelineStore + 'static,
{
    pub fn new(
        configuration: ClaudeSdkHostSupervisorConfiguration,
        client_generation: impl Into<String>,
        service: Arc<AgentConversationService<S>>,
        runtime_registry: Arc<AgentConversationRuntimeRegistry>,
    ) -> Result<Self, ClaudeConversationHostErrorV1> {
        let client_generation = client_generation.into();
        if !safe_token(&client_generation) {
            return Err(ClaudeConversationHostErrorV1::new(
                "client_generation_invalid",
            ));
        }
        Ok(Self {
            attach_lock: AsyncMutex::new(()),
            client: AsyncMutex::new(None),
            client_attach_count: AtomicU32::new(0),
            client_generation,
            predecessors: AsyncMutex::new(PredecessorHosts::default()),
            routes: Arc::new(RwLock::new(BTreeMap::new())),
            runtime_registry,
            service,
            supervisor: Mutex::new(ClaudeSdkHostSupervisor::new(configuration)),
            moves: Arc::default(),
        })
    }

    /// The Queries that are moving to this build's host (#2553).
    pub(crate) fn moves(&self) -> &ClaudeQueryMoves {
        &self.moves
    }

    pub fn host_launch_count(&self) -> Result<u32, ClaudeConversationHostErrorV1> {
        Ok(self
            .supervisor
            .lock()
            .map_err(|_| ClaudeConversationHostErrorV1::new("supervisor_unavailable"))?
            .launch_count())
    }

    pub fn client_attach_count(&self) -> u32 {
        self.client_attach_count.load(Ordering::SeqCst)
    }

    /// Whether the Query is attached here and its host still runs it. A route
    /// outlives a Query whose exit never reached it, so only the host's own
    /// listing proves the Query can take input; one it no longer lists as
    /// live leaves the host as its routed exit would.
    pub(crate) async fn attachment_is_live(
        &self,
        identity: &ClaudeDch1QueryIdentity,
        host_identity: &ClaudeDch1HostIdentity,
    ) -> Result<bool, ClaudeConversationHostErrorV1> {
        let Some(client) = self
            .connected_hosts()
            .await?
            .into_iter()
            .find(|connected| connected.host_identity == *host_identity)
            .map(|connected| connected.client)
        else {
            return Ok(false);
        };
        let Some(route) = self.routes.read().await.get(identity).cloned() else {
            return Ok(false);
        };
        let snapshot = client
            .request("snapshot", json!({}))
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("snapshot_{}", error.reason()))
            })?;
        if listed_query(snapshot, identity)?.is_some_and(|query| query.is_live()) {
            return Ok(true);
        }
        retire_exited_route(
            &self.routes,
            &self.runtime_registry,
            &self.service,
            identity,
            &route,
        )
        .await;
        Ok(false)
    }

    /// Whether a host runs this exact Query, whichever controller bound it.
    /// A restarted control plane has no route for the Queries its predecessor
    /// bound, and the host keeps them running after that controller exits,
    /// also when it was another build's. An unreachable host is an error,
    /// never proof that the Query ended.
    pub(crate) async fn hosts_live_query(
        &self,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<bool, ClaudeConversationHostErrorV1> {
        let client = self.host_running(identity).await?.client;
        let snapshot = client
            .request("snapshot", json!({}))
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("snapshot_{}", error.reason()))
            })?;
        Ok(listed_query(snapshot, identity)?.is_some_and(|query| query.is_live()))
    }

    /// Whether the live Query this backend attached takes a pick of its
    /// model and effort without a restart (#3902), as its host says. The
    /// host refuses a pick that leaves either for the provider's default,
    /// which admission takes for no pick in place.
    pub(crate) async fn takes_turn_settings(&self, identity: &ClaudeDch1QueryIdentity) -> bool {
        let Some(route) = self.routes.read().await.get(identity).cloned() else {
            return false;
        };
        route
            .host
            .client
            .request("snapshot", json!({}))
            .await
            .is_ok_and(|snapshot| lists_query_that_takes_turn_settings(snapshot, identity))
    }

    /// Makes `model` and `effort` the selection of the live Query this
    /// backend attached and has it run them from Claude's next call to its
    /// model. `false` when it no longer runs here, or did not take them.
    pub(crate) async fn take_turn_settings(
        &self,
        identity: &ClaudeDch1QueryIdentity,
        model: &Option<AgentSpawnModelSelectionV1>,
        effort: &Option<AgentSpawnEffortSelectionV1>,
    ) -> bool {
        let Some(route) = self.routes.read().await.get(identity).cloned() else {
            return false;
        };
        route
            .take_turn_settings(identity, &(model.clone(), effort.clone()))
            .await
    }

    /// What a connected host reports one live Query doing, read without
    /// starting a host. `None` when no connected host lists the Query, or the
    /// Query is neither running nor waiting for input.
    pub(crate) async fn query_activity(
        &self,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<Option<AgentActivityEvidence>, ClaudeConversationHostErrorV1> {
        for connected in self.connected_hosts().await? {
            let snapshot = connected
                .client
                .request("snapshot", json!({}))
                .await
                .map_err(|error| {
                    ClaudeConversationHostErrorV1::new(format!("snapshot_{}", error.reason()))
                })?;
            if let Some(activity) = query_activity_from_snapshot(snapshot, identity)? {
                return Ok(Some(activity));
            }
        }
        Ok(None)
    }

    pub async fn attach(
        &self,
        attachment: ClaudeConversationAttachmentV1,
    ) -> Result<ClaudeConversationAttachmentReceiptV1, ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        attachment
            .binding
            .validate()
            .map_err(|_| ClaudeConversationHostErrorV1::new("binding_invalid"))?;
        let cwd = exact_directory(&attachment.cwd)?;
        let memory_directory = if let Some(config) = attachment.environment.get("CLAUDE_CONFIG_DIR")
        {
            let home = attachment
                .environment
                .get(crate::person_home::VARIABLE)
                .map(PathBuf::from)
                .or_else(|| std::env::var_os(crate::person_home::VARIABLE).map(PathBuf::from))
                .ok_or_else(|| ClaudeConversationHostErrorV1::new("memory_unavailable"))?;
            let config = PathBuf::from(config);
            let memory_cwd = cwd.clone();
            tokio::task::spawn_blocking(move || {
                dure_provider_profile::claude_memory::prepare_directory(
                    &home,
                    Some(&config),
                    &memory_cwd,
                )
            })
            .await
            .map_err(|_| ClaudeConversationHostErrorV1::new("memory_unavailable"))?
            .map_err(|_| ClaudeConversationHostErrorV1::new("memory_unavailable"))?
        } else {
            None
        };
        let identity = ClaudeDch1QueryIdentity {
            runtime_generation: attachment.binding.runtime.runtime_generation.clone(),
            query_epoch: attachment.binding.runtime.provider_epoch.clone(),
            relay_id: attachment.relay_id.clone(),
        };
        identity
            .validate()
            .map_err(|_| ClaudeConversationHostErrorV1::new("identity_invalid"))?;
        self.runtime_registry
            .preflight(&attachment.binding)
            .map_err(registry_error)?;
        let host = self.host_for(&identity, attachment.provenance()).await?;

        let existing_route = self.routes.read().await.get(&identity).cloned();
        if let Some(route) = existing_route {
            let client = route.host.client.clone();
            if route.interaction_session_id != attachment.binding.interaction_session_id
                || route.permission_mode != attachment.permission_mode
                || !route.is_selected(&(attachment.model.clone(), attachment.effort.clone()))
            {
                return Err(ClaudeConversationHostErrorV1::new("identity_conflict"));
            }
            let host_identity = connected_host_identity(&client).await?;
            if let Err(error) = route.reconcile().await {
                let reason = bridge_error(error).reason;
                return Err(self
                    .failed_attachment_error(
                        &client,
                        &attachment.binding,
                        &identity,
                        &route,
                        reason,
                    )
                    .await);
            }
            let binding = match self
                .authoritative_attached_binding(&attachment.binding, &identity)
                .await
            {
                Ok(binding) => binding,
                Err(error) => {
                    return Err(self
                        .failed_attachment_error(
                            &client,
                            &attachment.binding,
                            &identity,
                            &route,
                            error.reason,
                        )
                        .await);
                }
            };
            self.register_route(&binding, &identity, &route).await?;
            return Ok(ClaudeConversationAttachmentReceiptV1 {
                binding,
                host_process_id: route.host.process_id,
                host_identity,
                identity,
            });
        }

        let client = host.client.clone();
        let bridge = Arc::new(
            ClaudeTimelineBridge::new(
                Arc::clone(&self.service),
                client.clone(),
                attachment.binding.interaction_session_id.clone(),
                identity.clone(),
            )
            .map_err(bridge_error)?
            .with_transcript_home(claude_state_directory(&attachment.environment))
            .with_conversation_observer(attachment.conversation_observer.clone())
            .with_moves(Arc::clone(&self.moves)),
        );
        let route = Arc::new(ConversationRoute {
            host: host.clone(),
            bridge: Arc::clone(&bridge),
            interaction_session_id: attachment.binding.interaction_session_id.clone(),
            permission_mode: attachment.permission_mode.clone(),
            turn_settings: Mutex::new((attachment.model.clone(), attachment.effort.clone())),
            reconcile_lock: AsyncMutex::new(()),
        });
        let bound_host_identity = match self
            .adoptable_query(&client, &attachment, &identity)
            .await?
        {
            Some(host_identity) => host_identity,
            None => {
                self.bind_query(
                    &client,
                    &attachment,
                    &identity,
                    &cwd,
                    memory_directory,
                    &route,
                )
                .await?
            }
        };
        let snapshot = match client.request("snapshot", json!({})).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Err(self
                    .failed_attachment_error(
                        &client,
                        &attachment.binding,
                        &identity,
                        &route,
                        format!("snapshot_{}", error.reason()),
                    )
                    .await);
            }
        };
        if let Err(error) = bridge.validate_attached_snapshot(&snapshot) {
            let reason = bridge_error(error).reason;
            return Err(self
                .failed_attachment_error(&client, &attachment.binding, &identity, &route, reason)
                .await);
        }
        let snapshot_host_identity = match host_identity_from_snapshot(snapshot) {
            Ok(identity) => identity,
            Err(error) => {
                return Err(self
                    .failed_attachment_error(
                        &client,
                        &attachment.binding,
                        &identity,
                        &route,
                        error.reason,
                    )
                    .await);
            }
        };
        if snapshot_host_identity != bound_host_identity {
            return Err(self
                .failed_attachment_error(
                    &client,
                    &attachment.binding,
                    &identity,
                    &route,
                    "bind_host_identity_conflict",
                )
                .await);
        }
        if let Err(error) = route.reconcile().await {
            let reason = bridge_error(error).reason;
            return Err(self
                .failed_attachment_error(&client, &attachment.binding, &identity, &route, reason)
                .await);
        }
        self.routes
            .write()
            .await
            .insert(identity.clone(), Arc::clone(&route));
        if let Err(error) = route.reconcile().await {
            let reason = bridge_error(error).reason;
            return Err(self
                .failed_attachment_error(&client, &attachment.binding, &identity, &route, reason)
                .await);
        }
        let binding = match self
            .authoritative_attached_binding(&attachment.binding, &identity)
            .await
        {
            Ok(binding) => binding,
            Err(error) => {
                return Err(self
                    .failed_attachment_error(
                        &client,
                        &attachment.binding,
                        &identity,
                        &route,
                        error.reason,
                    )
                    .await);
            }
        };
        if let Err(error) = self.register_route(&binding, &identity, &route).await {
            if error.attach_effect == ClaudeConversationAttachEffectV1::Unknown {
                return Err(error);
            }
            return Err(self
                .failed_attachment_error(
                    &client,
                    &attachment.binding,
                    &identity,
                    &route,
                    error.reason,
                )
                .await);
        }
        Ok(ClaudeConversationAttachmentReceiptV1 {
            binding,
            host_process_id: host.process_id,
            host_identity: bound_host_identity,
            identity,
        })
    }

    /// The host identity when the host already runs this exact Query, which
    /// the attachment then adopts instead of binding it again. A restarted
    /// control plane meets the Queries its predecessor bound this way: the
    /// host keeps them running after their controller exits, and their relay
    /// took its one connection, so a second bind could not start them anyway.
    /// A replacement target always binds, where the host checks its fence.
    async fn adoptable_query(
        &self,
        client: &ClaudeDch1Client,
        attachment: &ClaudeConversationAttachmentV1,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<Option<ClaudeDch1HostIdentity>, ClaudeConversationHostErrorV1> {
        if attachment.replacement_authority.is_some() {
            return Ok(None);
        }
        let snapshot = client
            .request("snapshot", json!({}))
            .await
            .map_err(|error| {
                // Nothing is bound yet, so this says nothing about the Query.
                ClaudeConversationHostErrorV1::attach_unknown(format!(
                    "snapshot_{}",
                    error.reason()
                ))
            })?;
        let Some(query) = listed_query(snapshot.clone(), identity)? else {
            return Ok(None);
        };
        if !query.is_live() {
            // The host answers a bind of an ended Query itself.
            return Ok(None);
        }
        if query.state == "starting" {
            // Another controller's bind is still starting it.
            return Err(ClaudeConversationHostErrorV1::attach_unknown(
                "query_starting",
            ));
        }
        if query.provider_session_id.is_some()
            && attachment.binding.provider_conversation_ref.is_some()
            && query.provider_session_id != attachment.binding.provider_conversation_ref
        {
            return Err(ClaudeConversationHostErrorV1::new("identity_conflict"));
        }
        // A pick of its model or effort that was committed when no controller
        // could give it is given now. Its host tells a session that does not
        // take it again when its next turn starts. A Query that takes none is
        // adopted as it runs, as before.
        let asked = (attachment.model.clone(), attachment.effort.clone());
        if query.takes_turn_settings && !request_turn_settings(client, identity, &asked).await {
            tracing::warn!(
                runtime_generation = %identity.runtime_generation,
                "an adopted Claude Query did not take its selection's model and effort"
            );
        }
        host_identity_from_snapshot(snapshot).map(Some)
    }

    /// Binds a Query the host does not run yet and returns the identity of
    /// the host that bound it.
    async fn bind_query(
        &self,
        client: &ClaudeDch1Client,
        attachment: &ClaudeConversationAttachmentV1,
        identity: &ClaudeDch1QueryIdentity,
        cwd: &Path,
        memory_directory: Option<PathBuf>,
        route: &Arc<ConversationRoute<S>>,
    ) -> Result<ClaudeDch1HostIdentity, ClaudeConversationHostErrorV1> {
        let replay_base = self
            .service
            .provider_cursor(
                &attachment.binding.interaction_session_id,
                &attachment.binding.runtime,
            )
            .await
            .map_err(|_| ClaudeConversationHostErrorV1::new("replay_base_unavailable"))?
            .committed_through_sequence;
        let mut query_binding = Map::new();
        query_binding.insert("identity".into(), json!(identity));
        query_binding.insert("cwd".into(), json!(cwd));
        if let Some(directory) = memory_directory {
            query_binding.insert("autoMemoryDirectory".into(), json!(directory));
        }
        let environment = query_environment(
            attachment.environment.clone(),
            &attachment.binding.agent_id,
            self.service.backend_home(),
        );
        query_binding.insert("env".into(), json!(environment));
        if !attachment.launch_settings.is_empty() {
            query_binding.insert(
                "launchSettings".into(),
                Value::Object(attachment.launch_settings.clone()),
            );
        }
        query_binding.insert(
            "instructions".into(),
            json!(crate::structured_provider_runtime::goal::tool_instructions(
                &attachment.binding.agent_id
            )),
        );
        query_binding.insert(
            "permissionMode".into(),
            Value::String(
                match attachment.permission_mode {
                    ProviderPermissionModeV1::Default => "default",
                    ProviderPermissionModeV1::AutoEdit => "auto_edit",
                    ProviderPermissionModeV1::Plan => "plan",
                    ProviderPermissionModeV1::SkipPermissions => "skip_permissions",
                }
                .into(),
            ),
        );
        if let Some(model) = attachment.model.as_ref() {
            query_binding.insert("model".into(), Value::String(model.as_str().into()));
        }
        if let Some(effort) = attachment.effort.as_ref() {
            query_binding.insert("effort".into(), Value::String(effort.as_str().into()));
        }
        if let Some(process) = attachment.process.as_ref() {
            query_binding.insert(
                "process".into(),
                json!({
                    "relayEndpoint": process.relay_endpoint,
                    "relayCapability": process.relay_capability,
                }),
            );
        }
        if let Some(provider_session_id) = attachment.binding.provider_conversation_ref.as_ref() {
            query_binding.insert(
                "providerSessionId".into(),
                Value::String(provider_session_id.clone()),
            );
        }
        let mut bind_options = Map::new();
        bind_options.insert("replayBase".into(), Value::from(replay_base));
        if let Some(authority) = attachment.replacement_authority.as_ref() {
            bind_options.insert("authority".into(), json!(authority));
        }
        let bind_result = client
            .request(
                "bind",
                json!({
                    "binding": Value::Object(query_binding),
                    "replacement": Value::Object(bind_options),
                }),
            )
            .await;
        let bind_receipt = match bind_result {
            Ok(receipt) => receipt,
            Err(error) => {
                let reason = format!("bind_{}", error.reason());
                if error.has_exact_retirement_candidate() {
                    return Err(self
                        .failed_attachment_error(
                            client,
                            &attachment.binding,
                            identity,
                            route,
                            reason,
                        )
                        .await);
                }
                self.remove_route(identity, route).await;
                return Err(if error.is_remote_response() {
                    ClaudeConversationHostErrorV1::new(reason)
                } else {
                    ClaudeConversationHostErrorV1::attach_unknown(reason)
                }
                .with_detail(error.detail()));
            }
        };
        let bind_receipt: ClaudeQueryBindReceiptV1 = match serde_json::from_value(bind_receipt) {
            Ok(receipt) => receipt,
            Err(_) => {
                return Err(self
                    .failed_attachment_error(
                        client,
                        &attachment.binding,
                        identity,
                        route,
                        "bind_receipt_invalid",
                    )
                    .await);
            }
        };
        if bind_receipt.identity != *identity
            || bind_receipt.state != "waiting_for_input"
            || bind_receipt.host_identity.validate().is_err()
        {
            return Err(self
                .failed_attachment_error(
                    client,
                    &attachment.binding,
                    identity,
                    route,
                    "bind_receipt_invalid",
                )
                .await);
        }
        Ok(bind_receipt.host_identity)
    }

    /// Retire one exact Query and commit its terminal replay before removing
    /// the local route. The force/idle policy is the only provider-specific
    /// variation; both paths require the same exact DCH1 receipt.
    pub async fn retire(
        &self,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        allowed_target: Option<&ClaudeDch1QueryIdentity>,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        self.retire_with_action(binding, identity, allowed_target, "retire_query")
            .await
    }

    pub async fn retire_idle(
        &self,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        allowed_target: Option<&ClaudeDch1QueryIdentity>,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        self.retire_with_action(binding, identity, allowed_target, "retire_query_if_idle")
            .await
    }

    /// Reconciles durable retirement or exact provider-absence proof with
    /// either the current host's terminal Query state or a fresh host's empty
    /// state. The caller owns that proof before entering this boundary.
    pub async fn reconcile_proven_retirement(
        &self,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        allowed_target: Option<&ClaudeDch1QueryIdentity>,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        if binding.runtime.runtime_generation != identity.runtime_generation
            || binding.runtime.provider_epoch != identity.query_epoch
        {
            return Err(ClaudeConversationHostErrorV1::new("identity_conflict"));
        }
        let route = self.routes.read().await.get(identity).cloned();
        if route
            .as_ref()
            .is_some_and(|route| route.interaction_session_id != binding.interaction_session_id)
        {
            return Err(ClaudeConversationHostErrorV1::new("identity_conflict"));
        }
        let client = self.host_running(identity).await?.client;
        let authority = match self
            .retire_connected_query(
                &client,
                binding,
                identity,
                allowed_target,
                route.as_ref(),
                "retire_query",
            )
            .await
        {
            Ok(authority) => authority,
            Err(error) if error.reason() == "retire_remote_stale_query_identity" => {
                recover_retirement(&client, identity, allowed_target).await?
            }
            Err(error) => retarget_ended_query(&client, identity, allowed_target, error).await?,
        };
        if let Some(route) = self.routes.write().await.remove(identity) {
            drop(route);
        }
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(registry_error)?;
        Ok(authority)
    }

    async fn retire_with_action(
        &self,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        allowed_target: Option<&ClaudeDch1QueryIdentity>,
        action: &str,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        if binding.runtime.runtime_generation != identity.runtime_generation
            || binding.runtime.provider_epoch != identity.query_epoch
        {
            return Err(ClaudeConversationHostErrorV1::new("identity_conflict"));
        }
        let route = self.routes.read().await.get(identity).cloned();
        if route
            .as_ref()
            .is_some_and(|route| route.interaction_session_id != binding.interaction_session_id)
        {
            return Err(ClaudeConversationHostErrorV1::new("identity_conflict"));
        }
        let client = self.host_running(identity).await?.client;
        let authority = match self
            .retire_connected_query(
                &client,
                binding,
                identity,
                allowed_target,
                route.as_ref(),
                action,
            )
            .await
        {
            Ok(authority) => authority,
            Err(error) => retarget_ended_query(&client, identity, allowed_target, error).await?,
        };
        if let Some(route) = route.as_ref() {
            self.remove_route(identity, route).await;
        }
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(registry_error)?;
        Ok(authority)
    }

    async fn retire_connected_query(
        &self,
        client: &ClaudeDch1Client,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        allowed_target: Option<&ClaudeDch1QueryIdentity>,
        route: Option<&Arc<ConversationRoute<S>>>,
        action: &str,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let receipt = retirement_receipt(
            client
                .request(
                    action,
                    json!({
                        "identity": identity,
                        "retirement": { "allowedTarget": allowed_target },
                    }),
                )
                .await
                .map_err(|error| {
                    let reason = format!("retire_{}", error.reason());
                    if error.is_query_busy() {
                        ClaudeConversationHostErrorV1::source_busy(reason)
                    } else {
                        ClaudeConversationHostErrorV1::new(reason)
                    }
                })?,
            identity,
        )?;
        if !receipt.replay_committed {
            self.commit_retirement_replay(client, binding, identity, route)
                .await?;
        }
        let committed = retirement_status(client, identity).await?;
        if !committed.replay_committed {
            return Err(ClaudeConversationHostErrorV1::new(
                "retirement_replay_uncommitted",
            ));
        }
        if committed.authority != receipt.authority {
            return Err(ClaudeConversationHostErrorV1::new(
                "retirement_authority_conflict",
            ));
        }
        Ok(committed.authority)
    }

    async fn commit_retirement_replay(
        &self,
        client: &ClaudeDch1Client,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        route: Option<&Arc<ConversationRoute<S>>>,
    ) -> Result<(), ClaudeConversationHostErrorV1> {
        if let Some(route) = route {
            let _guard = route.reconcile_lock.lock().await;
            if retirement_status(client, identity).await?.replay_committed {
                return Ok(());
            }
            if let Err(error) = route.bridge.reconcile_retired_provider_projection().await {
                if retirement_status(client, identity).await?.replay_committed {
                    return Ok(());
                }
                return Err(bridge_error(error));
            }
        } else {
            if retirement_status(client, identity).await?.replay_committed {
                return Ok(());
            }
            ClaudeTimelineBridge::new(
                Arc::clone(&self.service),
                client.clone(),
                binding.interaction_session_id.clone(),
                identity.clone(),
            )
            .map_err(bridge_error)?
            .with_moves(Arc::clone(&self.moves))
            .reconcile_retired_provider_projection()
            .await
            .map_err(bridge_error)?;
        }
        Ok(())
    }

    /// Release a provider tombstone only after the durable launch journal says
    /// the exact Query retirement no longer needs to fence a successor bind.
    pub async fn release_retirement(
        &self,
        authority: &ClaudeDch1ProviderRetirementAuthority,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        authority
            .validate()
            .map_err(|_| ClaudeConversationHostErrorV1::new("retirement_authority_invalid"))?;
        let client = self.ensure_client().await?.client;
        let value = client
            .request(
                "release_query_retirement",
                json!({ "authority": authority }),
            )
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("release_retirement_{}", error.reason()))
            })?;
        let receipt: ClaudeQueryRetirementReleaseReceiptV1 = serde_json::from_value(value)
            .map_err(|_| {
                ClaudeConversationHostErrorV1::new("release_retirement_receipt_invalid")
            })?;
        if !matches!(
            receipt.outcome,
            ClaudeQueryRetirementReleaseOutcomeV1::Released
                | ClaudeQueryRetirementReleaseOutcomeV1::AlreadyReleased
        ) || !valid_released_authority_receipt(authority, &receipt.authority)
        {
            return Err(ClaudeConversationHostErrorV1::new(
                "release_retirement_receipt_invalid",
            ));
        }
        Ok(receipt.authority)
    }

    pub async fn confirm_retirement_release(
        &self,
        authority: &ClaudeDch1ProviderRetirementAuthority,
    ) -> Result<(), ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        if authority.phase != ClaudeDch1ProviderRetirementPhase::Released
            || authority.validate().is_err()
        {
            return Err(ClaudeConversationHostErrorV1::new(
                "retirement_authority_invalid",
            ));
        }
        let client = self.ensure_client().await?.client;
        let value = client
            .request(
                "confirm_query_retirement_release",
                json!({ "authority": authority }),
            )
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!(
                    "confirm_retirement_release_{}",
                    error.reason()
                ))
            })?;
        let receipt: ClaudeQueryRetirementConfirmReceiptV1 = serde_json::from_value(value)
            .map_err(|_| {
                ClaudeConversationHostErrorV1::new("confirm_retirement_receipt_invalid")
            })?;
        if receipt.authority != *authority
            || !matches!(
                receipt.outcome,
                ClaudeQueryRetirementConfirmOutcomeV1::Confirmed
                    | ClaudeQueryRetirementConfirmOutcomeV1::AlreadyAbsent
            )
        {
            return Err(ClaudeConversationHostErrorV1::new(
                "confirm_retirement_receipt_invalid",
            ));
        }
        Ok(())
    }

    /// Commits a replacement on the host that runs its target, which an
    /// earlier build may have bound on its own host before an update.
    pub async fn commit_replacement(
        &self,
        authority: &ClaudeDch1ProviderRetirementAuthority,
        target: &ClaudeDch1QueryIdentity,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        let client = self.host_running(target).await?.client;
        let value = client
            .request(
                "commit_query_replacement",
                json!({ "authority": authority, "target": target }),
            )
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("commit_replacement_{}", error.reason()))
            })?;
        let receipt: ClaudeQueryReplacementCommitReceiptV1 = serde_json::from_value(value)
            .map_err(|_| {
                ClaudeConversationHostErrorV1::new("commit_replacement_receipt_invalid")
            })?;
        if receipt.outcome != ClaudeQueryReplacementCommitOutcomeV1::TargetBound
            || receipt.authority.source != authority.source
            || receipt.authority.allowed_target.as_ref() != Some(target)
            || receipt.authority.source_host != authority.source_host
            || receipt.authority.phase != ClaudeDch1ProviderRetirementPhase::TargetBound
            || receipt.authority.validate().is_err()
        {
            return Err(ClaudeConversationHostErrorV1::new(
                "commit_replacement_receipt_invalid",
            ));
        }
        Ok(receipt.authority)
    }

    pub async fn retarget_retirement(
        &self,
        authority: &ClaudeDch1ProviderRetirementAuthority,
        target: &ClaudeDch1QueryIdentity,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let _attach_guard = self.attach_lock.lock().await;
        let client = self.ensure_client().await?.client;
        retarget_retirement(&client, authority, target).await
    }

    /// This build's host, launched or adopted from this build's previous
    /// controller as needed.
    async fn ensure_client(&self) -> Result<ConnectedClaudeSdkHost, ClaudeConversationHostErrorV1> {
        let mut client = self.client.lock().await;
        if let Some(connected) = self.live_current_host(&mut client).await? {
            return Ok(connected);
        }
        let lease = self
            .supervisor
            .lock()
            .map_err(|_| ClaudeConversationHostErrorV1::new("supervisor_unavailable"))?
            .ensure_started()
            .map_err(|error| {
                // The supervisor knows why the host died; without this the
                // recorded failure is a code with no cause.
                ClaudeConversationHostErrorV1::new(format!("supervisor_{}", error.reason()))
                    .with_detail(error.detail())
            })?;
        let host_process_id = lease.process_id();
        let attached = ClaudeDch1Client::connect(&lease, &self.client_generation, BTreeMap::new())
            .await
            .map_err(|error| {
                // Failure to acquire a controller connection says nothing
                // about an existing Query; it cannot authorize retiring it.
                ClaudeConversationHostErrorV1::attach_unknown(format!("connect_{}", error.reason()))
            })?;
        let connected = self.route_host_events(attached, host_process_id)?;
        self.client_attach_count.fetch_add(1, Ordering::SeqCst);
        *client = Some(connected.clone());
        Ok(connected)
    }

    /// Takes a fresh controller connection into service: the host's events
    /// reach this controller's routes from now on.
    fn route_host_events(
        &self,
        attached: AttachedClaudeDch1Client,
        process_id: u32,
    ) -> Result<ConnectedClaudeSdkHost, ClaudeConversationHostErrorV1> {
        let AttachedClaudeDch1Client {
            client,
            snapshot,
            events,
            terminal,
        } = attached;
        let host_identity = host_identity_from_snapshot(snapshot)?;
        let connection_id = client.connection_id();
        watch_compactions(
            Arc::downgrade(&self.routes),
            Arc::downgrade(&self.service),
            client.compactions(),
        );
        spawn_event_router(
            Arc::downgrade(&self.routes),
            Arc::downgrade(&self.runtime_registry),
            Arc::downgrade(&self.service),
            events,
            Some((host_identity.clone(), connection_id, terminal)),
        );
        Ok(ConnectedClaudeSdkHost {
            client,
            host_identity,
            process_id,
        })
    }

    /// This build's host when it is connected and live, without launching
    /// one.
    async fn connected_current_host(
        &self,
    ) -> Result<Option<ConnectedClaudeSdkHost>, ClaudeConversationHostErrorV1> {
        self.live_current_host(&mut *self.client.lock().await).await
    }

    /// The connected host of this build while it lives. One found gone is
    /// forgotten and takes its routes with it.
    async fn live_current_host(
        &self,
        client: &mut Option<ConnectedClaudeSdkHost>,
    ) -> Result<Option<ConnectedClaudeSdkHost>, ClaudeConversationHostErrorV1> {
        let Some(connected) = client.as_ref() else {
            return Ok(None);
        };
        if self.connected_host_is_live(connected)? {
            return Ok(Some(connected.clone()));
        }
        let host_identity = connected.host_identity.clone();
        *client = None;
        self.retire_routes(&host_identity).await?;
        Ok(None)
    }

    fn connected_host_is_live(
        &self,
        connected: &ConnectedClaudeSdkHost,
    ) -> Result<bool, ClaudeConversationHostErrorV1> {
        if connected.client.terminal().borrow().is_some() {
            return Ok(false);
        }
        let mut supervisor = self
            .supervisor
            .lock()
            .map_err(|_| ClaudeConversationHostErrorV1::new("supervisor_unavailable"))?;
        supervisor
            .owns_live_process(connected.process_id)
            .map_err(|error| {
                // The supervisor knows why the host died; without this the
                // recorded failure is a code with no cause.
                ClaudeConversationHostErrorV1::new(format!("supervisor_{}", error.reason()))
                    .with_detail(error.detail())
            })
    }

    /// Retires the routes of one host that is gone or let go.
    async fn retire_routes(
        &self,
        host: &ClaudeDch1HostIdentity,
    ) -> Result<(), ClaudeConversationHostErrorV1> {
        retire_host_routes(
            &self.routes,
            &self.runtime_registry,
            &self.service,
            host,
            None,
        )
        .await
    }

    async fn close_failed_query(
        &self,
        client: &ClaudeDch1Client,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        route: &Arc<ConversationRoute<S>>,
    ) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
        let authority = self
            .retire_connected_query(client, binding, identity, None, Some(route), "retire_query")
            .await?;
        self.remove_route(identity, route).await;
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(registry_error)?;
        Ok(authority)
    }

    async fn authoritative_attached_binding(
        &self,
        requested: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<AgentInteractionBindingV1, ClaudeConversationHostErrorV1> {
        #[cfg(test)]
        if let Ok(pause) = tests::BINDING_READ.try_with(Arc::clone) {
            pause.wait().await;
            pause.wait().await;
        }
        let current = self
            .service
            .binding(&requested.interaction_session_id)
            .await
            .map_err(|_| ClaudeConversationHostErrorV1::new("binding_refresh_failed"))?
            .ok_or_else(|| ClaudeConversationHostErrorV1::new("binding_refresh_missing"))?;
        if !requested.same_runtime_authority(&current)
            || current.runtime.runtime_generation != identity.runtime_generation
            || current.runtime.provider_epoch != identity.query_epoch
        {
            return Err(ClaudeConversationHostErrorV1::new(
                "binding_refresh_conflict",
            ));
        }
        Ok(current)
    }

    async fn failed_attachment_error(
        &self,
        client: &ClaudeDch1Client,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        route: &Arc<ConversationRoute<S>>,
        reason: impl Into<String>,
    ) -> ClaudeConversationHostErrorV1 {
        let reason = reason.into();
        match self
            .close_failed_query(client, binding, identity, route)
            .await
        {
            Ok(authority) => ClaudeConversationHostErrorV1::attach_retired(reason, authority),
            Err(_) => ClaudeConversationHostErrorV1::attach_unknown(reason),
        }
    }

    /// A host retirement or a routed exit can take the route while attach
    /// reads the binding. Keep the map locked through registration so either
    /// retirement sees the commands or they never become available.
    async fn register_route(
        &self,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
        route: &Arc<ConversationRoute<S>>,
    ) -> Result<(), ClaudeConversationHostErrorV1> {
        // Keep a replayed exit from racing recovery in the store.
        let _guard = route.reconcile_lock.lock().await;
        let routes = self.routes.read().await;
        if routes
            .get(identity)
            .is_some_and(|current| Arc::ptr_eq(current, route))
        {
            if !route.bridge.query_exited() {
                return self
                    .runtime_registry
                    .register_attached(&self.service, binding, route.bridge.clone())
                    .await
                    .map_err(|error| match error {
                        AgentConversationApiErrorV1::Conflict => registry_error(error),
                        // A failed recovery says nothing about the live Query.
                        _ => ClaudeConversationHostErrorV1::attach_unknown(format!(
                            "registry_{}",
                            error.code()
                        )),
                    });
            }
            // Reconciliation can commit an exit before events reach this route.
            drop(routes);
            retire_exited_route(
                &self.routes,
                &self.runtime_registry,
                &self.service,
                identity,
                route,
            )
            .await;
        }
        // Losing the route does not prove the host stopped the Query.
        Err(ClaudeConversationHostErrorV1::attach_unknown(
            "route_retired",
        ))
    }

    async fn remove_route(
        &self,
        identity: &ClaudeDch1QueryIdentity,
        route: &Arc<ConversationRoute<S>>,
    ) {
        let mut routes = self.routes.write().await;
        if routes
            .get(identity)
            .is_some_and(|current| Arc::ptr_eq(current, route))
        {
            routes.remove(identity);
        }
    }
}

fn valid_released_authority_receipt(
    requested: &ClaudeDch1ProviderRetirementAuthority,
    released: &ClaudeDch1ProviderRetirementAuthority,
) -> bool {
    released.source == requested.source
        && released.allowed_target == requested.allowed_target
        && released.source_host == requested.source_host
        && released.phase == ClaudeDch1ProviderRetirementPhase::Released
        && released.validate().is_ok()
        && match requested.phase {
            ClaudeDch1ProviderRetirementPhase::Retired => requested.target_host.is_none(),
            ClaudeDch1ProviderRetirementPhase::TargetBound => {
                released.target_host == requested.target_host
            }
            ClaudeDch1ProviderRetirementPhase::Released => false,
        }
}

/// Compaction changes no replay cursor. Tell only the affected live
/// conversations, even when several edges coalesced during a store read.
fn watch_compactions<S: AgentTimelineStore + 'static>(
    routes: Weak<RwLock<RouteMap<S>>>,
    service: Weak<AgentConversationService<S>>,
    mut live: tokio::sync::watch::Receiver<crate::claude_sdk_host_client::LiveCompactions>,
) {
    let mut previous = live.borrow_and_update().clone();
    tokio::spawn(async move {
        while live.changed().await.is_ok() {
            let current = live.borrow_and_update().clone();
            let (Some(routes), Some(service)) = (routes.upgrade(), service.upgrade()) else {
                break;
            };
            let affected = routes
                .read()
                .await
                .iter()
                .filter(|(id, _)| previous.get(*id) != current.get(*id))
                .map(|(id, route)| (id.clone(), route.interaction_session_id.clone()))
                .collect::<Vec<_>>();
            previous = current;
            for (id, session) in affected {
                if let Ok(Some(binding)) = service.binding(&session).await
                    && binding.runtime.runtime_generation == id.runtime_generation
                    && binding.runtime.provider_epoch == id.query_epoch
                {
                    let _ = service.invalidate_runtime(&binding).await;
                }
            }
        }
    });
}

struct ReplayRetry<S: AgentTimelineStore + 'static> {
    route: Weak<ConversationRoute<S>>,
    failures: u32,
    next_attempt: tokio::time::Instant,
}

fn replay_retry_delay(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((1 << failures.saturating_sub(1).min(6)).min(60))
}

async fn wait_host_closed(
    host: &mut Option<(
        ClaudeDch1HostIdentity,
        u64,
        tokio::sync::watch::Receiver<Option<crate::claude_sdk_host_client::ClaudeDch1Error>>,
    )>,
) -> bool {
    let Some((_, _, terminal)) = host.as_mut() else {
        return std::future::pending().await;
    };
    terminal.wait_for(Option::is_some).await.is_ok()
}

/// Retires every route of a host (or one closed connection to that host) that
/// is gone or let go, removing its commands from the registry under the route
/// lock and waking readers and runtime recovery for each conversation whose
/// runtime matches.
async fn retire_host_routes<S>(
    routes: &RwLock<RouteMap<S>>,
    runtime_registry: &AgentConversationRuntimeRegistry,
    service: &AgentConversationService<S>,
    host: &ClaudeDch1HostIdentity,
    connection_id: Option<u64>,
) -> Result<(), ClaudeConversationHostErrorV1>
where
    S: AgentTimelineStore + 'static,
{
    let retired = {
        let mut routes = routes.write().await;
        let (retired, kept): (RouteMap<S>, RouteMap<S>) = std::mem::take(&mut *routes)
            .into_iter()
            .partition(|(_, route)| {
                route.host.host_identity == *host
                    && connection_id.is_none_or(|id| route.host.client.connection_id() == id)
            });
        *routes = kept;
        for (identity, route) in &retired {
            runtime_registry
                .retire(
                    &route.interaction_session_id,
                    &AgentProviderRuntimeFenceV1 {
                        runtime_generation: identity.runtime_generation.clone(),
                        provider_epoch: identity.query_epoch.clone(),
                    },
                )
                .map_err(registry_error)?;
        }
        retired
    };
    for (identity, route) in retired {
        let runtime = AgentProviderRuntimeFenceV1 {
            runtime_generation: identity.runtime_generation,
            provider_epoch: identity.query_epoch,
        };
        if let Ok(Some(binding)) = service.binding(&route.interaction_session_id).await
            && binding.runtime == runtime
        {
            let _ = service.invalidate_runtime(&binding).await;
        }
    }
    Ok(())
}

/// Commits each pushed event to its conversation, retires a route as soon as
/// it commits its Query's exit, and retires all routes of its connection when
/// that connection ends. It holds only weak references: the registry keeps
/// each route's bridge and so this connection, and a strong one would keep a
/// dropped controller attached to the host.
fn spawn_event_router<S>(
    routes: Weak<RwLock<RouteMap<S>>>,
    runtime_registry: Weak<AgentConversationRuntimeRegistry>,
    service: Weak<AgentConversationService<S>>,
    mut events: broadcast::Receiver<crate::claude_sdk_host_client::ClaudeDch1EventFrame>,
    mut host: Option<(
        ClaudeDch1HostIdentity,
        u64,
        tokio::sync::watch::Receiver<Option<crate::claude_sdk_host_client::ClaudeDch1Error>>,
    )>,
) where
    S: AgentTimelineStore + 'static,
{
    tokio::spawn(async move {
        // A failed commit leaves its event unacknowledged. A final event
        // has no later push to expose the gap, so replay even in silence.
        let mut retry = BTreeMap::<ClaudeDch1QueryIdentity, ReplayRetry<S>>::new();
        enum RouterWake {
            Event(
                Result<
                    crate::claude_sdk_host_client::ClaudeDch1EventFrame,
                    broadcast::error::RecvError,
                >,
            ),
            HostEnded(bool),
            Retry,
        }
        loop {
            let next_retry = retry.values().map(|entry| entry.next_attempt).min();
            let wake = tokio::select! {
                biased;
                event = events.recv() => RouterWake::Event(event),
                ended = wait_host_closed(&mut host), if host.is_some() => RouterWake::HostEnded(ended),
                () = async {
                    if let Some(at) = next_retry {
                        tokio::time::sleep_until(at).await;
                    }
                }, if next_retry.is_some() => RouterWake::Retry,
            };
            let Some(routes) = routes.upgrade() else {
                break;
            };
            let (push, touched) = match wake {
                RouterWake::Event(Ok(frame)) => {
                    let Some(route) = routes.read().await.get(&frame.identity).cloned() else {
                        continue;
                    };
                    (Some(frame), vec![route])
                }
                RouterWake::Event(Err(broadcast::error::RecvError::Lagged(_))) => {
                    (None, routes.read().await.values().cloned().collect())
                }
                RouterWake::Event(Err(broadcast::error::RecvError::Closed)) => break,
                RouterWake::HostEnded(ended) => {
                    if ended
                        && let Some((host_identity, connection_id, _)) = host.as_ref()
                        && let (Some(runtime_registry), Some(service)) =
                            (runtime_registry.upgrade(), service.upgrade())
                    {
                        let _ = retire_host_routes(
                            &routes,
                            &runtime_registry,
                            &service,
                            host_identity,
                            Some(*connection_id),
                        )
                        .await;
                    }
                    break;
                }
                RouterWake::Retry => {
                    let current = routes.read().await;
                    retry.retain(|id, old| {
                        current
                            .get(id)
                            .is_some_and(|route| old.route.ptr_eq(&Arc::downgrade(route)))
                    });
                    let now = tokio::time::Instant::now();
                    let due = retry
                        .values()
                        .filter(|entry| entry.next_attempt <= now)
                        .filter_map(|entry| entry.route.upgrade())
                        .collect();
                    (None, due)
                }
            };
            for route in touched {
                let identity = route.bridge.identity();
                let result = match &push {
                    Some(frame) => route.ingest(frame).await,
                    None => route.reconcile().await,
                };
                if let Err(error) = result
                    && !route.bridge.query_exited()
                {
                    let weak = Arc::downgrade(&route);
                    let failures = retry
                        .get(identity)
                        .filter(|old| old.route.ptr_eq(&weak))
                        .map_or(1, |old| old.failures.saturating_add(1));
                    if failures == 1 {
                        tracing::warn!(session = %route.interaction_session_id, %error,
                            "Claude timeline update failed, retrying provider replay");
                    }
                    retry.insert(
                        identity.clone(),
                        ReplayRetry {
                            route: weak,
                            failures,
                            next_attempt: tokio::time::Instant::now()
                                + replay_retry_delay(failures),
                        },
                    );
                    continue;
                }
                // A duplicate push can succeed while a later event is missing.
                if push.is_none() || route.bridge.query_exited() {
                    retry.remove(identity);
                }
                if !route.bridge.query_exited() {
                    continue;
                }
                let (Some(runtime_registry), Some(service)) =
                    (runtime_registry.upgrade(), service.upgrade())
                else {
                    break;
                };
                retire_exited_route(&routes, &runtime_registry, &service, identity, &route).await;
            }
        }
    });
}

/// The one way an exited Query leaves the host. Its commands leave the
/// registry, so the next input finds no runtime and its recovery relaunches
/// the conversation, and readers are told the runtime changed. Each step is
/// fenced to this exact route and runtime, so a successor is never touched.
/// A route that already left still takes its commands out (#3633).
async fn retire_exited_route<S>(
    routes: &RwLock<RouteMap<S>>,
    runtime_registry: &AgentConversationRuntimeRegistry,
    service: &AgentConversationService<S>,
    identity: &ClaudeDch1QueryIdentity,
    route: &Arc<ConversationRoute<S>>,
) where
    S: AgentTimelineStore + 'static,
{
    let runtime = AgentProviderRuntimeFenceV1 {
        runtime_generation: identity.runtime_generation.clone(),
        provider_epoch: identity.query_epoch.clone(),
    };
    {
        let mut routes = routes.write().await;
        match routes.get(identity) {
            Some(current) if Arc::ptr_eq(current, route) => {
                routes.remove(identity);
            }
            // Another attachment of this Query holds the route now.
            Some(_) => return,
            None => {}
        }
        let _ = runtime_registry.retire(&route.interaction_session_id, &runtime);
    }
    if let Ok(Some(binding)) = service.binding(&route.interaction_session_id).await
        && binding.runtime == runtime
    {
        let _ = service.invalidate_runtime(&binding).await;
    }
}

fn registry_error(error: AgentConversationApiErrorV1) -> ClaudeConversationHostErrorV1 {
    ClaudeConversationHostErrorV1::new(format!("registry_{}", error.code()))
}

fn bridge_error(error: ClaudeTimelineBridgeError) -> ClaudeConversationHostErrorV1 {
    ClaudeConversationHostErrorV1::new(format!("bridge_{}", error.reason()))
}

fn retirement_receipt(
    value: Value,
    identity: &ClaudeDch1QueryIdentity,
) -> Result<ClaudeQueryRetirementReceiptV1, ClaudeConversationHostErrorV1> {
    let receipt: ClaudeQueryRetirementReceiptV1 = serde_json::from_value(value)
        .map_err(|_| ClaudeConversationHostErrorV1::new("retirement_receipt_invalid"))?;
    if receipt.identity != *identity
        || receipt.authority.source != *identity
        || receipt.authority.phase != ClaudeDch1ProviderRetirementPhase::Retired
        || receipt.authority.validate().is_err()
        || !matches!(
            receipt.outcome,
            ClaudeQueryRetirementOutcomeV1::Retired
                | ClaudeQueryRetirementOutcomeV1::AlreadyRetired
        )
    {
        return Err(ClaudeConversationHostErrorV1::new(
            "retirement_receipt_invalid",
        ));
    }
    Ok(receipt)
}

/// The environment the SDK host gives the Claude process and its tool
/// shells: the prepared credential environment plus the Agent's own identity
/// and, when the backend has one, its orchestration home.
fn query_environment(
    mut environment: BTreeMap<String, String>,
    agent_id: &dure_app::AgentIdV1,
    backend_home: Option<&Path>,
) -> BTreeMap<String, String> {
    environment.insert(
        crate::structured_provider_runtime::AGENT_ID_ENVIRONMENT_KEY.into(),
        agent_id.to_string(),
    );
    if let Some(home) = backend_home {
        environment.insert(
            "DURE_ORCHESTRATION_HOME".into(),
            home.to_string_lossy().into_owned(),
        );
    }
    environment
}

async fn connected_host_identity(
    client: &ClaudeDch1Client,
) -> Result<ClaudeDch1HostIdentity, ClaudeConversationHostErrorV1> {
    host_identity_from_snapshot(
        client
            .request("snapshot", json!({}))
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!(
                    "snapshot_host_identity_{}",
                    error.reason()
                ))
            })?,
    )
}

fn host_identity_from_snapshot(
    snapshot: Value,
) -> Result<ClaudeDch1HostIdentity, ClaudeConversationHostErrorV1> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct HostSnapshot {
        host_generation: String,
        host_instance_id: String,
    }

    let snapshot: HostSnapshot = serde_json::from_value(snapshot)
        .map_err(|_| ClaudeConversationHostErrorV1::new("snapshot_host_identity_invalid"))?;
    let identity = ClaudeDch1HostIdentity {
        host_generation: snapshot.host_generation,
        host_instance_id: snapshot.host_instance_id,
    };
    identity
        .validate()
        .map_err(|_| ClaudeConversationHostErrorV1::new("snapshot_host_identity_invalid"))?;
    Ok(identity)
}

/// One Query as its host lists it in a snapshot. Every backend receives
/// `queries[].compactingSinceMs` when present, regardless of event opt-in.
/// The SDK client reads it on attach. This view and older backends ignore it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedQuery {
    identity: ClaudeDch1QueryIdentity,
    state: String,
    pending_interaction_count: u64,
    /// `None` from a host that predates background-work tracking: it can't
    /// say.
    #[serde(default)]
    background_task_count: Option<u64>,
    /// `None` until Claude reports its session.
    #[serde(default)]
    provider_session_id: Option<String>,
    /// Whether it takes a pick of its model and effort without a restart.
    /// A host that predates the pick doesn't say, and takes none.
    #[serde(default)]
    takes_turn_settings: bool,
}

impl ListedQuery {
    /// An exited or failed Query takes no more input. Any other state,
    /// including one a newer host adds, is treated as live so that a running
    /// Claude is never replaced on a guess.
    fn is_live(&self) -> bool {
        !matches!(self.state.as_str(), "exited" | "failed")
    }
}

/// The exact Query in a host snapshot, or `None` when the host no longer
/// lists it: an exited Query leaves the listing once its exit is committed.
fn listed_query(
    snapshot: Value,
    identity: &ClaudeDch1QueryIdentity,
) -> Result<Option<ListedQuery>, ClaudeConversationHostErrorV1> {
    #[derive(Deserialize)]
    struct HostSnapshot {
        queries: Vec<ListedQuery>,
    }

    let snapshot: HostSnapshot = serde_json::from_value(snapshot)
        .map_err(|_| ClaudeConversationHostErrorV1::new("snapshot_invalid"))?;
    Ok(snapshot
        .queries
        .into_iter()
        .find(|query| query.identity == *identity))
}

fn query_activity_from_snapshot(
    snapshot: Value,
    identity: &ClaudeDch1QueryIdentity,
) -> Result<Option<AgentActivityEvidence>, ClaudeConversationHostErrorV1> {
    let Some(query) = listed_query(snapshot, identity)? else {
        return Ok(None);
    };
    let working = match query.state.as_str() {
        "running" => true,
        "waiting_for_input" => false,
        // Starting, exited or failed: the exact stop owns that outcome.
        _ => return Ok(None),
    };
    Ok(Some(AgentActivityEvidence {
        attention_required: query.pending_interaction_count > 0,
        background_work: query
            .background_task_count
            .map(|count| !working && count > 0),
        working,
        input_pending: false,
    }))
}

async fn retirement_status(
    client: &ClaudeDch1Client,
    identity: &ClaudeDch1QueryIdentity,
) -> Result<ClaudeQueryRetirementReceiptV1, ClaudeConversationHostErrorV1> {
    retirement_receipt(
        client
            .request("query_retirement_status", json!({ "identity": identity }))
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("retirement_status_{}", error.reason()))
            })?,
        identity,
    )
}

async fn recover_retirement(
    client: &ClaudeDch1Client,
    identity: &ClaudeDch1QueryIdentity,
    allowed_target: Option<&ClaudeDch1QueryIdentity>,
) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
    let value = client
        .request(
            "recover_query_retirement",
            json!({
                "identity": identity,
                "retirement": { "allowedTarget": allowed_target },
            }),
        )
        .await
        .map_err(|error| {
            ClaudeConversationHostErrorV1::new(format!("recover_retirement_{}", error.reason()))
        })?;
    let receipt: ClaudeQueryRetirementRecoveryReceiptV1 = serde_json::from_value(value)
        .map_err(|_| ClaudeConversationHostErrorV1::new("retirement_recovery_receipt_invalid"))?;
    if receipt.identity != *identity
        || receipt.authority.source != *identity
        || receipt.authority.allowed_target.as_ref() != allowed_target
        || receipt.authority.phase != ClaudeDch1ProviderRetirementPhase::Retired
        || !receipt.replay_committed
        || receipt.authority.validate().is_err()
        || receipt.outcome != ClaudeQueryRetirementRecoveryOutcomeV1::Recovered
    {
        return Err(ClaudeConversationHostErrorV1::new(
            "retirement_recovery_receipt_invalid",
        ));
    }
    Ok(receipt.authority)
}

/// A Query that ended by itself was retired by its host with no successor,
/// so retiring it again for a successor conflicts. When the host's committed
/// retirement still names none, it is retargeted to that successor; any
/// other refusal stands.
async fn retarget_ended_query(
    client: &ClaudeDch1Client,
    identity: &ClaudeDch1QueryIdentity,
    allowed_target: Option<&ClaudeDch1QueryIdentity>,
    error: ClaudeConversationHostErrorV1,
) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
    let Some(target) = allowed_target else {
        return Err(error);
    };
    if error.reason() != "retire_remote_retirement_authority_conflict" {
        return Err(error);
    }
    let current = retirement_status(client, identity).await?;
    if !current.replay_committed
        || current.authority.phase != ClaudeDch1ProviderRetirementPhase::Retired
        || current.authority.allowed_target.is_some()
    {
        return Err(error);
    }
    retarget_retirement(client, &current.authority, target).await
}

async fn retarget_retirement(
    client: &ClaudeDch1Client,
    authority: &ClaudeDch1ProviderRetirementAuthority,
    target: &ClaudeDch1QueryIdentity,
) -> Result<ClaudeDch1ProviderRetirementAuthority, ClaudeConversationHostErrorV1> {
    let value = client
        .request(
            "retarget_query_retirement",
            json!({ "authority": authority, "target": target }),
        )
        .await
        .map_err(|error| {
            ClaudeConversationHostErrorV1::new(format!("retarget_retirement_{}", error.reason()))
        })?;
    let receipt: ClaudeQueryRetirementRetargetReceiptV1 = serde_json::from_value(value)
        .map_err(|_| ClaudeConversationHostErrorV1::new("retarget_retirement_receipt_invalid"))?;
    if receipt.outcome != ClaudeQueryRetirementRetargetOutcomeV1::Retargeted
        || receipt.authority.source != authority.source
        || receipt.authority.allowed_target.as_ref() != Some(target)
        || receipt.authority.source_host != authority.source_host
        || receipt.authority.phase != ClaudeDch1ProviderRetirementPhase::Retired
        || receipt.authority.validate().is_err()
    {
        return Err(ClaudeConversationHostErrorV1::new(
            "retarget_retirement_receipt_invalid",
        ));
    }
    Ok(receipt.authority)
}

/// Claude's state directory for an attachment's account, which holds its
/// transcripts: the account's configured directory, or Claude's default under
/// the attachment's home, as a launch resolves it.
fn claude_state_directory(environment: &BTreeMap<String, String>) -> Option<PathBuf> {
    environment
        .get("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            environment
                .get(crate::person_home::VARIABLE)
                .map(PathBuf::from)
                .or_else(|| std::env::var_os(crate::person_home::VARIABLE).map(PathBuf::from))
                .map(|home| home.join(".claude"))
        })
}

fn exact_directory(path: &Path) -> Result<PathBuf, ClaudeConversationHostErrorV1> {
    if !path.is_absolute() {
        return Err(ClaudeConversationHostErrorV1::new("cwd_invalid"));
    }
    let canonical =
        dunce::canonicalize(path).map_err(|_| ClaudeConversationHostErrorV1::new("cwd_invalid"))?;
    if !canonical.is_dir() {
        return Err(ClaudeConversationHostErrorV1::new("cwd_invalid"));
    }
    Ok(canonical)
}

fn safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

#[cfg(any(test, all(unix, feature = "test-support")))]
mod peer {
    use super::*;
    use crate::agent_conversation::AgentProviderCommands;

    /// A route of `binding`'s Query, the commands it would register and
    /// the host end of the connection. Drop the latter for a host gone.
    pub(super) async fn route_with_peer(
        service: &Arc<crate::timeline_bridge_test_support::ConversationService>,
        binding: &AgentInteractionBindingV1,
        identity: &ClaudeDch1QueryIdentity,
    ) -> (
        Arc<ConversationRoute<crate::SqliteDomainStore>>,
        Arc<dyn AgentProviderCommands>,
        dure_backend_client::local_stream::LocalStream,
    ) {
        let (stream, peer) = crate::fixture_stream::pair().await;
        let (client, _events, _terminal) = ClaudeDch1Client::from_stream(stream, "host-1");
        let bridge = Arc::new(
            ClaudeTimelineBridge::new(
                Arc::clone(service),
                client.clone(),
                binding.interaction_session_id.clone(),
                identity.clone(),
            )
            .unwrap(),
        );
        let route = Arc::new(ConversationRoute {
            host: ConnectedClaudeSdkHost {
                client,
                host_identity: ClaudeDch1HostIdentity {
                    host_generation: "host-1".into(),
                    host_instance_id: "instance-1".into(),
                },
                process_id: 1,
            },
            bridge: Arc::clone(&bridge),
            interaction_session_id: binding.interaction_session_id.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            turn_settings: Mutex::new((None, None)),
            reconcile_lock: AsyncMutex::new(()),
        });
        let commands: Arc<dyn AgentProviderCommands> = bridge;
        (route, commands, peer)
    }

    /// Replay either an empty history or the Query's exit during attachment.
    pub(super) async fn answer_reattach(
        peer: &mut dure_backend_client::local_stream::LocalStream,
        events: &[Value],
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        for sequence in 1_u64.. {
            let mut header = [0; 8];
            peer.read_exact(&mut header).await.unwrap();
            let mut body = vec![0; u32::from_be_bytes(header[4..].try_into().unwrap()) as usize];
            peer.read_exact(&mut body).await.unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            let action = request["action"].as_str().unwrap();
            let result = match action {
                "snapshot" => json!({"hostGeneration": "host-1", "hostInstanceId": "instance-1"}),
                "history_page" => json!({
                    "status": "complete", "offset": 0, "nextOffset": 0, "hasMore": false, "items": []
                }),
                "ack_history" | "ack" => json!({}),
                "replay" => {
                    json!({"events": events, "latestSequence": events.len(), "hasMore": false})
                }
                "pending_snapshot" => {
                    json!({"observedThroughSequence": events.len(), "requests": []})
                }
                action => panic!("unexpected request: {action}"),
            };
            let response = serde_json::to_vec(&json!({
                "hostGeneration": "host-1", "kind": "response", "ok": true,
                "requestSequence": request["requestSequence"], "serverSequence": sequence,
                "result": result,
            }))
            .unwrap();
            peer.write_all(b"DCH1").await.unwrap();
            peer.write_u32(response.len() as u32).await.unwrap();
            peer.write_all(&response).await.unwrap();
            if action == "ack" || (events.is_empty() && action == "pending_snapshot") {
                break;
            }
        }
    }

    #[cfg(all(unix, feature = "test-support"))]
    impl ClaudeConversationHost<crate::SqliteDomainStore> {
        pub(crate) async fn serve_query(
            &self,
            binding: &AgentInteractionBindingV1,
            identity: ClaudeDch1QueryIdentity,
        ) {
            let (route, _, mut peer) = route_with_peer(&self.service, binding, &identity).await;
            self.routes.write().await.insert(identity, route);
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                answer_reattach(&mut peer, &[]).await;
                // Keep the attached query connected for the rest of the test.
                let _ = peer.read_u8().await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::peer::{answer_reattach, route_with_peer};
    use super::*;

    #[test]
    fn query_environment_names_the_agent_for_its_tool_shells() {
        let agent_id = dure_app::AgentIdV1::new("agent-coordinator").unwrap();
        let prepared = BTreeMap::from([("HOME".to_string(), "/home/person".to_string())]);
        assert_eq!(
            query_environment(prepared.clone(), &agent_id, Some(Path::new("/backend"))),
            BTreeMap::from([
                ("DURE_AGENT_ID".to_string(), "agent-coordinator".to_string()),
                (
                    "DURE_ORCHESTRATION_HOME".to_string(),
                    "/backend".to_string()
                ),
                ("HOME".to_string(), "/home/person".to_string()),
            ])
        );
        assert_eq!(
            query_environment(prepared, &agent_id, None).get("DURE_AGENT_ID"),
            Some(&"agent-coordinator".to_string())
        );
    }

    fn authority(
        phase: ClaudeDch1ProviderRetirementPhase,
    ) -> ClaudeDch1ProviderRetirementAuthority {
        ClaudeDch1ProviderRetirementAuthority {
            source: ClaudeDch1QueryIdentity {
                runtime_generation: "runtime-source".into(),
                query_epoch: "query-source".into(),
                relay_id: "relay-source".into(),
            },
            allowed_target: Some(ClaudeDch1QueryIdentity {
                runtime_generation: "runtime-target".into(),
                query_epoch: "query-target".into(),
                relay_id: "relay-target".into(),
            }),
            source_host: ClaudeDch1HostIdentity {
                host_generation: "host-source".into(),
                host_instance_id: "instance-source".into(),
            },
            target_host: (phase != ClaudeDch1ProviderRetirementPhase::Retired).then(|| {
                ClaudeDch1HostIdentity {
                    host_generation: "host-target".into(),
                    host_instance_id: "instance-target".into(),
                }
            }),
            phase,
        }
    }

    #[test]
    fn released_receipt_accepts_monotonic_target_host_discovered_after_a_lost_commit_response() {
        let requested = authority(ClaudeDch1ProviderRetirementPhase::Retired);
        let released = authority(ClaudeDch1ProviderRetirementPhase::Released);
        assert!(valid_released_authority_receipt(&requested, &released));

        let requested = authority(ClaudeDch1ProviderRetirementPhase::TargetBound);
        assert!(valid_released_authority_receipt(&requested, &released));

        let mut wrong_lineage = released.clone();
        wrong_lineage.target_host.as_mut().unwrap().host_instance_id = "other-instance".into();
        assert!(!valid_released_authority_receipt(
            &authority(ClaudeDch1ProviderRetirementPhase::TargetBound),
            &wrong_lineage,
        ));
    }

    #[test]
    fn a_host_snapshot_names_background_work_only_after_the_turn_ended() {
        let identity = ClaudeDch1QueryIdentity {
            runtime_generation: "runtime-1".into(),
            query_epoch: "query-1".into(),
            relay_id: "relay-1".into(),
        };
        let evidence = |state: &str, pending: u64, background: Option<u64>| {
            let mut query = json!({"identity": identity, "state": state,
                "pendingInteractionCount": pending, "providerSessionId": null,
                "replay": {"latestSequence": 3}});
            if let Some(count) = background {
                query["backgroundTaskCount"] = json!(count);
            }
            let other = json!({"identity": {"runtimeGeneration": "runtime-2",
                "queryEpoch": "query-2", "relayId": "relay-2"}, "state": "running",
                "pendingInteractionCount": 0, "backgroundTaskCount": 4});
            query_activity_from_snapshot(
                json!({"hostGeneration": "host", "hostInstanceId": "instance",
                    "state": "ready", "queries": [other, query]}),
                &identity,
            )
            .unwrap()
        };
        let activity = |state: &str, pending: u64, background: Option<u64>| {
            evidence(state, pending, background).and_then(AgentActivityEvidence::busy_reason)
        };
        use crate::activity::AgentBusyReason as Reason;

        assert_eq!(
            activity("waiting_for_input", 0, Some(2)),
            Some(Reason::BackgroundWork)
        );
        assert_eq!(activity("waiting_for_input", 0, Some(0)), None);
        assert_eq!(activity("running", 0, Some(2)), Some(Reason::Working));
        assert_eq!(
            activity("running", 1, Some(2)),
            Some(Reason::AttentionRequired)
        );
        assert_eq!(
            activity("waiting_for_input", 0, None),
            None,
            "a host without the fact reports no background work"
        );
        // ...and says nothing about it, where one that has the fact says none.
        let background_work = |background| {
            evidence("waiting_for_input", 0, background).map(|evidence| evidence.background_work)
        };
        assert_eq!(background_work(None), Some(None));
        assert_eq!(background_work(Some(0)), Some(Some(false)));
        assert_eq!(background_work(Some(2)), Some(Some(true)));
        assert_eq!(activity("exited", 0, Some(2)), None);
        assert_eq!(
            query_activity_from_snapshot(json!({"queries": []}), &identity).unwrap(),
            None
        );
        assert!(query_activity_from_snapshot(json!({}), &identity).is_err());
    }

    fn query_of(binding: &AgentInteractionBindingV1) -> ClaudeDch1QueryIdentity {
        ClaudeDch1QueryIdentity {
            runtime_generation: binding.runtime.runtime_generation.clone(),
            query_epoch: binding.runtime.provider_epoch.clone(),
            relay_id: "relay-1".into(),
        }
    }

    tokio::task_local! {
        pub(super) static BINDING_READ: Arc<tokio::sync::Barrier>;
    }

    async fn reattachment(
        root: &Path,
        service: &Arc<crate::timeline_bridge_test_support::ConversationService>,
        binding: &AgentInteractionBindingV1,
        route: &Arc<ConversationRoute<crate::SqliteDomainStore>>,
    ) -> (
        ClaudeConversationHost<crate::SqliteDomainStore>,
        ClaudeConversationAttachmentV1,
    ) {
        let identity = route.bridge.identity();
        let executable = crate::fixture_programs::never_started(root);
        let configuration = ClaudeSdkHostSupervisorConfiguration::new(
            &executable,
            &executable,
            root,
            root,
            "host-1",
            Vec::new(),
        )
        .unwrap();
        let host = ClaudeConversationHost::new(
            configuration,
            "client-1",
            Arc::clone(service),
            Arc::default(),
        )
        .unwrap();
        host.routes
            .write()
            .await
            .insert(identity.clone(), Arc::clone(route));
        let attachment = ClaudeConversationAttachmentV1 {
            binding: binding.clone(),
            cwd: root.to_owned(),
            environment: BTreeMap::new(),
            launch_settings: Map::new(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            process: None,
            relay_id: identity.relay_id.clone(),
            replacement_authority: None,
            conversation_observer: None,
        };
        (host, attachment)
    }

    #[test]
    fn replay_retry_delay_grows_exponentially_to_cap() {
        for (failures, seconds) in [
            (1, 1),
            (2, 2),
            (3, 4),
            (4, 8),
            (5, 16),
            (6, 32),
            (7, 60),
            (8, 60),
            (u32::MAX, 60),
        ] {
            assert_eq!(replay_retry_delay(failures).as_secs(), seconds);
        }
    }

    #[tokio::test]
    async fn failed_replay_backs_off_with_growing_pauses_and_resets_after_success() {
        use crate::claude_sdk_host_client::{ClaudeDch1EventFrame, encode_frame, read_frame};
        use crate::timeline_bridge_test_support::conversation_with_reference;
        use tokio::io::AsyncWriteExt;
        use tokio::time::{Duration, advance, pause, resume, timeout};

        let (home, service, binding) = conversation_with_reference("claude", None).await;
        let identity = query_of(&binding);
        let (route, _, peer) = route_with_peer(&service, &binding, &identity).await;
        let (host, _) = reattachment(home.path(), &service, &binding, &route).await;
        let (tx, events) = broadcast::channel(4);
        spawn_event_router(
            Arc::downgrade(&host.routes),
            Arc::downgrade(&host.runtime_registry),
            Arc::downgrade(&service),
            events,
            None,
        );
        let (mut reader, mut writer) = peer.into_split();
        let mut sequence = 0;
        // A gap requests a replay immediately. An incomplete page then
        // forces the router to retry even though no further push arrives.
        for delays in [&[1_u64, 2, 4][..], &[1][..]] {
            tx.send(ClaudeDch1EventFrame {
                identity: identity.clone(),
                event: serde_json::from_value(json!({"sequence":2, "kind":"turn_completed",
                    "payload":{"clientMessageId":"first"}}))
                .unwrap(),
            })
            .unwrap();
            let mut delays = delays.iter();
            loop {
                let request = timeout(Duration::from_secs(5), read_frame(&mut reader))
                    .await
                    .unwrap()
                    .unwrap();
                let action = request["action"].as_str().unwrap();
                let delay = if action == "replay" {
                    delays.next()
                } else {
                    None
                };
                let result = match action {
                    "ack_history" => json!({}),
                    "replay" => {
                        json!({"events":[], "latestSequence": u64::from(delay.is_some()), "hasMore":false})
                    }
                    "pending_snapshot" => json!({"observedThroughSequence":0, "requests":[]}),
                    _ => panic!("unexpected command {action}"),
                };
                sequence += 1;
                if delay.is_some() {
                    pause();
                }
                writer
                    .write_all(
                        &encode_frame(json!({
                            "hostGeneration":"host-1","kind":"response","ok":true,
                            "requestSequence":request["requestSequence"],"serverSequence":sequence,
                            "result":result,
                        }))
                        .unwrap(),
                    )
                    .await
                    .unwrap();
                if let Some(&seconds) = delay {
                    // The router drops this lock as it records the failure.
                    // Keep the clock stopped while the socket response arrives.
                    while route.reconcile_lock.try_lock().is_err() {
                        tokio::task::yield_now().await;
                    }
                    advance(Duration::from_millis(seconds * 1000 - 10)).await;
                    tokio::task::yield_now().await;
                    assert!(
                        route.reconcile_lock.try_lock().is_ok(),
                        "retried before {seconds}s"
                    );
                    advance(Duration::from_millis(11)).await;
                    tokio::task::yield_now().await;
                    assert!(
                        route.reconcile_lock.try_lock().is_err(),
                        "missed retry at {seconds}s"
                    );
                    resume();
                }
                if action == "pending_snapshot" {
                    drop(route.reconcile_lock.lock().await);
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn a_failed_final_push_replays_without_another_event_or_prompt() {
        use crate::claude_sdk_host_client::{ClaudeDch1EventFrame, encode_frame, read_frame};
        use crate::timeline_bridge_test_support::{
            conversation_with_reference, leave_a_turn_running, newest_page, told_activity,
        };
        use tokio::io::AsyncWriteExt;

        let (home, service, binding) = conversation_with_reference("claude", None).await;
        leave_a_turn_running(&service, &binding, "first").await;
        let db = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(home.path().join("domain.sqlite")),
        )
        .await
        .unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_end BEFORE INSERT ON agent_timeline_rows
            WHEN NEW.lifecycle_state = 'turn_completed' BEGIN SELECT RAISE(ABORT, 'busy'); END",
        )
        .execute(&db)
        .await
        .unwrap();

        let identity = query_of(&binding);
        let (route, _, peer) = route_with_peer(&service, &binding, &identity).await;
        let (host, _) = reattachment(home.path(), &service, &binding, &route).await;
        let (tx, events) = broadcast::channel(4);
        spawn_event_router(
            Arc::downgrade(&host.routes),
            Arc::downgrade(&host.runtime_registry),
            Arc::downgrade(&service),
            events,
            None,
        );
        let end = json!({"sequence":2,"kind":"turn_completed",
            "payload":{"clientMessageId":"first-lost-message"}});
        let mut changes = service.subscribe();
        tx.send(ClaudeDch1EventFrame {
            identity,
            event: serde_json::from_value(end.clone()).unwrap(),
        })
        .unwrap();

        // The host is now idle. Only replay can supply the missed boundary.
        let (mut reader, mut writer) = peer.into_split();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            for sequence in 1.. {
                let request = read_frame(&mut reader).await.unwrap();
                let action = request["action"].as_str().unwrap();
                let result = match action {
                    "ack_history" | "ack" => json!({}),
                    "replay" => {
                        assert_eq!(request["payload"]["afterSequence"], 1);
                        let page = newest_page(&service, &binding).await;
                        assert!(page.active_turn.is_some());
                        assert_eq!(told_activity(&page)["attention"], "none");
                        sqlx::query("DROP TRIGGER fail_end")
                            .execute(&db)
                            .await
                            .unwrap();
                        json!({"events":[end],"latestSequence":2,"hasMore":false})
                    }
                    "pending_snapshot" => json!({"observedThroughSequence":2,"requests":[]}),
                    _ => panic!("unexpected provider command: {action}"),
                };
                writer
                    .write_all(
                        &encode_frame(json!({
                            "hostGeneration":"host-1","kind":"response","ok":true,
                            "requestSequence":request["requestSequence"],"serverSequence":sequence,
                            "result":result,
                        }))
                        .unwrap(),
                    )
                    .await
                    .unwrap();
                if action == "pending_snapshot" {
                    break;
                }
            }
            changes.recv().await.unwrap();
        })
        .await
        .expect("the last event must be retried even when the Query goes silent");
        assert!(newest_page(&service, &binding).await.active_turn.is_none());
    }

    #[tokio::test]
    async fn claude_reattach_recovers_abandoned_queued_starts_only_when_idle() {
        use crate::timeline_bridge_test_support::{
            abandon_queued_start, conversation_with_reference, newest_page,
        };
        for count in [1, 4] {
            for state in ["waiting_for_input", "running"] {
                let (home, service, binding) = conversation_with_reference("claude", None).await;
                abandon_queued_start(&home.path().join("domain.sqlite"), &binding, count).await;
                let identity = query_of(&binding);
                let (route, _, mut peer) = route_with_peer(&service, &binding, &identity).await;
                route
                    .bridge
                    .validate_attached_snapshot(
                        &json!({"queries": [{"identity":identity, "state":state}]}),
                    )
                    .unwrap();
                let (host, attachment) =
                    reattachment(home.path(), &service, &binding, &route).await;
                let attaching = host.attach(attachment);
                tokio::pin!(attaching);
                tokio::select! {
                    result = &mut attaching => result,
                    _ = answer_reattach(&mut peer, &[]) => attaching.await,
                }
                .unwrap();
                let page = newest_page(&service, &binding).await;
                let idle = state == "waiting_for_input";
                assert_eq!(page.active_turn.is_none(), idle);
                let waiting: Vec<_> = page
                    .queued_inputs
                    .inputs
                    .iter()
                    .map(|item| item.client_message_id.as_str())
                    .collect();
                let expected = match (idle, count) {
                    (false, _) => vec![],
                    (true, 1) => vec!["client-delivery-1-queued"],
                    _ => vec![
                        "client-delivery-2-queued",
                        "client-delivery-3-queued",
                        "client-delivery-4-queued",
                    ],
                };
                assert_eq!(waiting, expected);
            }
        }
    }

    #[tokio::test]
    async fn claude_reattach_recovers_an_abandoned_background_steer() {
        use crate::timeline_bridge_test_support::{
            abandon_inputs, assert_background_recovered, conversation_with_reference,
        };

        let (home, service, binding) = conversation_with_reference("claude", None).await;
        abandon_inputs(&home.path().join("domain.sqlite"), &binding).await;
        let identity = query_of(&binding);
        let (route, _, mut peer) = route_with_peer(&service, &binding, &identity).await;
        let (host, attachment) = reattachment(home.path(), &service, &binding, &route).await;
        let attaching = host.attach(attachment);
        tokio::pin!(attaching);
        tokio::select! {
            result = &mut attaching => result,
            _ = answer_reattach(&mut peer, &[]) => attaching.await,
        }
        .unwrap();
        assert!(host.runtime_registry.for_stop(&binding).is_ok());
        assert_background_recovered(&service, &binding).await;
    }

    #[tokio::test]
    async fn claude_recovery_store_failure_leaves_the_query_for_the_next_attach() {
        use crate::timeline_bridge_test_support::{
            abandon_inputs, assert_background_recovered, conversation_with_reference,
        };
        let (home, service, binding) = conversation_with_reference("claude", None).await;
        let path = home.path().join("domain.sqlite");
        abandon_inputs(&path, &binding).await;
        let db = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(path),
        )
        .await
        .unwrap();
        sqlx::query("CREATE TRIGGER fail_recovery BEFORE UPDATE ON agent_turn_effects BEGIN SELECT RAISE(ABORT, 'store unavailable'); END")
            .execute(&db).await.unwrap();

        let identity = query_of(&binding);
        let (route, _, mut peer) = route_with_peer(&service, &binding, &identity).await;
        let (host, attachment) = reattachment(home.path(), &service, &binding, &route).await;
        let error = host
            .register_route(&binding, &identity, &route)
            .await
            .unwrap_err();
        assert_eq!(
            error.attach_effect(),
            &ClaudeConversationAttachEffectV1::Unknown
        );
        assert!(host.runtime_registry.for_stop(&binding).is_err());
        assert!(Arc::ptr_eq(&host.routes.read().await[&identity], &route));

        sqlx::query("DROP TRIGGER fail_recovery")
            .execute(&db)
            .await
            .unwrap();
        let retry = host.attach(attachment);
        tokio::pin!(retry);
        tokio::select! {
            result = &mut retry => result,
            _ = answer_reattach(&mut peer, &[]) => retry.await,
        }
        .unwrap();
        assert!(host.runtime_registry.for_stop(&binding).is_ok());
        assert_background_recovered(&service, &binding).await;
    }

    #[tokio::test]
    async fn an_exit_replayed_during_attach_leaves_no_route_or_commands() {
        use crate::timeline_bridge_test_support::conversation_with_reference;

        let (home, service, binding) = conversation_with_reference("claude", None).await;
        let identity = query_of(&binding);
        let (route, _, mut peer) = route_with_peer(&service, &binding, &identity).await;
        let (host, attachment) = reattachment(home.path(), &service, &binding, &route).await;
        let exit = [json!({
            "sequence": 1,
            "kind": "query_exited",
            "payload": { "code": 0, "signal": null }
        })];
        let attaching = host.attach(attachment);
        tokio::pin!(attaching);
        let result = tokio::select! {
            result = &mut attaching => result,
            _ = answer_reattach(&mut peer, &exit) => attaching.await,
        };

        assert!(route.bridge.query_exited());
        assert_eq!(
            result.unwrap_err().attach_effect(),
            &ClaudeConversationAttachEffectV1::Unknown
        );
        assert!(!host.routes.read().await.contains_key(&identity));
        assert!(host.runtime_registry.for_stop(&binding).is_err());
    }

    #[tokio::test]
    async fn a_host_retired_while_attach_reads_the_binding_leaves_no_commands() {
        use crate::timeline_bridge_test_support::conversation_with_reference;

        let (home, service, binding) = conversation_with_reference("claude", None).await;
        let identity = query_of(&binding);
        let (route, _, mut peer) = route_with_peer(&service, &binding, &identity).await;
        let (host, attachment) = reattachment(home.path(), &service, &binding, &route).await;
        let registry = &host.runtime_registry;
        let pause = Arc::new(tokio::sync::Barrier::new(2));
        let attaching = BINDING_READ.scope(Arc::clone(&pause), host.attach(attachment.clone()));
        tokio::pin!(attaching);
        tokio::select! {
            result = &mut attaching => panic!("attach ended before the binding read: {result:?}"),
            _ = async {
                answer_reattach(&mut peer, &[]).await;
                pause.wait().await;
            } => {}
        }
        drop(peer);
        host.retire_routes(&route.host.host_identity).await.unwrap();
        let (result, _) = tokio::join!(attaching, pause.wait());

        assert!(!host.routes.read().await.contains_key(&identity));
        assert!(
            registry.for_stop(&binding).is_err(),
            "stale commands: {result:?}"
        );
        assert_eq!(
            result.unwrap_err().attach_effect(),
            &ClaudeConversationAttachEffectV1::Unknown
        );

        // A fresh connection can attach the same Query immediately.
        let (current, commands, mut peer) = route_with_peer(&service, &binding, &identity).await;
        host.routes
            .write()
            .await
            .insert(identity.clone(), Arc::clone(&current));
        let retry = host.attach(attachment);
        tokio::pin!(retry);
        tokio::select! {
            result = &mut retry => result,
            _ = answer_reattach(&mut peer, &[]) => retry.await,
        }
        .unwrap();
        assert!(Arc::ptr_eq(
            &registry.for_stop(&binding).unwrap(),
            &commands
        ));

        // An older attachment finishing late cannot overwrite its successor.
        assert!(
            host.register_route(&binding, &identity, &route)
                .await
                .is_err()
        );
        assert!(Arc::ptr_eq(&host.routes.read().await[&identity], &current));
        assert!(Arc::ptr_eq(
            &registry.for_stop(&binding).unwrap(),
            &commands
        ));
    }

    #[tokio::test]
    async fn a_closed_host_connection_retires_its_routes_and_invalidates_runtime() {
        use crate::agent_conversation::AgentConversationNotificationKindV1;
        use crate::timeline_bridge_test_support::conversation_with_reference;

        let (home, service, binding) = conversation_with_reference("claude", None).await;
        let identity = query_of(&binding);
        let (stream1, peer1) = crate::fixture_stream::pair().await;
        let (client1, events1, terminal1) = ClaudeDch1Client::from_stream(stream1, "host-1");
        let connection_id_1 = client1.connection_id();
        let bridge1 = Arc::new(
            ClaudeTimelineBridge::new(
                Arc::clone(&service),
                client1.clone(),
                binding.interaction_session_id.clone(),
                identity.clone(),
            )
            .unwrap(),
        );
        let host_identity_1 = ClaudeDch1HostIdentity {
            host_generation: "host-1".into(),
            host_instance_id: "instance-1".into(),
        };
        let route1 = Arc::new(ConversationRoute {
            host: ConnectedClaudeSdkHost {
                client: client1,
                host_identity: host_identity_1.clone(),
                process_id: 1,
            },
            bridge: Arc::clone(&bridge1),
            interaction_session_id: binding.interaction_session_id.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            turn_settings: Mutex::new((None, None)),
            reconcile_lock: AsyncMutex::new(()),
        });
        let (host, _) = reattachment(home.path(), &service, &binding, &route1).await;
        host.runtime_registry
            .register(binding.clone(), bridge1)
            .unwrap();

        let other_identity = ClaudeDch1QueryIdentity {
            runtime_generation: "other-generation".into(),
            query_epoch: "other-epoch".into(),
            relay_id: "relay-2".into(),
        };
        let (stream2, _peer2) = crate::fixture_stream::pair().await;
        let (client2, _events2, _terminal2) = ClaudeDch1Client::from_stream(stream2, "host-1");
        let other_binding = AgentInteractionBindingV1 {
            interaction_session_id: AgentInteractionSessionIdV1::new("other-session").unwrap(),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: other_identity.runtime_generation.clone(),
                provider_epoch: other_identity.query_epoch.clone(),
            },
            ..binding.clone()
        };
        let other_bridge = Arc::new(
            ClaudeTimelineBridge::new(
                Arc::clone(&service),
                client2.clone(),
                other_binding.interaction_session_id.clone(),
                other_identity.clone(),
            )
            .unwrap(),
        );
        // Same host identity on a newer connection: closing the older
        // connection must not evict routes attached on the reconnected client.
        let other_route = Arc::new(ConversationRoute {
            host: ConnectedClaudeSdkHost {
                client: client2,
                host_identity: host_identity_1.clone(),
                process_id: 1,
            },
            bridge: Arc::clone(&other_bridge),
            interaction_session_id: other_binding.interaction_session_id.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            turn_settings: Mutex::new((None, None)),
            reconcile_lock: AsyncMutex::new(()),
        });
        host.routes
            .write()
            .await
            .insert(other_identity.clone(), other_route);
        host.runtime_registry
            .register(other_binding.clone(), other_bridge)
            .unwrap();

        let mut changes = service.subscribe();
        spawn_event_router(
            Arc::downgrade(&host.routes),
            Arc::downgrade(&host.runtime_registry),
            Arc::downgrade(&service),
            events1,
            Some((host_identity_1, connection_id_1, terminal1)),
        );
        drop(peer1);

        let notice = tokio::time::timeout(std::time::Duration::from_secs(5), changes.recv())
            .await
            .expect("closing the host connection must invalidate its conversations")
            .unwrap();
        assert_eq!(
            notice.interaction_session_id,
            binding.interaction_session_id
        );
        assert!(
            notice
                .kinds
                .contains(&AgentConversationNotificationKindV1::Runtime)
        );
        assert!(!host.routes.read().await.contains_key(&identity));
        assert!(host.runtime_registry.for_stop(&binding).is_err());
        assert!(host.routes.read().await.contains_key(&other_identity));
        assert!(host.runtime_registry.for_stop(&other_binding).is_ok());
    }

    /// Even when the route has already left the map, retiring an exited
    /// Query removes its commands and tells readers the runtime changed (#3633).
    #[tokio::test]
    async fn an_exited_route_that_already_left_still_takes_its_commands_out() {
        use crate::agent_conversation::AgentConversationNotificationKindV1;
        use crate::timeline_bridge_test_support::conversation_fixture;

        let (_home, service, binding) = conversation_fixture("claude", "session-1").await;
        let identity = query_of(&binding);
        let (route, commands, _) = route_with_peer(&service, &binding, &identity).await;
        let routes = RwLock::new(RouteMap::new());
        let registry = AgentConversationRuntimeRegistry::default();
        registry.register(binding.clone(), commands).unwrap();
        let mut told = service.subscribe();

        retire_exited_route(&routes, &registry, &service, &identity, &route).await;

        assert!(
            registry.for_stop(&binding).is_err(),
            "an ended Query's commands stayed registered"
        );
        assert!(
            told.try_recv().is_ok_and(|notification| notification
                .kinds
                .contains(&AgentConversationNotificationKindV1::Runtime)),
            "readers were not told that the runtime changed"
        );
    }

    /// The other side of the fence: a route another attachment of the Query
    /// holds, and the commands it registered, are not this route's to take.
    #[tokio::test]
    async fn an_exited_route_leaves_another_attachments_route_and_commands() {
        use crate::timeline_bridge_test_support::conversation_fixture;

        let (_home, service, binding) = conversation_fixture("claude", "session-1").await;
        let identity = query_of(&binding);
        let (exited, _, _) = route_with_peer(&service, &binding, &identity).await;
        let (current, commands, _) = route_with_peer(&service, &binding, &identity).await;
        let routes = RwLock::new(RouteMap::from([(identity.clone(), Arc::clone(&current))]));
        let registry = AgentConversationRuntimeRegistry::default();
        registry.register(binding.clone(), commands).unwrap();
        let mut told = service.subscribe();

        retire_exited_route(&routes, &registry, &service, &identity, &exited).await;

        assert!(
            routes
                .read()
                .await
                .get(&identity)
                .is_some_and(|held| Arc::ptr_eq(held, &current))
        );
        assert!(registry.for_stop(&binding).is_ok());
        assert!(told.try_recv().is_err());
    }

    #[test]
    fn a_host_that_predates_the_pick_lists_no_query_that_takes_one() {
        let identity = ClaudeDch1QueryIdentity {
            runtime_generation: "runtime-1".into(),
            query_epoch: "query-1".into(),
            relay_id: "relay-1".into(),
        };
        let takes = |state: &str, said: Option<bool>| {
            let mut query = json!({"identity": identity, "state": state,
                "pendingInteractionCount": 0, "providerSessionId": null});
            if let Some(said) = said {
                query["takesTurnSettings"] = json!(said);
            }
            lists_query_that_takes_turn_settings(json!({"queries": [query]}), &identity)
        };

        assert!(takes("waiting_for_input", Some(true)));
        assert!(takes("running", Some(true)));
        assert!(!takes("waiting_for_input", Some(false)));
        assert!(!takes("waiting_for_input", None));
        assert!(!takes("exited", Some(true)));
    }
}
