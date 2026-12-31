//! The person's answer to long-conversation resume menus on this computer.
//! The Host identifies the menu and admits the answer, including on a
//! restart with neither desktop nor phone connected.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentRuntimeBindingAuthorityV1};
use dure_app_sqlite::NativeTerminalAgentV1;
use hmux_client::{LocalSessionCatalog, ResumeChoice, TerminalSurfaceAttachment};
use hmux_session_protocol::AgentInputReason;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_runtime_native_io::{ANSWER_TIMEOUT, authority_fence};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::host_pass::{HostReader, HostReading};
use crate::{
    BackendDispatchError, BackendRequest, ControlPlaneError, ServiceState, private_record,
};

pub(super) use dure_backend_client::RESUME_CHOICE_CAPABILITY as CAPABILITY;
pub(super) const GET: &str = "agent_runtime.resume_choice.get";
pub(super) const SET: &str = "agent_runtime.resume_choice.set";
pub(super) const ANSWER: &str = "agent_runtime.resume_choice.answer";
const FILE: &str = "resume-choice-v1.json";
const INVALID: &str = "agent_runtime_native_request_invalid";
const UNAVAILABLE: &str = "backend_operation_unavailable";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Preference {
    Ask,
    #[serde(untagged)]
    Answer(ResumeChoice),
}

/// Read through the same private record after an update or a change made
/// by a phone. An unreadable or newer record never authorizes input.
fn read(root: &Path) -> Result<Preference, ControlPlaneError> {
    match private_record::read(&root.join(FILE))? {
        None => Ok(Preference::Ask),
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| ControlPlaneError::Invalid("invalid resume choice")),
    }
}

fn root(state: &ServiceState) -> Result<&Path, BackendDispatchError> {
    // Only apply or offer a preference where the app can also clear it.
    if !crate::control_plane_capabilities()
        .iter()
        .any(|name| name == dure_backend_client::APP_ANSWERS_CAPABILITY)
    {
        return Err(UNAVAILABLE.into());
    }
    state
        .canonical_descriptor_path
        .parent()
        .ok_or_else(|| UNAVAILABLE.into())
}

fn save(
    state: &ServiceState,
    choice: Preference,
    expected: Option<Preference>,
) -> Result<(), BackendDispatchError> {
    let root = root(state)?;
    let changed = crate::service_lifecycle::with_descriptor_transition(root, |_| {
        if !state.is_mutation_authority() {
            return Err(ControlPlaneError::Invalid("backend authority changed"));
        }
        if let Some(expected) = expected
            && expected != read(root)?
        {
            return Ok(false);
        }
        private_record::write(&root.join(FILE), &choice)?;
        Ok(true)
    })
    .map_err(|_| UNAVAILABLE)?;
    changed
        .then_some(())
        .ok_or_else(|| "agent_runtime_native_changed".into())
}

/// Only after a confirmed answer on the person's own route.
pub(super) fn remember(
    state: &ServiceState,
    choice: ResumeChoice,
) -> Result<(), BackendDispatchError> {
    save(state, Preference::Answer(choice), None)
}

pub(super) fn settings(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Change {
        schema_version: u16,
        choice: Preference,
        expected_choice: Option<Preference>,
    }
    let choice = match request.operation.as_str() {
        GET if request.body == json!({"schemaVersion": 1}) => {
            read(root(state)?).map_err(|_| UNAVAILABLE)?
        }
        SET => {
            let change: Change =
                serde_json::from_value(request.body.clone()).map_err(|_| INVALID)?;
            if change.schema_version != 1 {
                return Err(INVALID.into());
            }
            save(state, change.choice, change.expected_choice)?;
            change.choice
        }
        _ => return Err(INVALID.into()),
    };
    Ok(json!({"schemaVersion": 1, "choice": choice}))
}

/// One attempt per attention, including an unconfirmed write. Only the
/// confirmed answer appears in Work, and only for that terminal generation.
#[derive(Default)]
pub(super) struct Menus(Mutex<BTreeMap<AgentIdV1, Menu>>);

struct Menu {
    epoch: String,
    attention: String,
    turns: u64,
    dismissed: bool,
    written: Option<ResumeChoice>,
}

impl Menu {
    fn notice(&self) -> Option<ResumeChoice> {
        self.written.filter(|_| self.dismissed)
    }
}

impl Menus {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<AgentIdV1, Menu>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn notice(&self, id: &AgentIdV1, epoch: &str) -> Option<ResumeChoice> {
        self.lock()
            .get(id)
            .filter(|menu| menu.epoch == epoch)?
            .notice()
    }

