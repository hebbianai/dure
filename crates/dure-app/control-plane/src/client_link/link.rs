//! The links this computer keeps to the remote backends it consented to
//! (#1799, slice 3b). One link for each consent that holds, while this
//! backend is the mutation authority. A link reaches the backend over its
//! profile's SSH and waits on its outbox (`client_outbox.read`), checking
//! before every read that the consent still holds for where the profile
//! points and what it pins.
//!
//! Nothing read is delivered or settled yet: that is slice 3c. A link reads
//! from where its last read ended, across reconnects too, so entries that
//! wait unsettled are fetched once, and an idle link only waits on the
//! remote: no timer wakes it. A link that can't go on parks until the
//! consents change or the slow sweep comes round.
//!
//! The remote is not trusted: a page is parsed strictly and bounded in size
//! and entries, an answer that comes back early and empty slows the link
//! down, and nothing the remote says is logged or shown. A link's state
//! names this computer's own codes only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    CLIENT_OUTBOX_CAPABILITY_V1, CLIENT_OUTBOX_MAX_PAGE_BYTES_V1,
    CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1, CLIENT_OUTBOX_MAX_WAIT_MS_V1, CLIENT_OUTBOX_MESSAGE_KIND_V1,
    CLIENT_OUTBOX_SCHEMA_VERSION_V1, ClientLinkConsentV1, ClientOutboxClientV1, ClientOutboxPageV1,
    ClientOutboxReadRequestV1,
};
use dure_backend_client::{
    PersistentConnection, RuntimeConfig, SelectedProfile, effective_connect_timeout_ms,
    parse_response, request_id, required_capabilities, selected_profile, serialize_request,
};
use futures_util::FutureExt as _;
use serde::Serialize;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::ServiceState;
use crate::capability_wire::{clock, random_id};

/// How long the parts of a link wait.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LinkTiming {
    /// How long a read waits on the remote for a first entry.
    pub(crate) read_wait: Duration,
    /// The wait after a failure, doubled with each failure in a row, up to
    /// `longest_retry`.
    pub(crate) first_retry: Duration,
    pub(crate) longest_retry: Duration,
    /// The slow sweep that catches what no signal names, such as a profile
    /// catalog another program edited, and wakes parked links.
    pub(crate) sweep: Duration,
    /// The fewest time between two reads. An empty answer that comes back
    /// before half the read's wait doubles it, up to the read's wait.
    pub(crate) least_between_reads: Duration,
    /// How long a connection must hold for its backoff to start over.
    pub(crate) held_long_enough: Duration,
}

impl LinkTiming {
    pub(crate) const STANDARD: Self = Self {
        read_wait: Duration::from_millis(CLIENT_OUTBOX_MAX_WAIT_MS_V1),
        first_retry: Duration::from_secs(1),
        longest_retry: Duration::from_secs(30),
        sweep: Duration::from_secs(300),
        least_between_reads: Duration::from_secs(1),
        held_long_enough: Duration::from_secs(30),
    };
}

/// Failures in a row after which a link that keeps failing parks.
const PARK_AFTER_FAILURES: u32 = 8;

/// Why a link isn't reading: this computer's own words for it, never the
/// remote's.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkFailure {
    /// The backend's profile doesn't name `client_outbox.v1`: the backend
    /// can't keep messages for this computer.
    Unsupported,
    /// The backend refused the read: busy, recovering, or full.
    Refused,
    /// It couldn't be reached, or the connection broke.
    Unreachable,
    /// It answered with something this computer won't read: malformed, too
    /// large, too many entries, or a cursor that goes back.
    Malformed,
    /// The backend is another instance than the profile recorded, as after
    /// an update: the profile has to be added again.
    Stale,
    /// Its profile points elsewhere, or pins another host key, than the
    /// consent was given for.
    Moved,
}

impl LinkFailure {
    /// Whether retrying can't help until something changes here: the link
    /// parks at once.
    fn parks(self) -> bool {
        matches!(self, Self::Unsupported | Self::Stale | Self::Moved)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkPhase {
    Linking,
    Reading,
    Retrying,
    /// It stopped trying until the consents change or the sweep comes.
    Parked,
}

/// What one link is doing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkState {
    pub(crate) phase: LinkPhase,
    pub(crate) last_read_at_ms: Option<i64>,
    /// Messages read from that backend since the link began that nothing
    /// delivers yet.
    pub(crate) read_undelivered: u64,
    pub(crate) failures_in_a_row: u32,
    pub(crate) last_failure: Option<LinkFailure>,
}

/// The links: what each is doing, and what wakes their keeper.
pub(crate) struct Links {
    timing: LinkTiming,
    /// Consents changed: reconcile now.
    changed: Notify,
    states: Mutex<BTreeMap<String, LinkState>>,
}

impl Links {
    pub(crate) fn new(timing: LinkTiming) -> Self {
        Self {
            timing,
            changed: Notify::new(),
            states: Mutex::new(BTreeMap::new()),
        }
    }

