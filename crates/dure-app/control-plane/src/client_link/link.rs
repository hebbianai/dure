//! The links this computer keeps to the remote backends it consented to
//! (#1799, slice 3b). One link for each consent that holds, while this
//! backend is the mutation authority. A link belongs to the one consent it
//! connected under: it reaches the backend that consent names, over its
//! profile's SSH, and waits on that backend's outbox
//! (`client_outbox.read`), checking before every read that this same
//! consent still holds. A replaced or withdrawn consent stops its link at
//! once, the read in flight with it.
//!
//! Nothing read is delivered or settled yet: that is slice 3c. A link reads
//! from where its last read ended, across reconnects and restarts too, so
//! entries that wait unsettled are fetched once, and an idle link only
//! waits on the remote: no timer wakes it. A link that can't go on parks
//! until the keeper next wakes, on a consent change or the slow sweep; a
//! sweep gives it one try.
//!
//! The remote is not trusted: its answer is bounded in size, its page in
//! entries, and its epoch in what it may hold; an answer that comes back
//! early and empty slows the link down; what the remote refuses is a
//! refusal, never this computer's own verdict; and nothing it says is
//! logged or shown. A link's state names this computer's own codes only.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    CLIENT_OUTBOX_CAPABILITY_V1, CLIENT_OUTBOX_MAX_PAGE_BYTES_V1,
    CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1, CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1,
    CLIENT_OUTBOX_MAX_WAIT_MS_V1, CLIENT_OUTBOX_MESSAGE_KIND_V1, CLIENT_OUTBOX_SCHEMA_VERSION_V1,
    ClientLinkConsentV1, ClientOutboxClientV1, ClientOutboxPageV1, ClientOutboxReadRequestV1,
};
use dure_backend_client::{
    BACKEND_ERROR_KIND, BACKEND_PROTOCOL_API, PersistentConnection, RuntimeConfig, SelectedProfile,
    WireResponse, effective_connect_timeout_ms, parse_response, request_id, required_capabilities,
    selected_profile, serialize_request, validate_wire_backend,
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
    /// catalog another program edited, and gives parked links one try.
    pub(crate) sweep: Duration,
    /// The fewest time between two reads. An empty answer that comes back
    /// before half the read's wait doubles it, up to the read's wait.
    pub(crate) least_between_reads: Duration,
    /// How long a connection must hold for its failures and backoff to
    /// start over, unless a read waited out half its wait first.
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

/// The most an answer to one read may weigh: a full page and its envelope.
const MAX_ANSWER_BYTES: usize = CLIENT_OUTBOX_MAX_PAGE_BYTES_V1 + 64 * 1024;

/// Why a link isn't reading: this computer's own words for it, never the
/// remote's.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkFailure {
    /// The backend's profile doesn't name `client_outbox.v1`: the backend
    /// can't keep messages for this computer.
    Unsupported,
    /// The backend answered the read with a refusal of its own, whatever it
    /// said.
    Refused,
    /// It couldn't be reached, or the connection broke.
    Unreachable,
    /// It answered with something this computer won't read: malformed, too
    /// large, too many entries, or a cursor that goes back.
    Malformed,
    /// The answer didn't match the backend the profile expects, or its
    /// clock: it may have been replaced since the profile was added.
    Stale,
    /// Its profile points elsewhere, or pins another host key, than the
    /// consent was given for.
    Moved,
    /// This computer couldn't keep or make what the link needs.
    Local,
}