    // No resume menu left. Show the receipt only until the next prompt
    // or turn, even if that entire turn fell between two Host readings.
    fn after_menu(&self, id: &AgentIdV1, epoch: &str, idle_at: Option<u64>) -> bool {
        let mut menus = self.lock();
        let Some(menu) = menus.get_mut(id).filter(|menu| menu.epoch == epoch) else {
            return false;
        };
        let before = menu.notice();
        if idle_at == Some(menu.turns) {
            menu.dismissed = true;
            before != menu.notice()
        } else {
            menus.remove(id);
            before.is_some()
        }
    }

    pub(super) fn sent(&self, state: &ServiceState, id: &AgentIdV1, epoch: &str) {
        if self.after_menu(id, epoch, None) {
            state.agent_runtime_changes.announce(id);
        }
    }

    fn first(&self, id: &AgentIdV1, epoch: &str, attention: &str, turns: u64) -> bool {
        let mut menus = self.lock();
        if menus
            .get(id)
            .is_some_and(|menu| menu.epoch == epoch && menu.attention == attention)
        {
            return false;
        }
        menus.insert(
            id.clone(),
            Menu {
                epoch: epoch.into(),
                attention: attention.into(),
                turns,
                dismissed: false,
                written: None,
            },
        );
        true
    }
}

pub(crate) struct Reader {
    backend: Weak<ServiceState>,
    listed: BTreeSet<AgentIdV1>,
}

impl Reader {
    pub(crate) fn new(state: &Arc<ServiceState>) -> Self {
        Self {
            backend: Arc::downgrade(state),
            listed: BTreeSet::new(),
        }
    }
}

impl HostReader for Reader {
    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        if agent.provider_id.as_str() != "claude" {
            return false;
        }
        self.listed.insert(agent.agent_id.clone());
        authority.is_some()
    }

    fn reads_host_changes(&self) -> bool {
        true
    }

    fn read(&mut self, state: &ServiceState, reading: &HostReading) {
        let id = &reading.agent_id;
        let turns = reading.runtime.turn_completed_count();
        let Some(attention) = reading.runtime.input_wait(AgentInputReason::ResumeChoice) else {
            // During a repaint the same question may briefly look like
            // a generic dialog. It still waits for a person.
            if reading.runtime.attention
                == crate::hmux_session_inspection::AgentRuntimeAttention::InputRequired
            {
                return;
            }
            let idle = !reading.runtime.is_turn_running()
                && reading.runtime.attention
                    == crate::hmux_session_inspection::AgentRuntimeAttention::None
                && reading.runtime.lifecycle
                    == crate::hmux_session_inspection::AgentRuntimeLifecycle::Running;
            if state
                .resume_choices
                .after_menu(id, reading.terminal_epoch(), idle.then_some(turns))
            {
                state.agent_runtime_changes.announce(id);
            }
            return;
        };
        if state.resume_choices.lock().get(id).is_some_and(|menu| {
            menu.epoch == reading.terminal_epoch() && menu.attention == attention
        }) {
            return;
        }
        let Some(Preference::Answer(choice)) = root(state).ok().and_then(|path| read(path).ok())
        else {
            return;
        };
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        let authority = reading.authority.clone();
        let attention = attention.to_owned();
        tokio::spawn(async move { resume(backend, authority, attention, turns, choice).await });
    }

    fn finish(&mut self, complete: bool) {
        if complete && let Some(state) = self.backend.upgrade() {
            state
                .resume_choices
                .lock()
                .retain(|id, _| self.listed.contains(id));
        }
        self.listed.clear();
    }
}