    /// Wakes the keeper: the consents changed.
    pub(crate) fn consents_changed(&self) {
        self.changed.notify_one();
    }

    pub(crate) fn state(&self, profile_id: &str) -> Option<LinkState> {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(profile_id)
            .cloned()
    }

    /// A new link's state. Only the keeper begins one.
    fn begin(&self, profile_id: &str) {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                profile_id.to_owned(),
                LinkState {
                    phase: LinkPhase::Linking,
                    last_read_at_ms: None,
                    read_undelivered: 0,
                    failures_in_a_row: 0,
                    last_failure: None,
                },
            );
    }

    /// Changes a live link's state; a forgotten one stays forgotten.
    fn update(&self, profile_id: &str, change: impl FnOnce(&mut LinkState)) {
        if let Some(state) = self
            .states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(profile_id)
        {
            change(state);
        }
    }

    fn forget(&self, profile_id: &str) {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(profile_id);
    }

    /// Counts a failure; whether the link should park.
    fn failed(&self, profile_id: &str, failure: LinkFailure) -> bool {
        let mut parks = failure.parks();
        self.update(profile_id, |state| {
            state.failures_in_a_row = state.failures_in_a_row.saturating_add(1);
            state.last_failure = Some(failure);
            parks |= state.failures_in_a_row >= PARK_AFTER_FAILURES;
            state.phase = if parks {
                LinkPhase::Parked
            } else {
                LinkPhase::Retrying
            };
        });
        parks
    }
}

pub(crate) type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The remote backends' outboxes, behind a seam: tests use a fake remote.
pub(crate) trait RemoteOutboxes: Send + Sync {
    /// Opens a connection to the backend `consent`'s profile reaches, only
    /// while it points where the consent was given for and pins what it
    /// pinned.
    fn open<'a>(
        &'a self,
        home: &'a Path,
        consent: &'a ClientLinkConsentV1,
    ) -> Boxed<'a, Result<Box<dyn RemoteOutbox>, LinkFailure>>;
}

/// One connection to a remote backend's outbox.
pub(crate) trait RemoteOutbox: Send {
    fn read<'a>(
        &'a mut self,
        request: &'a ClientOutboxReadRequestV1,
    ) -> Boxed<'a, Result<ClientOutboxPageV1, LinkFailure>>;
}

/// How a link ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkEnd {
    /// Its consent stopped holding, or this backend stopped being the
    /// authority.
    Stopped,
    /// It can't go on until something changes here.
    Parked,
}

