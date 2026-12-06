//! SDK hosts an earlier build launched and left running. A backend update
//! starts a control plane of another build, whose host runs another Claude
//! Agent SDK pin. The Queries an old host runs keep running there, so this
//! controller still reaches them, while every new Query binds on its own
//! build's host. Once an old host runs nothing it is let go and, its owner
//! already gone, exits by itself. One that cannot be reached while its
//! process lives is asked again on the next survey, never let go.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use dure_app::AgentTimelineStore;
use serde_json::{Value, json};

use super::{
    ClaudeConversationHost, ClaudeConversationHostErrorV1, ConnectedClaudeSdkHost, listed_query,
};
use crate::claude_sdk_host_client::{ClaudeDch1Client, ClaudeDch1QueryIdentity};
use crate::claude_sdk_host_supervisor::ClaudeSdkHostPredecessor;

#[derive(Default)]
pub(super) struct PredecessorHosts {
    /// Earlier builds' hosts that may still run Queries.
    tracked: Vec<PredecessorHost>,
    /// Hosts let go once they ran nothing. Connecting again would hold one
    /// alive on its way out.
    released: BTreeSet<PathBuf>,
}

struct PredecessorHost {
    predecessor: ClaudeSdkHostPredecessor,
    /// `None` while the host cannot be reached; each survey tries again.
    connected: Option<ConnectedClaudeSdkHost>,
}

impl PredecessorHost {
    fn endpoint(&self) -> &Path {
        self.predecessor.lease().endpoint()
    }
}

/// What one earlier build's host says in a survey.
enum Observation {
    /// Its process is gone.
    Gone,
    /// It answered and lists no Query.
    Idle,
    /// It answered with this listing.
    Runs(ConnectedClaudeSdkHost, Value),
    /// Its process lives but it did not answer, so it may run any Query.
    Unreachable,
}

impl Observation {
    fn answered(connected: &ConnectedClaudeSdkHost, snapshot: Value) -> Self {
        if lists_queries(&snapshot) {
            Self::Runs(connected.clone(), snapshot)
        } else {
            Self::Idle
        }
    }
}

/// One survey of the hosts earlier builds left running.
struct PredecessorCensus {
    /// The hosts that answered, each with the Queries it listed.
    answered: Vec<(ConnectedClaudeSdkHost, Value)>,
    /// Hosts that may run a Query but could not be asked: unreachable ones,
    /// and those behind leases this build cannot read.
    unknown: usize,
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
    /// The hosts that answer now, without launching one: this build's when it
    /// is live, and the earlier builds' that still run Queries.
    pub(super) async fn connected_hosts(
        &self,
    ) -> Result<Vec<ConnectedClaudeSdkHost>, ClaudeConversationHostErrorV1> {
        let mut hosts = Vec::from_iter(self.connected_current_host().await?);
        let census = self.survey_predecessors().await?;
        hosts.extend(census.answered.into_iter().map(|(host, _)| host));
        Ok(hosts)
    }

    /// The host that answers for this Query: its route's, else an earlier
    /// build's that lists it in any state, else this build's, launched only
    /// then. A Query no host lists therefore only ever binds on this build's
    /// host, and one an earlier build's host ran stays its to adopt, retire or
    /// refuse. While an earlier host cannot be asked, nothing binds here.
    pub(super) async fn host_running(
        &self,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<ConnectedClaudeSdkHost, ClaudeConversationHostErrorV1> {
        // Hosts found gone or disconnected take their routes with them first.
        self.connected_current_host().await?;
        let census = self.survey_predecessors().await?;
        if let Some(route) = self.routes.read().await.get(identity) {
            return Ok(route.host.clone());
        }
        for (host, snapshot) in census.answered {
            if listed_query(snapshot, identity)?.is_some() {
                return Ok(host);
            }
        }
        if census.unknown > 0 {
            // That host may run this Query; binding it here could start it
            // a second time.
            return Err(ClaudeConversationHostErrorV1::attach_unknown(
                "predecessor_host_unreachable",
            ));
        }
        self.ensure_client().await
    }

    /// Asks every host an earlier build left running what it runs, and lets
    /// go of those that are gone or run nothing, with their routes.
    async fn survey_predecessors(
        &self,
    ) -> Result<PredecessorCensus, ClaudeConversationHostErrorV1> {
        let mut predecessors = self.predecessors.lock().await;
        let discovered = self
            .supervisor
            .lock()
            .map_err(|_| ClaudeConversationHostErrorV1::new("supervisor_unavailable"))?
            .predecessors()
            .map_err(|error| {
                ClaudeConversationHostErrorV1::new(format!("supervisor_{}", error.reason()))
                    .with_detail(error.detail())
            })?;
        for predecessor in discovered.live {
            let endpoint = predecessor.lease().endpoint();
            if !predecessors.released.contains(endpoint)
                && !predecessors
                    .tracked
                    .iter()
                    .any(|host| host.endpoint() == endpoint)
            {
                predecessors.tracked.push(PredecessorHost {
                    predecessor,
                    connected: None,
                });
            }
        }
        let mut census = PredecessorCensus {
            answered: Vec::new(),
            unknown: discovered.unreadable,
        };
        for mut host in std::mem::take(&mut predecessors.tracked) {
            match self.observe_predecessor(&mut host).await? {
                Observation::Runs(connected, snapshot) => {
                    census.answered.push((connected, snapshot));
                    predecessors.tracked.push(host);
                }
                Observation::Unreachable => {
                    census.unknown += 1;
                    predecessors.tracked.push(host);
                }
                Observation::Gone | Observation::Idle => {
                    predecessors.released.insert(host.endpoint().to_path_buf());
                    if let Some(connected) = host.connected {
                        self.retire_routes(&connected.host_identity).await?;
                    }
                }
            }
        }
        Ok(census)
    }

    /// Asks one earlier build's host what it runs, connecting again when its
    /// connection closed while its process lives.
    async fn observe_predecessor(
        &self,
        host: &mut PredecessorHost,
    ) -> Result<Observation, ClaudeConversationHostErrorV1> {
        // A failed probe proves no absence.
        if !host.predecessor.is_live().unwrap_or(true) {
            return Ok(Observation::Gone);
        }
        if let Some(closed) = host
            .connected
            .take_if(|connected| connected.client.terminal().borrow().is_some())
        {
            // Routes on a closed connection no longer reach their Queries;
            // attaching again adopts them over the next one.
            self.retire_routes(&closed.host_identity).await?;
        }
        if let Some(connected) = &host.connected {
            return Ok(
                match connected.client.request("snapshot", json!({})).await {
                    Ok(snapshot) => Observation::answered(connected, snapshot),
                    Err(_) => Observation::Unreachable,
                },
            );
        }
        let Ok(attached) = ClaudeDch1Client::connect(
            host.predecessor.lease(),
            &self.client_generation,
            BTreeMap::new(),
        )
        .await
        else {
            return Ok(Observation::Unreachable);
        };
        if !lists_queries(&attached.snapshot) {
            // Dropping the only connection lets the idle host exit.
            return Ok(Observation::Idle);
        }
        let snapshot = attached.snapshot.clone();
        let Ok(connected) = self.route_host_events(attached, host.predecessor.lease().process_id())
        else {
            return Ok(Observation::Unreachable);
        };
        host.connected = Some(connected.clone());
        Ok(Observation::Runs(connected, snapshot))
    }
}
