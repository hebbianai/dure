//! The links this computer keeps to the remote backends it consented to
//! (#1799, slice 3b). One link for each consent that holds, while this
//! backend is the mutation authority. A link reaches the backend over its
//! profile's SSH and waits on its outbox (`client_outbox.read`), checking
//! before every read that the consent still holds for where the profile
//! points and what it pins.
//!
//! Nothing read is delivered or settled yet: that is slice 3c. A link reads
//! from where its last read ended, so entries that wait unsettled are never
//! fetched again, and an idle link only waits: no timer wakes it.
//!
//! The remote is not trusted: a page is parsed strictly and bounded in size
//! and entries, and nothing it says is logged or shown. A link's state names
//! this computer's own codes only.

use std::collections::{BTreeMap, BTreeSet, HashMap};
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
    /// catalog another program edited.
    pub(crate) sweep: Duration,
    /// The fewest time between two reads, whatever the remote answers.
    pub(crate) least_between_reads: Duration,
}

impl LinkTiming {
    pub(crate) const STANDARD: Self = Self {
        read_wait: Duration::from_millis(CLIENT_OUTBOX_MAX_WAIT_MS_V1),
        first_retry: Duration::from_secs(1),
        longest_retry: Duration::from_secs(30),
        sweep: Duration::from_secs(300),
        least_between_reads: Duration::from_secs(1),
    };
}

/// Why a link isn't reading: this computer's own words for it, never the
/// remote's.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkFailure {
    /// The backend can't keep messages for this computer: its profile
    /// doesn't name `client_outbox.v1`, or it refused the read.
    Refused,
    /// It couldn't be reached, or the connection broke.
    Unreachable,
    /// Its profile points elsewhere, or pins another host key, than the
    /// consent was given for.
    Moved,
    /// It answered with something this computer won't read: malformed, too
    /// large, too many entries, or a cursor that goes back.
    Malformed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkPhase {
    Linking,
    Reading,
    Retrying,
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

    fn update(&self, profile_id: &str, change: impl FnOnce(&mut LinkState)) {
        let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
        change(
            states
                .entry(profile_id.to_owned())
                .or_insert_with(|| LinkState {
                    phase: LinkPhase::Linking,
                    last_read_at_ms: None,
                    read_undelivered: 0,
                    failures_in_a_row: 0,
                    last_failure: None,
                }),
        );
    }

    fn forget(&self, profile_id: &str) {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(profile_id);
    }

    fn failed(&self, profile_id: &str, failure: LinkFailure) {
        self.update(profile_id, |state| {
            state.phase = LinkPhase::Retrying;
            state.failures_in_a_row = state.failures_in_a_row.saturating_add(1);
            state.last_failure = Some(failure);
        });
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

/// Keeps one link for each consent that holds, while this backend is the
/// mutation authority. It looks again when the consents change, when it
/// starts, and on a slow sweep; between those it sleeps. A link whose
/// consent stops holding is stopped at once, its read in flight with it.
pub(crate) async fn keep(state: Arc<ServiceState>) {
    let links = Arc::clone(&state.client_links);
    let mut running: HashMap<String, JoinHandle<()>> = HashMap::new();
    loop {
        let changed = links.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let wanted = if state.is_mutation_authority() {
            holding(&state).await
        } else {
            BTreeSet::new()
        };
        running.retain(|profile_id, task| {
            let keep = wanted.contains(profile_id) && !task.is_finished();
            if !keep {
                task.abort();
                links.forget(profile_id);
            }
            keep
        });
        for profile_id in wanted {
            running
                .entry(profile_id.clone())
                .or_insert_with(|| tokio::spawn(link(Arc::clone(&state), profile_id)));
        }
        tokio::select! {
            () = &mut changed => {}
            () = tokio::time::sleep(links.timing.sweep) => {}
        }
    }
}

/// The consents that hold now.
async fn holding_consents(state: &ServiceState) -> Vec<ClientLinkConsentV1> {
    let Ok((consents, key)) = super::consents(state).await else {
        return Vec::new();
    };
    consents
        .into_iter()
        .filter(|consent| super::honours(state, key.as_ref(), consent))
        .collect()
}

/// The profiles whose consent holds now.
async fn holding(state: &ServiceState) -> BTreeSet<String> {
    holding_consents(state)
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
    holding_consents(state)
        .await
        .into_iter()
        .find(|consent| consent.profile_id == profile_id)
}

/// One link: connects, reads from where the last read ended, and starts
/// over after a failure, waiting longer each time.
async fn link(state: Arc<ServiceState>, profile_id: String) {
    let links = Arc::clone(&state.client_links);
    let timing = links.timing;
    let mut retry = timing.first_retry;
    loop {
        let Some(consent) = held(&state, &profile_id).await else {
            break;
        };
        links.update(&profile_id, |link| link.phase = LinkPhase::Linking);
        match this_client(&state).await {
            Ok(client) => match state.remote_outboxes.open(&state.home, &consent).await {
                Ok(remote) => {
                    if let Err(failure) =
                        read_until_failure(&state, &profile_id, &client, remote, &mut retry).await
                    {
                        links.failed(&profile_id, failure);
                    } else {
                        break;
                    }
                }
                Err(failure) => links.failed(&profile_id, failure),
            },
            Err(failure) => links.failed(&profile_id, failure),
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(timing.longest_retry);
    }
    links.consents_changed();
}

/// Reads until a read fails, or the consent stops holding (`Ok`).
async fn read_until_failure(
    state: &ServiceState,
    profile_id: &str,
    client: &ClientOutboxClientV1,
    mut remote: Box<dyn RemoteOutbox>,
    retry: &mut Duration,
) -> Result<(), LinkFailure> {
    let links = &state.client_links;
    let timing = links.timing;
    let wait_ms = u64::try_from(timing.read_wait.as_millis()).unwrap_or(u64::MAX);
    let mut cursor: Option<(String, u64)> = None;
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
        if reset {
            // The remote's outbox started over: read it from its start.
            cursor = Some((page.epoch, 0));
        } else {
            let read = u64::try_from(page.entries.len()).unwrap_or(u64::MAX);
            cursor = Some((page.epoch, page.next_sequence));
            let now = clock().ok();
            links.update(profile_id, |link| {
                link.last_read_at_ms = now;
                link.read_undelivered = link.read_undelivered.saturating_add(read);
                link.failures_in_a_row = 0;
                link.last_failure = None;
            });
            *retry = timing.first_retry;
        }
        // Whatever the remote answers, and however fast, reads keep a pace.
        tokio::time::sleep_until(started + timing.least_between_reads).await;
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
                .map_err(|_| LinkFailure::Refused)?;
            let deadline = Instant::now()
                + Duration::from_millis(effective_connect_timeout_ms(&selected.profile));
            let connection = PersistentConnection::connect(&selected, &config, deadline)
                .await
                .map_err(|_| LinkFailure::Unreachable)?;
            Ok(Box::new(SshOutbox {
                selected,
                required,
                connection,
            }) as Box<dyn RemoteOutbox>)
        })
    }
}

struct SshOutbox {
    selected: SelectedProfile,
    required: Vec<&'static str>,
    connection: PersistentConnection,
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
            let answered = parse_response(&response, &id, &self.selected, &self.required).map_err(
                |error| {
                    if error.code == "backend_transport_remote_error" {
                        LinkFailure::Refused
                    } else {
                        LinkFailure::Malformed
                    }
                },
            )?;
            serde_json::from_value(answered.result).map_err(|_| LinkFailure::Malformed)
        })
    }
}