/// A running link, aborted when dropped: links never outlive their keeper.
struct Running(JoinHandle<LinkEnd>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Keeps one link for each consent that holds, while this backend is the
/// mutation authority. It looks again when the consents change, when it
/// starts, and on a slow sweep, which also wakes parked links; between
/// those it sleeps. A link whose consent stops holding is stopped at once,
/// its read in flight with it.
pub(crate) async fn keep(state: Arc<ServiceState>) {
    // A backend staged to replace another serves before it is the
    // authority; it links as soon as it is.
    state.wait_for_mutation_authority().await;
    let links = Arc::clone(&state.client_links);
    let mut running: HashMap<String, Running> = HashMap::new();
    let mut parked: HashSet<String> = HashSet::new();
    loop {
        let changed = links.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let wanted = if state.is_mutation_authority() {
            holding(&state).await
        } else {
            BTreeSet::new()
        };
        running.retain(|profile_id, link| {
            let ended = (&mut link.0).now_or_never();
            if matches!(ended, Some(Ok(LinkEnd::Parked))) && wanted.contains(profile_id) {
                parked.insert(profile_id.clone());
                return false;
            }
            let keep = ended.is_none() && wanted.contains(profile_id);
            if !keep {
                links.forget(profile_id);
            }
            keep
        });
        parked.retain(|profile_id| {
            let still = wanted.contains(profile_id);
            if !still {
                links.forget(profile_id);
            }
            still
        });
        for profile_id in wanted {
            if running.contains_key(&profile_id) || parked.contains(&profile_id) {
                continue;
            }
            links.begin(&profile_id);
            let link = tokio::spawn(link(Arc::clone(&state), profile_id.clone()));
            running.insert(profile_id, Running(link));
        }
        tokio::select! {
            () = &mut changed => parked.clear(),
            () = tokio::time::sleep(links.timing.sweep) => parked.clear(),
        }
    }
}

/// The profiles whose consent holds now.
async fn holding(state: &ServiceState) -> BTreeSet<String> {
    super::holding_consents(state)
        .await
        .into_iter()
        .map(|consent| consent.profile_id)
        .collect()
}

/// `profile_id`'s consent, if it holds now, under the key, for where its
/// profile points and what it pins, and this backend may act on it.
async fn held(state: &ServiceState, profile_id: &str) -> Option<ClientLinkConsentV1> {
    if !state.is_mutation_authority() {
        return None;
    }
    super::holding_consents(state)
        .await
        .into_iter()
        .find(|consent| consent.profile_id == profile_id)
}

/// Where a link has read to: the remote outbox's epoch and the sequence
/// after the last entry read. It lasts across reconnects.
type Cursor = Option<(String, u64)>;

/// One link: connects, reads from where the last read ended, and starts
/// over after a failure, waiting longer each time, until it parks.
async fn link(state: Arc<ServiceState>, profile_id: String) -> LinkEnd {
    let links = Arc::clone(&state.client_links);
    let timing = links.timing;
    let client = match this_client(&state).await {
        Ok(client) => client,
        Err(failure) => {
            links.failed(&profile_id, failure);
            return LinkEnd::Parked;
        }
    };
    let mut cursor: Cursor = None;
    let mut retry = timing.first_retry;
    loop {
        let Some(consent) = held(&state, &profile_id).await else {
            return LinkEnd::Stopped;
        };
        links.update(&profile_id, |link| link.phase = LinkPhase::Linking);
        let connected = Instant::now();
        let failure = match state.remote_outboxes.open(&state.home, &consent).await {
            Ok(remote) => {
                match read_until_failure(&state, &profile_id, &client, remote, &mut cursor).await {
                    Ok(()) => return LinkEnd::Stopped,
                    Err(failure) => failure,
                }
            }
            Err(failure) => failure,
        };
        if links.failed(&profile_id, failure) {
            return LinkEnd::Parked;
        }
        // A connection that held a while has proved itself: the backoff
        // starts over. One that fails at once keeps backing off.
        if connected.elapsed() >= timing.held_long_enough {
            retry = timing.first_retry;
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(timing.longest_retry);
    }
}

/// Reads until a read fails, or the consent stops holding (`Ok`).
async fn read_until_failure(
    state: &ServiceState,
    profile_id: &str,
    client: &ClientOutboxClientV1,
    mut remote: Box<dyn RemoteOutbox>,
    cursor: &mut Cursor,
) -> Result<(), LinkFailure> {
    let links = &state.client_links;
    let timing = links.timing;
    let wait_ms = u64::try_from(timing.read_wait.as_millis()).unwrap_or(u64::MAX);
    let mut pace = timing.least_between_reads;
    loop {
        if held(state, profile_id).await.is_none() {
            return Ok(());
        }
        links.update(profile_id, |link| link.phase = LinkPhase::Reading);
        let after = cursor.as_ref().map_or(0, |(_, after)| *after);
        let request = ClientOutboxReadRequestV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            client: client.clone(),
            after_sequence: after,
            wait_ms,
            accepts: vec![CLIENT_OUTBOX_MESSAGE_KIND_V1.into()],
        };
        let started = Instant::now();
        let page = remote
            .read(&request)
            .await
            .and_then(|page| bounded(page, after))?;
        let reset = cursor
            .as_ref()
            .is_some_and(|(epoch, _)| *epoch != page.epoch);
        let read = if reset {
            // The remote's outbox started over: read it from its start.
            *cursor = Some((page.epoch, 0));
            0
        } else {
            let read = u64::try_from(page.entries.len()).unwrap_or(u64::MAX);
            *cursor = Some((page.epoch, page.next_sequence));
            read
        };
        let now = clock().ok();
        links.update(profile_id, |link| {
            link.last_read_at_ms = now;
            link.read_undelivered = link.read_undelivered.saturating_add(read);
            link.failures_in_a_row = 0;
            link.last_failure = None;
        });
        // An answer with nothing in it that came back before half its wait
        // (another reader of the same client took the remote's hold, or the
        // remote doesn't wait) slows the link down, up to the read's wait.
        pace = if read == 0 && started.elapsed() < timing.read_wait / 2 {
            (pace * 2).min(timing.read_wait)
        } else {
            timing.least_between_reads
        };
        tokio::time::sleep_until(started + pace).await;
    }
}

/// A page as this computer reads one: no more entries than a page holds,
/// no larger than a page may be, and a cursor that moves on past what it
/// returned.
fn bounded(page: ClientOutboxPageV1, after: u64) -> Result<ClientOutboxPageV1, LinkFailure> {
    let size = serde_json::to_vec(&page.entries).map_or(usize::MAX, |bytes| bytes.len());
    let moved_on = if page.entries.is_empty() {
        page.next_sequence >= after
    } else {
        page.next_sequence > after
    };
    if page.schema_version != CLIENT_OUTBOX_SCHEMA_VERSION_V1
        || page.entries.len() > CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1
        || size > CLIENT_OUTBOX_MAX_PAGE_BYTES_V1
        || !moved_on
    {
        return Err(LinkFailure::Malformed);
    }
    Ok(page)
}

/// This computer as the remote backends know it, kept once in the store.
/// Its label names no machine: "this computer" and four hex digits.
async fn this_client(state: &ServiceState) -> Result<ClientOutboxClientV1, LinkFailure> {
    let client_id = random_id().map_err(|_| LinkFailure::Unreachable)?;
    let candidate = ClientOutboxClientV1 {
        label: format!("this computer {}", &client_id[..4]),
        client_id,
    };
    state
        .store
        .client_link_client(&candidate)
        .await
        .map_err(|_| LinkFailure::Unreachable)
}

/// The remote backends' outboxes over each profile's SSH, through
/// `dure-backend-client`.
pub(crate) struct SshOutboxes;

impl RemoteOutboxes for SshOutboxes {
    fn open<'a>(
        &'a self,
        home: &'a Path,
        consent: &'a ClientLinkConsentV1,
    ) -> Boxed<'a, Result<Box<dyn RemoteOutbox>, LinkFailure>> {
        Box::pin(async move {
            let config = RuntimeConfig::default();
            let selected = selected_profile(home, &config, Some(&consent.profile_id))
                .map_err(|_| LinkFailure::Unreachable)?;
            if !super::pointed(&selected)
                .is_some_and(|(destination, pin)| consent.holds_for(&destination, &pin))
            {
                return Err(LinkFailure::Moved);
            }
            let required = required_capabilities(&selected, CLIENT_OUTBOX_CAPABILITY_V1)
                .map_err(|_| LinkFailure::Unsupported)?;
            let deadline = Instant::now()
                + Duration::from_millis(effective_connect_timeout_ms(&selected.profile));
            let connection = PersistentConnection::connect(&selected, &config, deadline)
                .await
                .map_err(|_| LinkFailure::Unreachable)?;
            Ok(Box::new(SshOutbox {
                selected,
                required,
                connection,
                released: false,
            }) as Box<dyn RemoteOutbox>)
        })
    }
}

