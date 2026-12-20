//! SDK hosts an earlier build launched and left running. A backend update
//! starts a control plane of another build, whose host runs another Claude
//! Agent SDK pin. The Queries an old host runs keep running there, so this
//! controller still reaches them, while every new Query binds on its own
//! build's host. Once an old host runs nothing it is let go and, its owner
//! already gone, exits by itself. One that cannot be reached while its
//! process lives is asked again on the next survey, never let go, and holds
//! back only the Queries it may still run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use dure_app::AgentTimelineStore;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ClaudeConversationHost, ClaudeConversationHostErrorV1, ConnectedClaudeSdkHost};
use crate::claude_sdk_host_client::{ClaudeDch1Client, ClaudeDch1QueryIdentity};
use crate::claude_sdk_host_supervisor::ClaudeSdkHostPredecessor;

type Listing = BTreeSet<ClaudeDch1QueryIdentity>;

/// Where a Query may already run, as the caller knows it.
#[derive(Clone, Copy)]
pub(super) enum QueryProvenance {
    /// Its relay still waits for the one host connection it accepts, so no
    /// host runs it: a new Query, or a launch no host ever took.
    Unclaimed,
    /// A host may have bound it before, under any controller.
    MayBeBound,
}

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
    /// The Queries it listed when it last answered. No Query binds there
    /// since, so it can only run fewer now.
    last_listing: Option<Listing>,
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
    /// It answered with the Queries it lists, in any state.
    Runs(ConnectedClaudeSdkHost, Listing),
    /// Its process lives but it did not answer.
    Unreachable,
}

/// One survey of the hosts earlier builds left running.
struct PredecessorCensus {
    /// The hosts that answered, each with the Queries it listed.
    answered: Vec<(ConnectedClaudeSdkHost, Listing)>,
    /// What the hosts that did not answer may still run.
    unanswered: Unanswered,
    /// Whether an earlier build's host may still run: one answered with
    /// Queries, one did not answer, or a lease could not be read.
    hosts_left: bool,
}

/// What the earlier builds' hosts that did not answer may still run.
enum Unanswered {
    /// The Queries they listed when they last answered.
    Listed(Listing),
    /// Any Query this controller did not just launch: one of them never
    /// answered, or its lease cannot be read.
    Any,
}

impl Unanswered {
    fn include(&mut self, last_listing: Option<&Listing>) {
        match (&mut *self, last_listing) {
            (Self::Listed(queries), Some(listing)) => queries.extend(listing.iter().cloned()),
            (Self::Listed(_), None) => *self = Self::Any,
            (Self::Any, _) => {}
        }
    }

    fn may_run(&self, identity: &ClaudeDch1QueryIdentity) -> bool {
        match self {
            Self::Listed(queries) => queries.contains(identity),
            Self::Any => true,
        }
    }
}

/// The Queries a host snapshot lists, in any state.
fn listing(snapshot: &Value) -> Option<Listing> {
    #[derive(Deserialize)]
    struct Snapshot {
        queries: Vec<Listed>,
    }
    #[derive(Deserialize)]
    struct Listed {
        identity: ClaudeDch1QueryIdentity,
    }

    let snapshot = Snapshot::deserialize(snapshot).ok()?;
    Some(
        snapshot
            .queries
            .into_iter()
            .map(|query| query.identity)
            .collect(),
    )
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

    /// The Queries the hosts of earlier builds list, in any state: those not
    /// moved to this build's host yet (#2553). A host that doesn't answer
    /// lists none here; the next survey asks it again. `None` once no earlier
    /// build's host is left: they all started before this backend, so none
    /// comes back.
    pub(crate) async fn queries_on_predecessors(
        &self,
    ) -> Result<Option<BTreeSet<ClaudeDch1QueryIdentity>>, ClaudeConversationHostErrorV1> {
        let census = self.survey_predecessors().await?;
        Ok(census.hosts_left.then(|| {
            census
                .answered
                .into_iter()
                .flat_map(|(_, listing)| listing)
                .collect()
        }))
    }

    /// The host that answers for a Query some host may already run.
    pub(super) async fn host_running(
        &self,
        identity: &ClaudeDch1QueryIdentity,
    ) -> Result<ConnectedClaudeSdkHost, ClaudeConversationHostErrorV1> {
        self.host_for(identity, QueryProvenance::MayBeBound).await
    }

    /// The host that answers for this Query: its route's, else an earlier
    /// build's that lists it in any state, else this build's, launched only
    /// then. A Query no host lists therefore only ever binds on this build's
    /// host, and one an earlier build's host ran stays its to adopt, retire or
    /// refuse. While an earlier host does not answer, the Queries it may still
    /// run wait for it; a new Query never does.
    pub(super) async fn host_for(
        &self,
        identity: &ClaudeDch1QueryIdentity,
        provenance: QueryProvenance,
    ) -> Result<ConnectedClaudeSdkHost, ClaudeConversationHostErrorV1> {
        // Hosts found gone or disconnected take their routes with them first.
        self.connected_current_host().await?;
        let census = self.survey_predecessors().await?;
        if let Some(route) = self.routes.read().await.get(identity) {
            return Ok(route.host.clone());
        }
        if let Some((host, _)) = census
            .answered
            .into_iter()
            .find(|(_, listing)| listing.contains(identity))
        {
            return Ok(host);
        }
        if matches!(provenance, QueryProvenance::MayBeBound) && census.unanswered.may_run(identity)
        {
            // Binding it here could start it a second time.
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
                    last_listing: None,
                });
            }
        }
        let mut census = PredecessorCensus {
            answered: Vec::new(),
            unanswered: if discovered.unreadable == 0 {
                Unanswered::Listed(Listing::new())
            } else {
                Unanswered::Any
            },
            hosts_left: false,
        };
        for mut host in std::mem::take(&mut predecessors.tracked) {
            match self.observe_predecessor(&mut host).await? {
                Observation::Runs(connected, listing) => {
                    host.last_listing = Some(listing.clone());
                    census.answered.push((connected, listing));
                    predecessors.tracked.push(host);
                }
                Observation::Unreachable => {
                    census.unanswered.include(host.last_listing.as_ref());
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
        census.hosts_left = !predecessors.tracked.is_empty() || discovered.unreadable > 0;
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
            let snapshot = connected.client.request("snapshot", json!({})).await;
            return Ok(match snapshot.ok().as_ref().and_then(listing) {
                Some(listing) if listing.is_empty() => Observation::Idle,
                Some(listing) => Observation::Runs(connected.clone(), listing),
                None => Observation::Unreachable,
            });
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
        let Some(listing) = listing(&attached.snapshot) else {
            return Ok(Observation::Unreachable);
        };
        if listing.is_empty() {
            // Dropping the only connection lets the idle host exit.
            return Ok(Observation::Idle);
        }
        let Ok(connected) = self.route_host_events(attached, host.predecessor.lease().process_id())
        else {
            return Ok(Observation::Unreachable);
        };
        host.connected = Some(connected.clone());
        Ok(Observation::Runs(connected, listing))
    }
}
