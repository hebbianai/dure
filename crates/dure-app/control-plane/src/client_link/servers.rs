//! What this computer alone knows of the agents on a server it reaches over
//! SSH (#2823): which of its own agents started each there
//! (`client_link.record_run`), and which of them a person put it under. The
//! server is neither told nor asked: it can't see this computer's agents, so
//! what it says of them counts for nothing.
//!
//! A person's choice outlives an update of the server, which serves and is
//! pinned anew each time, and holds for every profile that reaches it. So it
//! is kept under an ID this computer makes up for the server:
//! - A profile has an ID while it points where it did when it got it and pins
//!   the same keys, as a consent holds. Removed or pointed elsewhere, it has
//!   none, also when this backend was down meanwhile; what was kept under an
//!   ID goes with its last profile, and no server gets an ended ID again.
//! - Two profiles have one ID, from the first look-up that finds each's
//!   server prove itself to the other and serve it ([`Reached::serves`]). One
//!   way isn't enough, and neither is the account alone, which can have two
//!   Dure homes.

use std::collections::BTreeMap;

use dure_app::{AgentIdV1, AgentManagerChoiceV1, RemoteServerV1};
use dure_backend_client::profile_removals::profile_removals;

use super::WIRE;
use super::reach::{Reached, account_of, others, profile_now};
use super::settled_holding_consents;
use crate::agent_spawn_parents::{RunParent, RunParents};
use crate::capability_wire::{clock, random_id};
use crate::{BackendDispatchError, ServiceState};

fn unreadable() -> BackendDispatchError {
    BackendDispatchError::from("client_link_profile_unavailable")
}

/// Where `profile_id` points now, and the ID of the server it reaches, once
/// that has one. An ID the profile has no more is taken from it.
async fn server_at(
    state: &ServiceState,
    profile_id: &str,
) -> Result<(Reached, Option<String>), BackendDispatchError> {
    let now = profile_now(state, profile_id)?;
    let mut servers = state
        .store
        .remote_servers()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    if let Some(index) = servers
        .iter()
        .position(|server| server.at.profile_id == profile_id)
    {
        let own = servers.swap_remove(index);
        let removed_since = profile_removals(&state.home)
            .map_err(|_| unreadable())?
            .iter()
            .any(|removal| {
                removal.profile_id == profile_id && own.recorded_at_ms <= removal.removed_at_ms
            });
        if now.is_the_end(&own.at) && !removed_since {
            return Ok((now, Some(own.server_id)));
        }
        state
            .store
            .forget_remote_server(&own)
            .await
            .map_err(|error| WIRE.store_error(error))?;
    }
    let shared = others(&state.home, profile_id)
        .map_err(|()| unreadable())?
        .iter()
        .filter(|other| now.serves(other) && other.serves(&now))
        .find_map(|other| {
            servers.iter().find(|server| {
                server.at.profile_id == other.profile_id && other.is_the_end(&server.at)
            })
        });
    let server_id = match shared {
        Some(server) => Some(named(state, &now, server.server_id.clone()).await?),
        None => None,
    };
    Ok((now, server_id))
}

/// Records `server_id` as the ID of the server `reached` reaches.
async fn named(
    state: &ServiceState,
    reached: &Reached,
    server_id: String,
) -> Result<String, BackendDispatchError> {
    let server = RemoteServerV1 {
        server_id,
        at: reached.end(),
        recorded_at_ms: clock()?,
    };
    state
        .store
        .put_remote_server(&server)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    Ok(server.server_id)
}

/// Which agents of this computer `agent_ids` are under, agents of the server
/// `profile_id` reaches: where a person put each, and which started it.
pub(crate) async fn managers(
    state: &ServiceState,
    profile_id: &str,
    agent_ids: &[AgentIdV1],
) -> Result<(BTreeMap<AgentIdV1, AgentManagerChoiceV1>, RunParents), BackendDispatchError> {
    let (now, server) = server_at(state, profile_id).await?;
    let started = state
        .store
        .client_link_run_parents((profile_id, &now.destination.backend_id), agent_ids)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    let brought = !started.is_empty() && brings_results(state, profile_id).await;
    let leads_not_told = if brought {
        Vec::new()
    } else {
        started.keys().cloned().collect()
    };
    let chosen = match &server {
        Some(server) => chosen(state, server, agent_ids).await?,
        None => BTreeMap::new(),
    };
    Ok((
        chosen
            .into_iter()
            .map(|(agent, manager)| (agent, AgentManagerChoiceV1::Agent(manager)))
            .collect(),
        RunParents {
            parents: started
                .into_iter()
                .map(|(child, parent)| (child, RunParent::Agent(parent)))
                .collect(),
            unread: Vec::new(),
            names: BTreeMap::new(),
            scheduled: Vec::new(),
            leads_not_told,
        },
    ))
}

async fn brings_results(state: &ServiceState, profile_id: &str) -> bool {
    // Only a link brings this computer what a child there reports, and only
    // under a consent for that server.
    // While the consents can't be read, none counts, and clients ask again
    // once they can.
    settled_holding_consents(state)
        .await
        .unwrap_or_else(|()| {
            state.client_links.answered_unread();
            Vec::new()
        })
        .iter()
        .any(|consent| {
            account_of(&state.home, consent)
                .is_ok_and(|account| account.iter().any(|one| one.profile_id == profile_id))
        })
}

async fn chosen(
    state: &ServiceState,
    server_id: &str,
    agent_ids: &[AgentIdV1],
) -> Result<BTreeMap<AgentIdV1, AgentIdV1>, BackendDispatchError> {
    state
        .store
        .remote_manager_choices(server_id, agent_ids)
        .await
        .map_err(|error| WIRE.store_error(error))
}

/// A known link with no receiving parent is distinct from an unknown link.
type Recipients = BTreeMap<AgentIdV1, Option<AgentIdV1>>;

/// Puts `agent_ids`, agents of the server `profile_id` reaches, under this
/// computer's agent `manager`, or under none of its agents, and says which of
/// them that moved. The caller has checked that `manager` is one, and holds
/// the choice lock.
pub(crate) async fn put_under(
    state: &ServiceState,
    profile_id: &str,
    agent_ids: &[AgentIdV1],
    manager: Option<&AgentIdV1>,
) -> Result<(Vec<bool>, Recipients), BackendDispatchError> {
    let (now, server) = server_at(state, profile_id).await?;
    let mut parents = Recipients::new();
    if manager.is_some() {
        let started = state
            .store
            .client_link_run_parents((profile_id, &now.destination.backend_id), agent_ids)
            .await
            .map_err(|error| WIRE.store_error(error))?;
        let brought = !started.is_empty() && brings_results(state, profile_id).await;
        for (worker, parent) in started {
            let receives =
                brought && crate::agent_manager::can_receive(&state.store, &parent).await?;
            parents.insert(worker, receives.then_some(parent));
        }
    }
    let server = match (server, manager) {
        (Some(server), _) => server,
        // Nothing is kept for a server without an ID.
        (None, None) => return Ok((vec![false; agent_ids.len()], parents)),
        (None, Some(_)) => named(state, &now, random_id()?).await?,
    };
    let earlier = chosen(state, &server, agent_ids).await?;
    let changed: Vec<bool> = agent_ids
        .iter()
        .map(|agent_id| earlier.get(agent_id) != manager)
        .collect();
    if changed.contains(&true) {
        state
            .store
            .put_remote_manager_choices(&server, agent_ids, manager, clock()?)
            .await
            .map_err(|error| WIRE.store_error(error))?;
    }
    Ok((changed, parents))
}