impl LinkFailure {
    /// Whether retrying can't help until something changes: the link parks
    /// at once.
    fn parks(self) -> bool {
        matches!(
            self,
            Self::Unsupported | Self::Malformed | Self::Moved | Self::Local
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkPhase {
    Linking,
    Reading,
    Retrying,
    /// It stopped trying until the keeper next wakes.
    Parked,
}

/// What one profile's link is doing.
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

/// Where a profile's link has read to in the remote outbox: its epoch, the
/// sequence after the last entry read, and how many entries this epoch has
/// given. It lasts across reconnects and restarts of the link.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Cursor {
    epoch: String,
    after: u64,
    read_this_epoch: u64,
}

/// The links: what each is doing, where it has read to, and what wakes
/// their keeper.
pub(crate) struct Links {
    timing: LinkTiming,
    /// Consents changed, or a link stopped: look again now.
    changed: Notify,
    states: Mutex<BTreeMap<String, LinkState>>,
    cursors: Mutex<HashMap<String, Cursor>>,
}

impl Links {
    pub(crate) fn new(timing: LinkTiming) -> Self {
        Self {
            timing,
            changed: Notify::new(),
            states: Mutex::new(BTreeMap::new()),
            cursors: Mutex::new(HashMap::new()),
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

    /// A link begins, or begins again. Only the keeper begins one. `fresh`
    /// after a consent change; otherwise, after a sweep, the failures in a
    /// row are kept, so a link that parked after failing gets one try.
    fn begin(&self, profile_id: &str, fresh: bool) {
        let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
        let state = states
            .entry(profile_id.to_owned())
            .or_insert_with(|| LinkState {
                phase: LinkPhase::Linking,
                last_read_at_ms: None,
                read_undelivered: 0,
                failures_in_a_row: 0,
                last_failure: None,
            });
        state.phase = LinkPhase::Linking;
        if fresh {
            state.failures_in_a_row = 0;
            state.last_failure = None;
        }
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
        self.cursors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(profile_id);
    }

    fn cursor(&self, profile_id: &str) -> Option<Cursor> {
        self.cursors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(profile_id)
            .cloned()
    }

    fn keep_cursor(&self, profile_id: &str, cursor: Cursor) {
        self.cursors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(profile_id.to_owned(), cursor);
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
    /// Opens a connection to the backend `consent` names, only while its
    /// profile points there and pins what the consent pinned.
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
    /// It can't go on until something changes.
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
/// mutation authority. Each link belongs to one consent: a replaced consent
/// is a new link. The keeper looks again when the consents change or a link
/// stops, when it starts, and on a slow sweep; between those it sleeps.
/// When it looks, a link whose consent no longer holds is stopped at once,
/// its read in flight with it, and a parked one begins again: fresh after a
/// consent change, with its failures kept after a sweep.
pub(crate) async fn keep(state: Arc<ServiceState>) {
    // A backend staged to replace another serves before it is the
    // authority; it links as soon as it is.
    state.wait_for_mutation_authority().await;
    let links = Arc::clone(&state.client_links);
    let mut running: HashMap<(String, String), Running> = HashMap::new();
    let mut fresh = true;
    loop {
        let changed = links.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let wanted: BTreeMap<(String, String), ClientLinkConsentV1> =
            if state.is_mutation_authority() {
                super::holding_consents(&state)
                    .await
                    .into_iter()
                    .map(|consent| {
                        (
                            (consent.profile_id.clone(), consent.consent_id.clone()),
                            consent,
                        )
                    })
                    .collect()
            } else {
                BTreeMap::new()
            };
        running
            .retain(|key, link| (&mut link.0).now_or_never().is_none() && wanted.contains_key(key));
        let linked: Vec<String> = wanted
            .keys()
            .map(|(profile_id, _)| profile_id.clone())
            .collect();
        let stale: Vec<String> = links
            .states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .filter(|profile_id| !linked.contains(profile_id))
            .cloned()
            .collect();
        for profile_id in stale {
            links.forget(&profile_id);
        }
        for (key, consent) in wanted {
            if running.contains_key(&key) {
                continue;
            }
            links.begin(&key.0, fresh);
            running.insert(
                key,
                Running(tokio::spawn(link(Arc::clone(&state), consent))),
            );
        }
        fresh = tokio::select! {
            () = &mut changed => true,
            () = tokio::time::sleep(links.timing.sweep) => false,
        };
    }
}

/// Whether `consent`, this same consent, holds now and this backend may act
/// on it: under the key, for where its profile points and what it pins.
async fn still_holds(state: &ServiceState, consent: &ClientLinkConsentV1) -> bool {
    state.is_mutation_authority()
        && super::holding_consents(state)
            .await
            .iter()
            .any(|held| held.consent_id == consent.consent_id)
}

/// One link, under one consent: connects, reads from where the last read
/// ended, and starts over after a failure, waiting longer each time, until
/// it parks or its consent stops holding.
async fn link(state: Arc<ServiceState>, consent: ClientLinkConsentV1) -> LinkEnd {
    let links = Arc::clone(&state.client_links);
    let profile_id = consent.profile_id.as_str();
    let timing = links.timing;
    let client = match this_client(&state).await {
        Ok(client) => client,
        Err(failure) => {
            links.failed(profile_id, failure);
            return LinkEnd::Parked;
        }
    };
    let mut retry = timing.first_retry;
    let end = loop {
        if !still_holds(&state, &consent).await {
            break LinkEnd::Stopped;
        }
        links.update(profile_id, |link| link.phase = LinkPhase::Linking);
        let failure = match state.remote_outboxes.open(&state.home, &consent).await {
            Ok(remote) => match read_until_failure(&state, &consent, &client, remote).await {
                Ok(()) => break LinkEnd::Stopped,
                Err((failure, proved)) => {
                    if proved {
                        retry = timing.first_retry;
                    }
                    failure
                }
            },
            Err(failure) => failure,
        };
        if links.failed(profile_id, failure) {
            break LinkEnd::Parked;
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(timing.longest_retry);
    };
    if end == LinkEnd::Stopped {
        // Its consent changed: the keeper may have a link to begin.
        links.consents_changed();
    }
    end
}

/// Reads until a read fails, or the consent stops holding (`Ok`). A failure
/// says whether the connection proved itself first: it held long enough,
/// or a read waited out half its wait. Only then do the failures in a row,
/// and the backoff, start over.
async fn read_until_failure(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    client: &ClientOutboxClientV1,
    mut remote: Box<dyn RemoteOutbox>,
) -> Result<(), (LinkFailure, bool)> {
    let links = &state.client_links;
    let profile_id = consent.profile_id.as_str();
    let timing = links.timing;
    let wait_ms = u64::try_from(timing.read_wait.as_millis()).unwrap_or(u64::MAX);
    let connected = Instant::now();
    let mut proved = false;
    let mut pace = timing.least_between_reads;
    loop {
        if !still_holds(state, consent).await {
            return Ok(());
        }
        links.update(profile_id, |link| link.phase = LinkPhase::Reading);
        let cursor = links.cursor(profile_id);
        let after = cursor.as_ref().map_or(0, |cursor| cursor.after);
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
            .and_then(|page| bounded(page, after))
            .map_err(|failure| (failure, proved))?;
        let waited = started.elapsed() >= timing.read_wait / 2;
        proved |= waited || connected.elapsed() >= timing.held_long_enough;
        let read = u64::try_from(page.entries.len()).unwrap_or(u64::MAX);
        let next = match cursor {
            // The remote's outbox started over: read it from its start.
            Some(cursor) if cursor.epoch != page.epoch => Cursor {
                epoch: page.epoch,
                after: 0,
                read_this_epoch: 0,
            },
            cursor => Cursor {
                epoch: page.epoch,
                after: page.next_sequence,
                read_this_epoch: cursor
                    .map_or(0, |cursor| cursor.read_this_epoch)
                    .saturating_add(read),
            },
        };
        // While nothing settles, an epoch can't give more than a computer
        // may have waiting: a remote that keeps inventing entries is not
        // read on.
        if next.read_this_epoch > u64::from(CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1) {
            return Err((LinkFailure::Malformed, proved));
        }
        let counted = if next.after == 0 { 0 } else { read };
        links.keep_cursor(profile_id, next);
        let now = clock().ok();
        links.update(profile_id, |link| {
            link.last_read_at_ms = now;
            link.read_undelivered = link.read_undelivered.saturating_add(counted);
            if proved {
                link.failures_in_a_row = 0;
                link.last_failure = None;
            }
        });
        // An answer with nothing in it that came back before half its wait
        // (another reader of the same client took the remote's hold, or the
        // remote doesn't wait) slows the link down, up to the read's wait.
        pace = if read == 0 && !waited {
            (pace * 2).min(timing.read_wait)
        } else {
            timing.least_between_reads
        };
        tokio::time::sleep_until(started + pace).await;
    }
}

/// A page as this computer reads one: an epoch shaped as one, no more
/// entries than a page holds, no larger than a page may be, and a cursor
/// that moves on past what it returned.
fn bounded(page: ClientOutboxPageV1, after: u64) -> Result<ClientOutboxPageV1, LinkFailure> {
    let size = serde_json::to_vec(&page.entries).map_or(usize::MAX, |bytes| bytes.len());
    let moved_on = if page.entries.is_empty() {
        page.next_sequence >= after
    } else {
        page.next_sequence > after
    };
    let epoch = (16..=64).contains(&page.epoch.len())
        && page
            .epoch
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if page.schema_version != CLIENT_OUTBOX_SCHEMA_VERSION_V1
        || !epoch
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
    let client_id = random_id().map_err(|_| LinkFailure::Local)?;
    let candidate = ClientOutboxClientV1 {
        label: format!("this computer {}", &client_id[..4]),
        client_id,
    };
    state
        .store
        .client_link_client(&candidate)
        .await
        .map_err(|_| LinkFailure::Local)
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
            // Only where the consent was given for: the host, port and user,
            // the endpoint dialed there, the backend expected, the key pinned.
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
            let id = request_id().map_err(|_| LinkFailure::Local)?;
            let body = serde_json::to_value(request).map_err(|_| LinkFailure::Local)?;
            let source = serialize_request(
                &self.selected,
                &id,
                "client_outbox.read",
                &body,
                &self.required,
            )
            .map_err(|_| LinkFailure::Local)?;
            let deadline = Instant::now() + Duration::from_millis(request.wait_ms) + READ_SLACK;
            let answer = self
                .connection
                .exchange(&source, deadline)
                .await
                .map_err(|_| LinkFailure::Unreachable)?;
            if answer.len() > MAX_ANSWER_BYTES {
                return Err(LinkFailure::Malformed);
            }
            let answered =
                parse_response(&answer, &id, &self.selected, &self.required).map_err(|error| {
                    failure_of(&answer, &id, &self.selected, &self.required, &error.code)
                })?;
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

/// What a failed answer means here, by where the failure came from. A
/// well-formed refusal the expected backend sent for this read is the
/// remote's, whatever its code says; anything else is this computer's own
/// verdict on the answer.
fn failure_of(
    answer: &[u8],
    request_id: &str,
    selected: &SelectedProfile,
    required: &[&str],
    code: &str,
) -> LinkFailure {
    let refused = serde_json::from_slice::<WireResponse>(answer).is_ok_and(|frame| {
        frame.schema_version == 1
            && frame.api_version == BACKEND_PROTOCOL_API
            && frame.kind == BACKEND_ERROR_KIND
            && frame.request_id == request_id
            && frame.result.is_none()
            && frame.error.is_some()
            && validate_wire_backend(&frame.backend, selected, required).is_ok()
    });
    if refused {
        LinkFailure::Refused
    } else if code == "backend_transport_handshake_mismatch" {
        LinkFailure::Stale
    } else {
        LinkFailure::Malformed
    }
}

#[cfg(test)]
mod tests {
    use dure_backend_client::ProfileEndpoint;
    use dure_backend_client::test_support::ssh_selected;
    use serde_json::json;

    use super::*;

    fn frame(selected: &SelectedProfile, kind: &str, code: &str) -> Vec<u8> {
        let expected = &selected.profile.expected;
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": kind,
            "requestId": "request-1",
            "backend": {
                "id": expected.backend_id,
                "generation": expected.generation,
                "protocol": { "major": 1, "minor": 0 },
                "capabilities": expected.capabilities,
                "observedAtMs": dure_backend_client::now_ms().unwrap(),
            },
            "error": { "code": code, "message": "no" },
        }))
        .unwrap()
    }

    /// A refusal the backend sent is a refusal, even one that borrows this
    /// computer's own words; only this computer's verdicts are stale or
    /// malformed.
    #[test]
    fn a_failure_is_told_by_where_it_came_from() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let mismatch = "backend_transport_handshake_mismatch";
        for code in ["backend_busy", "client_outbox_clients_full", mismatch] {
            let answer = frame(&selected, BACKEND_ERROR_KIND, code);
            assert_eq!(
                failure_of(&answer, "request-1", &selected, &[], code),
                LinkFailure::Refused,
                "{code}"
            );
        }
        let elsewhere = frame(&selected, BACKEND_ERROR_KIND, "backend_busy");
        assert_eq!(
            failure_of(&elsewhere, "request-2", &selected, &[], mismatch),
            LinkFailure::Stale
        );
        assert_eq!(
            failure_of(b"not json", "request-1", &selected, &[], mismatch),
            LinkFailure::Stale
        );
        assert_eq!(
            failure_of(
                b"not json",
                "request-1",
                &selected,
                &[],
                "backend_transport_malformed_response"
            ),
            LinkFailure::Malformed
        );
    }

    #[test]
    fn a_page_is_read_only_within_its_bounds() {
        let page = |epoch: &str, entries: usize, next_sequence| ClientOutboxPageV1 {
            schema_version: 1,
            epoch: epoch.into(),
            entries: vec![json!({ "entryId": "x" }); entries],
            next_sequence,
            more: false,
        };
        let epoch = "e".repeat(32);
        assert!(bounded(page(&epoch, 1, 4), 3).is_ok());
        assert!(bounded(page(&epoch, 0, 3), 3).is_ok());
        for (bad, after) in [
            (page(&epoch, 1, 3), 3),
            (page(&epoch, 0, 2), 3),
            (page(&epoch, CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1 + 1, 20), 0),
            (page("EPOCH-not-hex-xx", 0, 0), 0),
            (page("abc", 0, 0), 0),
        ] {
            assert_eq!(bounded(bad, after), Err(LinkFailure::Malformed));
        }
    }
}