async fn resume(
    state: Arc<ServiceState>,
    authority: AgentCheckpointBindingAuthorityV1,
    attention: String,
    turns: u64,
    choice: ResumeChoice,
) {
    let id = &authority.binding.agent_id;
    let _guard = state.agent_operations.acquire(id).await;
    let Ok(AgentRuntimeObservedV1::Stable {
        selection,
        authority: current,
    }) = read_locked(&state, id).await
    else {
        return;
    };
    if selection.provider_id.as_str() != "claude"
        || !matches!(*current, AgentRuntimeBindingAuthorityV1::NativeCli { authority: selected } if selected == authority)
    {
        return;
    }
    let Ok(fence) = authority_fence(&authority) else {
        return;
    };
    let worker = Arc::clone(&state);
    let agent = id.clone();
    let target = attention.clone();
    let written = tokio::task::spawn_blocking(move || {
        let catalog = LocalSessionCatalog::new(&worker.hmux_identity.discovery_root);
        TerminalSurfaceAttachment::answer_local_resume(
            &catalog,
            &fence,
            &target,
            choice,
            ANSWER_TIMEOUT,
            || {
                worker.is_mutation_authority()
                    && root(&worker).ok().and_then(|root| read(root).ok())
                        == Some(Preference::Answer(choice))
                    && worker
                        .resume_choices
                        .first(&agent, &fence.terminal_epoch, &target, turns)
            },
        )
        .is_ok()
    })
    .await;
    if matches!(written, Ok(true))
        && let Some(menu) = state.resume_choices.lock().get_mut(id)
        && menu.epoch == authority.terminal_epoch
        && menu.attention == attention
    {
        menu.written = Some(choice);
        if menu.dismissed {
            state.agent_runtime_changes.announce(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service_fixture::{
        goal_runtime_fixture, request_over_test_connection, test_request,
    };

    #[tokio::test]
    async fn only_a_verified_app_changes_the_computers_resume_choice() {
        let (_root, state) = goal_runtime_fixture().await;
        let state = Arc::new(state);
        let request = async |operation: &str, body: Value| {
            request_over_test_connection(state.clone(), operation, CAPABILITY, body).await
        };
        let get =
            async || request(GET, json!({"schemaVersion": 1})).await["result"]["choice"].clone();
        assert_eq!(get().await, "ask");
        let full = json!({"schemaVersion":1, "choice":"full", "expectedChoice":"ask"});
        for operation in [SET, ANSWER] {
            let raw = test_request(&state, operation, &[CAPABILITY], full.clone());
            let raw: BackendRequest = serde_json::from_value(raw).unwrap();
            assert_eq!(
                crate::dispatch(&state, &raw).await.unwrap_err().code,
                "backend_operation_unavailable"
            );
        }
        assert_eq!(get().await, "ask");
        state.storage_inspection.set_test_allow_desktop_caller(true);
        state
            .storage_inspection
            .set_test_signed_desktop_caller(true);
        assert_eq!(request(SET, full).await["result"]["choice"], "full");
        assert_eq!(get().await, "full");
        assert_eq!(
            request(
                SET,
                json!({"schemaVersion":1,"choice":"summary","expectedChoice":"ask"})
            )
            .await["error"]["code"],
            "agent_runtime_native_changed"
        );
        for choice in [json!("never"), json!(null), json!(3)] {
            assert_eq!(
                request(SET, json!({"schemaVersion":1,"choice":choice})).await["error"]["code"],
                INVALID
            );
        }
        assert_eq!(get().await, "full");
        remember(&state, ResumeChoice::Summary).unwrap();
        assert_eq!(get().await, "summary");
        assert_eq!(
            request(SET, json!({"schemaVersion":1,"choice":"ask"})).await["result"]["choice"],
            "ask"
        );
        assert_eq!(get().await, "ask");
        private_record::write_bytes(&root(&state).unwrap().join(FILE), b"unknown").unwrap();
        assert!(read(root(&state).unwrap()).is_err());
    }

    #[test]
    fn the_same_menu_is_not_retried_and_the_notice_stays_with_its_generation() {
        let menus = Menus::default();
        let id = AgentIdV1::new("test-agent").unwrap();
        assert!(menus.first(&id, "epoch", "menu", 1));
        assert!(!menus.first(&id, "epoch", "menu", 1));
        assert!(!menus.after_menu(&id, "epoch", Some(1)));
        assert_eq!(menus.notice(&id, "epoch"), None, "unconfirmed answer");
        assert!(menus.first(&id, "epoch", "other", 1));
        menus.lock().get_mut(&id).unwrap().written = Some(ResumeChoice::Full);
        assert_eq!(menus.notice(&id, "epoch"), None, "menu still open");
        assert!(menus.after_menu(&id, "epoch", Some(1)));
        assert_eq!(menus.notice(&id, "epoch"), Some(ResumeChoice::Full));
        assert_eq!(menus.notice(&id, "next"), None);
        assert!(!menus.after_menu(&id, "next", None));
        assert!(!menus.after_menu(&id, "epoch", Some(1)));
        assert!(menus.after_menu(&id, "epoch", Some(2)));
        assert_eq!(menus.notice(&id, "epoch"), None);
        assert!(menus.first(&id, "next", "menu", 0));
        menus.lock().get_mut(&id).unwrap().written = Some(ResumeChoice::Summary);
        assert!(menus.after_menu(&id, "next", Some(0)));
        assert!(menus.after_menu(&id, "next", None));
        assert_eq!(menus.notice(&id, "next"), None);
    }
}
