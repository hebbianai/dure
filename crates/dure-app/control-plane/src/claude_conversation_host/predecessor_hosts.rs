//! SDK hosts an earlier build launched and left running. A backend update
//! starts a control plane of another build, whose host runs another Claude
//! Agent SDK pin. The Queries an old host runs keep running there, so this
//! controller still reaches them, while every new Query binds on its own
//! build's host. Once an old host runs nothing it is let go and, its owner
//! already gone, exits by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use dure_app::AgentTimelineStore;
use serde_json::{Value, json};

use super::{
    ClaudeConversationHost, ClaudeConversationHostErrorV1, ConnectedClaudeSdkHost, listed_query,
};
use crate::claude_sdk_host_client::{ClaudeDch1Client, ClaudeDch1QueryIdentity};
use crate::claude_sdk_host_supervisor::ClaudeSdkHostPredecessor;

#[derive(Default)]
pub(super) struct PredecessorHosts {
    connected: Vec<PredecessorHost>,
    /// Hosts let go once they ran nothing. Connecting again would hold one
    /// alive on its way out.
    released: BTreeSet<PathBuf>,
}

struct PredecessorHost {
    connected: ConnectedClaudeSdkHost,
    predecessor: ClaudeSdkHostPredecessor,
}

impl PredecessorHost {
    fn endpoint(&self) -> &std::path::Path {
        self.predecessor.lease().endpoint()
    }

    /// Whether the host may still run a Query. Only a host proven gone, or
    /// one that lists no Query at all, is let go.
    async fn runs_queries(&self) -> bool {
        let client = &self.connected.client;
        // A failed probe proves no absence.
        if client.terminal().borrow().is_some() || !self.predecessor.is_live().unwrap_or(true) {
            return false;
        }
        match client.request("snapshot", json!({})).await {
            Ok(snapshot) => lists_queries(&snapshot),
            Err(_) => client.terminal().borrow().is_none(),
        }
    }
}

/// Whether a snapshot may list a Query: only an empty listing says none.
fn lists_queries(snapshot: &Value) -> bool {
    snapshot
        .get("queries")
        .and_then(Value::as_array)
        .is_none_or(|queries| !queries.is_empty())
}

impl<S> ClaudeConversationHost<S>
where
    S: AgentTimelineStore + 'static,
{
    /// The hosts connected now, without launching or discovering one: this
    /// build's when it is live, and the earlier builds' that still run
    /// Queries.
    pub(super) async fn connected_hosts(
        &self,
    ) -> Result<Vec<ConnectedClaudeSdkHost>, ClaudeConversationHostErrorV1> {
        let mut hosts = Vec::from_iter(self.connected_current_host().await?);
        let mut predecessors = self.predecessors.lock().await;
        self.release_idle_predecessors(&mut predecessors).await?;
        hosts.extend(
            predecessors
                .connected
                .iter()
                .map(|host| host.connected.clone()),
        );
        Ok(hosts)
    }

    /// Every host an earlier build left running that still runs Queries,
    /// connecting to those not reached yet. A live one that cannot be reached
    /// is an error: its Queries might be the ones asked about.
    pub(super) async fn predecessor_hosts(
        &self,
    ) -> Result<Vec<ConnectedClaudeSdkHost>, ClaudeConversationHostErrorV1> {
        let mut predecessors = self.predecessors.lock().await;
        self.release_idle_predecessors(&mut predecessors).await?;
        let discovered = self
            .supervisor
            .lock()
            .map_err(|_| ClaudeConversationHostErrorV1::new("supervisor_unavailable"))?
            .predecessors()
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("supervisor_{}", error.reason()))
                    .with_detail(error.detail())
            })?;
        for predecessor in discovered {
            let endpoint = predecessor.lease().endpoint();
            if predecessors.released.contains(endpoint)
                || predecessors
                    .connected
                    .iter()
                    .any(|host| host.endpoint() == endpoint)
            {
                continue;
            }
            let attached = ClaudeDch1Client::connect(
                predecessor.lease(),
                &self.client_generation,
                BTreeMap::new(),
            )
            .await
            .map_err(|error| {
                ClaudeConversationHostErrorV1::attach_unknown(format!(
                    "predecessor_connect_{}",
                    error.reason()
                ))
            })?;
            if !lists_queries(&attached.snapshot) {
                // Dropping the only connection lets the idle host exit.
                predecessors.released.insert(endpoint.to_path_buf());
                continue;
            }
            let connected = self.route_host_events(attached, predecessor.lease().process_id())?;
            predecessors.connected.push(PredecessorHost {
                connected,
                predecessor,
            });
        }
        Ok(predecessors
            .connected
            .iter()
            .map(|host| host.connected.clone())
            .collect())
    }

    /// The host that answers for this Query: its route's, else an earlier
    /// build's that lists it in any state, else this build's. A Query no host
    /// lists therefore only ever binds on this build's host, and one an
    /// earlier build's host ran stays its to adopt, retire or refuse.
    pub(super) async fn host_running(
        &self,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<ConnectedClaudeSdkHost, ClaudeConversationHostErrorV1> {
        let current = self.ensure_client().await?;
        let predecessors = self.predecessor_hosts().await?;
        if let Some(route) = self.routes.read().await.get(identity) {
            return Ok(route.host.clone());
        }
        for host in predecessors {
            let snapshot = host
                .client
                .request("snapshot", json!({}))
                .await
                .map_err(|error| {
                    ClaudeConversationHostErrorV1::new(format!("snapshot_{}", error.reason()))
                })?;
            if listed_query(snapshot, identity)?.is_some() {
                return Ok(host);
            }
        }
        Ok(current)
    }

    /// Lets go of every earlier build's host that is gone or runs nothing,
    /// with whatever routes it still held.
    async fn release_idle_predecessors(
        &self,
        predecessors: &mut PredecessorHosts,
    ) -> Result<(), ClaudeConversationHostErrorV1> {
        let mut released = Vec::new();
        for host in std::mem::take(&mut predecessors.connected) {
            if host.runs_queries().await {
                predecessors.connected.push(host);
            } else {
                predecessors.released.insert(host.endpoint().to_path_buf());
                released.push(host.connected.host_identity);
            }
        }
        for host_identity in released {
            self.retire_routes(&host_identity).await?;
        }
        Ok(())
    }
}