struct SshOutbox {
    selected: SelectedProfile,
    required: Vec<&'static str>,
    connection: PersistentConnection,
    /// Whether the copies of the SSH materials made to connect are gone.
    released: bool,
}

/// How much longer than its wait a read may take to come back.
const READ_SLACK: Duration = Duration::from_secs(15);

impl RemoteOutbox for SshOutbox {
    fn read<'a>(
        &'a mut self,
        request: &'a ClientOutboxReadRequestV1,
    ) -> Boxed<'a, Result<ClientOutboxPageV1, LinkFailure>> {
        Box::pin(async move {
            let id = request_id().map_err(|_| LinkFailure::Unreachable)?;
            let body = serde_json::to_value(request).map_err(|_| LinkFailure::Malformed)?;
            let source = serialize_request(
                &self.selected,
                &id,
                "client_outbox.read",
                &body,
                &self.required,
            )
            .map_err(|_| LinkFailure::Malformed)?;
            let deadline = Instant::now() + Duration::from_millis(request.wait_ms) + READ_SLACK;
            let response = self
                .connection
                .exchange(&source, deadline)
                .await
                .map_err(|_| LinkFailure::Unreachable)?;
            let answered = parse_response(&response, &id, &self.selected, &self.required)
                .map_err(|error| read_failure(&error.code))?;
            if !self.released {
                // The connection is up: the copies of the key and known
                // hosts it was started with aren't needed any more.
                self.connection.release_startup_materials();
                self.released = true;
            }
            serde_json::from_value(answered.result).map_err(|_| LinkFailure::Malformed)
        })
    }
}

/// What a failed answer means here. The remote's own codes are refusals;
/// the transport's are this computer's verdict on the answer.
fn read_failure(code: &str) -> LinkFailure {
    match code {
        "backend_transport_handshake_mismatch" => LinkFailure::Stale,
        code if code.starts_with("backend_transport_") => LinkFailure::Malformed,
        _ => LinkFailure::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_refusal_is_told_from_this_computers_verdicts() {
        assert_eq!(read_failure("backend_busy"), LinkFailure::Refused);
        assert_eq!(
            read_failure("client_outbox_clients_full"),
            LinkFailure::Refused
        );
        assert_eq!(
            read_failure("backend_transport_handshake_mismatch"),
            LinkFailure::Stale
        );
        assert_eq!(
            read_failure("backend_transport_malformed_response"),
            LinkFailure::Malformed
        );
    }
}
