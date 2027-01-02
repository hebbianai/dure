//! Asking every server, directly, what sessions it is running.
//!
//! After pairing the laptop is gone. There is no index, no broker and nothing
//! to ask "where are my sessions" — the phone holds a list of servers and it
//! talks to each of them itself, over its own SSH connection, with its own
//! pinned host key. This module is the fan-out.
//!
//! ## The failure this module exists to prevent
//!
//! **A missing session reads as a dead session.** If one box is slow, off the
//! network, or has no `hmux` on its `PATH`, the naive shape — gather what came
//! back, show it — produces a shorter list with nothing to distinguish it from
//! a correct one. The user sees that the agent they left running last night is
//! not there and concludes it died. So:
//!
//! - every server the census asks produces exactly one [`ServerReport`],
//!   always, including the ones that never answered and the ones that were
//!   never reached at all. The only servers it does not ask are those a paired
//!   computer is already listing for this phone ([`HubCoverage`]), whose rows
//!   come from that computer;
//! - a server that runs out of budget is [`ProbeOutcome::TimedOut`], not
//!   absent;
//! - a server the scheduler never got to before the overall deadline is
//!   [`ProbeOutcome::NotAttempted`], which is a different sentence from "that
//!   box did not answer" and belongs to a different fix.
//!
//! ## Not provisioned is not a protocol failure
//!
//! A box without `hmux` answers the exec channel with a shell's
//! `hmux: command not found` on stderr and closes. That is a complete, healthy
//! SSH session carrying a perfectly clear message, and reporting it as a
//! protocol or transport fault sends the user to look at the network. It is
//! classified as [`ProbeOutcome::NotProvisioned`], whose fix is on the server's
//! `PATH`.
//!
//! ## Why the scheduler is generic over the probe
//!
//! The interesting behaviour here is scheduling under two deadlines with
//! bounded parallelism, and none of it involves SSH. Taking the probe as a
//! closure is what makes "one wedged server does not remove the others" and
//! "every server is accounted for" testable at all — against a fake probe that
//! blocks, rather than against a lab that would have to be *made* to wedge.

use crate::catalog::DiscoveredSession;
use crate::relay::{RelayError, DEFAULT_LIST_BUDGET};
use crate::server_store::ServerEntry;
use dure_hub_protocol::offer::HostMachine;
use hmux_ssh_transport::{SshTransportError, SSH_HANDSHAKE};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How many servers this client dials at once.
///
/// Four, matching the desktop's own census width (`MAX_CENSUS_WORKERS`). The
/// bound is about the device, not the servers: each worker holds an SSH session
/// with its own tokio runtime and thread, and a phone that opens twenty at once
/// on a cellular link makes every one of them slower.
pub const MAX_PARALLEL_SERVERS: usize = 4;

/// How long the whole census may take before the remaining servers are
/// reported as unattempted.
///
/// Deliberately not `MAX_PARALLEL_SERVERS × per-server budget`: with more
/// servers than workers the queue is serial, and a user watching a spinner
/// should get a partial answer with the stragglers *named* rather than a
/// complete one eventually.
pub const CENSUS_BUDGET: Duration = Duration::from_secs(25);

/// How long the census gives one server to accept a connection.
///
/// The SSH open, handshake and authentication included, so it is several round
/// trips over a relayed tailnet path, not one. A server the phone cannot route
/// to (a LAN address away from home, a tailnet address with the VPN off) never
/// answers at all, and this, not the listing's own budget, is what it costs.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

/// How long a server this device could not reach is answered from memory after
/// its first miss. Each miss after it doubles the wait.
pub const RECALL_FIRST: Duration = Duration::from_secs(30);

/// The longest a server is answered from memory, and how long after a wait
/// ends a new miss still counts as the same run of them.
pub const RECALL_CAP: Duration = Duration::from_secs(300);

/// How long a paired computer's answer counts for which boxes it lists.
pub const COVERAGE_FRESH: Duration = Duration::from_secs(30);

/// What happened when this device asked one server.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum ProbeOutcome {
    Listed {
        sessions: Vec<DiscoveredSession>,
        /// 강제 명령이 실제로 적용됐는지, 게이트웨이가 관측해 보고한 값.
        ///
        /// 세션이 아니라 **연결**의 사실이라 여기 있다. `None`은 그 필드를
        /// 보내지 않는 예전 게이트웨이라 "모른다"는 뜻이고, 화면은 그것을
        /// `false`로 바꿔 말하지 않는다 — 멀쩡히 고정된 서버를 의심하게 만든다.
        forced_command_applied: Option<bool>,
    },
    /// SSH worked and `hmux` did not run. The fix is the server's `PATH` or its
    /// `authorized_keys` line, not its network.
    NotProvisioned { detail: String },
    /// This device cannot dial the server at all — no key stored, no pinned
    /// fingerprint. The fix is on the phone.
    NotConfigured { code: String, detail: String },
    /// The bytes did not get there, or the far end was not who it claimed.
    Unreachable { code: String, detail: String },
    /// The server answered the handshake and then did not finish.
    TimedOut { seconds: u64 },
    /// The census ran out of time before this server's turn came. Not the same
    /// sentence as "it did not answer", and not the same fix.
    NotAttempted,
}

impl ProbeOutcome {
    /// Sessions this outcome contributes to the merged list. Empty for every
    /// failure, so a caller cannot accidentally treat a failure as an empty
    /// server.
    #[must_use]
    pub fn sessions(&self) -> &[DiscoveredSession] {
        match self {
            Self::Listed { sessions, .. } => sessions,
            _ => &[],
        }
    }

    /// 강제 명령이 실제로 적용됐는지, 이 서버가 관측해 보고한 값.
    ///
    /// 대답하지 못한 서버는 `None`이다 — 물어보지 못한 것과 "적용되지 않았다"는
    /// 다르고, 후자로 말하면 닿지도 못한 서버를 안전하지 않다고 비난하게 된다.
    #[must_use]
    pub fn forced_command_applied(&self) -> Option<bool> {
        match self {
            Self::Listed {
                forced_command_applied,
                ..
            } => *forced_command_applied,
            _ => None,
        }
    }

    /// Whether this server actually answered. The UI needs this to decide
    /// between "no sessions anywhere" and "nothing answered", which are
    /// opposite messages.
    #[must_use]
    pub fn answered(&self) -> bool {
        matches!(self, Self::Listed { .. })
    }
}

/// What one census dial reported, and whether it was a miss worth not
/// dialing again for a while ([`CensusMemory`]).
#[derive(Clone, Debug)]
pub struct Dialed {
    outcome: ProbeOutcome,
    missed: bool,
}

impl Dialed {
    /// A dial that got an answer, or never left the phone: a listing, or a
    /// server this device cannot dial at all. Not for a failed dial, which
    /// goes through [`Self::failed`] so a timeout is judged.
    #[must_use]
    pub fn answered(outcome: ProbeOutcome) -> Self {
        Self {
            outcome,
            missed: false,
        }
    }

    /// A census dial that failed with `error`, with `left` of the census.
    #[must_use]
    pub fn failed(error: &RelayError, left: Duration) -> Self {
        Self {
            outcome: classify(error),
            missed: missed(error, left),
        }
    }
}

/// Whether a failed dial is one the box itself did not answer in time, with
/// every bound the census gives a server: its own SSH handshake ran out of
/// the whole connect bound, or its listing ran out of the whole listing
/// budget. A dial the census's own deadline (`left`) cut short says nothing
/// about the server, nor does one that ran out waiting behind another
/// caller's handshake or opening a channel on a pooled connection; a refusal
/// or a failed connection answers at once, so asking again costs nothing.
fn missed(error: &RelayError, left: Duration) -> bool {
    match error {
        RelayError::TimedOut { .. } => left >= DEFAULT_LIST_BUDGET,
        RelayError::Ssh(SshTransportError::Timeout { phase, .. }) => {
            *phase == SSH_HANDSHAKE && left >= CONNECT_TIMEOUT
        }
        _ => false,
    }
}

/// Classifies a relay failure into what the user should do about it.
///
/// The mapping is the point of this function: `hmux` missing and the network
/// being down are the same "the channel closed" event at the transport layer,
/// and they have nothing in common at the layer a person acts on.
#[must_use]
pub fn classify(error: &RelayError) -> ProbeOutcome {
    match error {
        RelayError::Gateway { detail } => ProbeOutcome::NotProvisioned {
            detail: detail.clone(),
        },
        RelayError::Configuration { code, detail } => ProbeOutcome::NotConfigured {
            code: (*code).to_string(),
            detail: detail.clone(),
        },
        RelayError::TimedOut { after } => ProbeOutcome::TimedOut {
            seconds: after.as_secs(),
        },
        other => ProbeOutcome::Unreachable {
            code: other.code().to_string(),
            detail: other.to_string(),
        },
    }
}

/// A server to ask, named well enough to report on without a second lookup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CensusTarget {
    pub server_id: String,
    pub server_label: String,
}

/// Exactly one of these per server in the list. Always.
#[derive(Clone, Debug, Serialize)]
pub struct ServerReport {
    pub server_id: String,
    pub server_label: String,
    pub outcome: ProbeOutcome,
}

/// Asks every target, at most `parallelism` at a time, inside `budget`.
///
/// Each probe is handed the time the census has left, so one started just
/// before the deadline cannot hold the census open past it.
///
/// Order of the returned reports matches the order of `targets`, so the UI
/// renders a stable list rather than one that reshuffles by whichever server
/// was quickest this time.
pub fn take_census<P>(
    targets: &[CensusTarget],
    parallelism: usize,
    budget: Duration,
    probe: P,
) -> Vec<ServerReport>
where
    P: Fn(&CensusTarget, Duration) -> ProbeOutcome + Sync,
{
    if targets.is_empty() {
        return Vec::new();
    }
    let deadline = Instant::now() + budget;
    let queue: Mutex<VecDeque<usize>> = Mutex::new((0..targets.len()).collect());
    let collected: Mutex<Vec<Option<ProbeOutcome>>> = Mutex::new(vec![None; targets.len()]);

    // `max(1)` because a parallelism of zero would drain nothing and report
    // every server as unattempted — a configuration mistake that would look
    // exactly like a total network outage.
    let workers = parallelism.clamp(1, targets.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let Some(index) = queue.lock().expect("census queue").pop_front() else {
                    return;
                };
                // Checked before starting, and what is left is the probe's to
                // spend: a worker that begins a 12-second dial one millisecond
                // before the deadline would otherwise hold the whole census
                // open for those 12 seconds.
                let left = deadline.saturating_duration_since(Instant::now());
                let outcome = if left.is_zero() {
                    ProbeOutcome::NotAttempted
                } else {
                    probe(&targets[index], left)
                };
                collected.lock().expect("census results")[index] = Some(outcome);
            });
        }
    });

    let mut collected = collected.into_inner().expect("census results");
    targets
        .iter()
        .enumerate()
        .map(|(index, target)| ServerReport {
            server_id: target.server_id.clone(),
            server_label: target.server_label.clone(),
            // `NotAttempted` rather than an `expect`: every worker writes its
            // slot before returning, so this is unreachable today. It stays a
            // total function because the failure it would otherwise produce —
            // a panic on a phone — is far worse than one over-cautious row,
            // and because "a server vanished from the report" is precisely the
            // outcome this module exists to make impossible.
            outcome: collected[index]
                .take()
                .unwrap_or(ProbeOutcome::NotAttempted),
        })
        .collect()
}

/// Servers this device recently could not reach, answered from memory instead
/// of dialed on every pull.
///
/// A box that is off, or on a network this device is not on, costs a whole
/// [`CONNECT_TIMEOUT`] each time it is asked, and a phone pulls to refresh far
/// more often than that box comes back. So after a miss the census reports the
/// same outcome without dialing, for [`RECALL_FIRST`], doubling on each further
/// miss up to [`RECALL_CAP`]. It is still reported every time: memory changes
/// how long the answer takes, never whether the server is in the list.
///
/// A miss belongs to the address that was dialed (`RelayTarget::address`), so
/// a server whose address changes is dialed at once. An answer to the census
/// or this device moving to other networks ends the wait, because each is a
/// reason the next dial may land; so does the person dialing the server
/// themselves, because whatever they were told is newer than the miss.
#[derive(Default)]
pub struct CensusMemory {
    state: Mutex<Recalled>,
}

#[derive(Default)]
struct Recalled {
    networks: Vec<String>,
    misses: HashMap<String, Miss>,
}

struct Miss {
    outcome: ProbeOutcome,
    streak: u32,
    until: Instant,
}

impl CensusMemory {
    /// Asks `probe` unless `address` is waiting out a miss, and remembers what
    /// it answered.
    pub fn ask(&self, address: &str, probe: impl FnOnce() -> Dialed) -> ProbeOutcome {
        if let Some(outcome) = self.recall(address, Instant::now()) {
            return outcome;
        }
        let dialed = probe();
        self.note(address, &dialed, Instant::now());
        dialed.outcome
    }

    /// Starts a census on the networks this device is on now. Any other set
    /// than the last census's forgets every miss.
    pub fn on_networks(&self, networks: Vec<String>) {
        let mut state = self.lock();
        if state.networks != networks {
            state.misses.clear();
            state.networks = networks;
        }
    }

    /// Forgets an address's misses: the person just dialed it themselves.
    pub fn forget(&self, address: &str) {
        self.lock().misses.remove(address);
    }

    /// What an address waiting out a miss reports, or `None` when it is due
    /// to be dialed.
    fn recall(&self, address: &str, now: Instant) -> Option<ProbeOutcome> {
        let state = self.lock();
        let miss = state.misses.get(address)?;
        (now < miss.until).then(|| miss.outcome.clone())
    }

    /// A miss lengthens the address's wait, or starts a new run of them when
    /// the last wait ended long ago; any other outcome ends it.
    fn note(&self, address: &str, dialed: &Dialed, now: Instant) {
        let mut state = self.lock();
        if !dialed.missed {
            state.misses.remove(address);
            return;
        }
        let streak = match state.misses.get(address) {
            Some(miss) if now < miss.until + RECALL_CAP => miss.streak + 1,
            _ => 1,
        };
        let wait = RECALL_FIRST
            .saturating_mul(1 << (streak - 1).min(16))
            .min(RECALL_CAP);
        state.misses.insert(
            address.to_string(),
            Miss {
                outcome: dialed.outcome.clone(),
                streak,
                until: now + wait,
            },
        );
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Recalled> {
        // A poisoned lock only means a census thread panicked mid-update; the
        // memory is advisory, so carry on with what it holds.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The boxes each paired computer listed sessions for in its last answer, so
/// the census does not dial a server whose rows that computer already brings.
///
/// A box the computer lists as out of its own reach is not covered: the phone
/// shows no row for it from the computer, and may well reach it itself. A
/// server counts as
/// covered only by a computer that granted it (`ServerEntry::granted_by`): the
/// box ids a computer lists are its own sidebar's server ids, which are the ids
/// it gave this phone. A computer that failed, or has not answered for
/// [`COVERAGE_FRESH`], covers nothing, so the phone dials its servers itself.
///
/// A full Host's own hub covers the servers this phone reaches as the account
/// it runs as (#2247): while it answers, that account's rows are its own.
#[derive(Default)]
pub struct HubCoverage {
    by_computer: Mutex<HashMap<String, Covered>>,
}

/// What a computer's latest ask said, dated by when that ask began: asks can
/// finish out of order, and an older one landing late must not undo a newer.
struct Covered {
    asked: Instant,
    boxes: Vec<String>,
    /// The account a full Host's own hub runs as.
    account: Option<HostMachine>,
}

impl HubCoverage {
    /// `computer`, asked at `asked`, answered listing `boxes`, as the account
    /// `account` when it is a full Host's own hub.
    pub fn answered(
        &self,
        computer: &str,
        asked: Instant,
        boxes: Vec<String>,
        account: Option<&HostMachine>,
    ) {
        self.record(
            computer,
            asked,
            Covered {
                asked,
                boxes,
                account: account.cloned(),
            },
        );
    }

    /// `computer`, asked at `asked`, did not answer, or was forgotten: it
    /// covers nothing until a later ask answers.
    pub fn failed(&self, computer: &str, asked: Instant) {
        self.record(
            computer,
            asked,
            Covered {
                asked,
                boxes: Vec::new(),
                account: None,
            },
        );
    }

    fn record(&self, computer: &str, asked: Instant, covered: Covered) {
        let mut by_computer = self.lock();
        if by_computer
            .get(computer)
            .is_some_and(|newer| newer.asked > asked)
        {
            return;
        }
        by_computer.insert(computer.to_string(), covered);
    }

    /// Whether `server`'s rows come from a paired computer that answered
    /// lately: one that granted it and lists its box, or a full Host's own hub
    /// that runs as the account this phone logs in as there and listed its
    /// sessions. A Host's hub whose own list failed answers with none, and
    /// leaves the server to this phone.
    pub fn covers(&self, server: &ServerEntry) -> bool {
        let now = Instant::now();
        self.covers_at(server.computer_id(), &server.granted_by, now)
            || self.holds_at(&server.username, &server.host_key_fingerprint, now)
    }

    fn holds_at(&self, user: &str, host_key_fingerprint: &str, now: Instant) -> bool {
        self.lock().values().any(|covered| {
            now.saturating_duration_since(covered.asked) < COVERAGE_FRESH
                && !covered.boxes.is_empty()
                && covered
                    .account
                    .as_ref()
                    .is_some_and(|account| account.is_reached_as(user, host_key_fingerprint))
        })
    }

    fn covers_at(&self, server_id: &str, granted_by: &[String], now: Instant) -> bool {
        let by_computer = self.lock();
        granted_by
            .iter()
            .filter_map(|computer| by_computer.get(computer))
            .any(|covered| {
                now.saturating_duration_since(covered.asked) < COVERAGE_FRESH
                    && covered.boxes.iter().any(|id| id == server_id)
            })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Covered>> {
        self.by_computer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::RemoteSession;
    use hmux_client::ClientError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn targets(count: usize) -> Vec<CensusTarget> {
        (0..count)
            .map(|index| CensusTarget {
                server_id: format!("srv-{index}"),
                server_label: format!("서버 {index}"),
            })
            .collect()
    }

    fn session(id: &str) -> DiscoveredSession {
        RemoteSession {
            host_liveness: None,
            launch_program: None,
            session_id: id.to_string(),
            session_name: None,
            workspace_id: "ws-1".to_string(),
            session_class: Default::default(),
            lifecycle: Default::default(),
            provider_id: "claude".to_string(),
            runner_principal: "kattpish".to_string(),
            runner_instance: "run-1".to_string(),
            channel_epoch: "1".to_string(),
            host_instance_id: "host-1".to_string(),
            terminal_epoch: "term-1".to_string(),
            capabilities: Vec::new(),
            failure: None,
        }
        .into()
    }

    #[test]
    fn every_target_produces_exactly_one_report_in_the_order_given() {
        let targets = targets(5);

        let reports = take_census(&targets, 2, Duration::from_secs(5), |target, _| {
            ProbeOutcome::Listed {
                forced_command_applied: None,
                sessions: vec![session(&target.server_id)],
            }
        });

        assert_eq!(reports.len(), 5);
        assert_eq!(
            reports
                .iter()
                .map(|report| report.server_id.as_str())
                .collect::<Vec<_>>(),
            vec!["srv-0", "srv-1", "srv-2", "srv-3", "srv-4"]
        );
    }

    /// The core requirement. One box that never answers must not remove the
    /// sessions on every other box — and must itself be named, not omitted.
    #[test]
    fn one_wedged_server_does_not_take_the_rest_of_the_list_with_it() {
        let targets = targets(3);

        let reports = take_census(&targets, 3, Duration::from_millis(150), |target, _| {
            if target.server_id == "srv-1" {
                std::thread::sleep(Duration::from_secs(3));
                return ProbeOutcome::TimedOut { seconds: 3 };
            }
            ProbeOutcome::Listed {
                forced_command_applied: None,
                sessions: vec![session(&target.server_id)],
            }
        });

        assert!(reports[0].outcome.answered());
        assert!(reports[2].outcome.answered());
        assert!(
            matches!(reports[1].outcome, ProbeOutcome::TimedOut { .. }),
            "the wedged server must be named: {:?}",
            reports[1].outcome
        );
    }

    /// A server the scheduler never reached is a different sentence from a
    /// server that did not answer, and the user acts on it differently.
    /// Reporting it at all is the whole point: silence would look like a box
    /// with no sessions.
    #[test]
    fn servers_the_budget_never_reached_are_named_rather_than_dropped() {
        let targets = targets(6);
        let attempts = AtomicUsize::new(0);

        let reports = take_census(&targets, 1, Duration::from_millis(120), |target, _| {
            attempts.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(80));
            ProbeOutcome::Listed {
                forced_command_applied: None,
                sessions: vec![session(&target.server_id)],
            }
        });

        assert_eq!(reports.len(), 6, "every server must appear");
        assert!(
            attempts.load(Ordering::SeqCst) < 6,
            "the budget should have stopped the queue"
        );
        assert!(
            reports
                .iter()
                .any(|report| matches!(report.outcome, ProbeOutcome::NotAttempted)),
            "{reports:?}"
        );
    }

    /// The bound that keeps a phone from opening one SSH session per server at
    /// once. Without it, a list of twenty servers is twenty simultaneous
    /// handshakes on a cellular link.
    #[test]
    fn no_more_than_the_permitted_number_of_servers_are_dialed_at_once() {
        let targets = targets(8);
        let live = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);

        take_census(&targets, 3, Duration::from_secs(10), |target, _| {
            let now = live.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
            live.fetch_sub(1, Ordering::SeqCst);
            ProbeOutcome::Listed {
                forced_command_applied: None,
                sessions: vec![session(&target.server_id)],
            }
        });

        assert!(peak.load(Ordering::SeqCst) <= 3, "{peak:?}");
    }

    /// A parallelism of zero would drain nothing and report a total outage.
    #[test]
    fn a_parallelism_of_zero_still_asks_every_server() {
        let targets = targets(2);

        let reports = take_census(&targets, 0, Duration::from_secs(5), |_, _| {
            ProbeOutcome::Listed {
                forced_command_applied: None,
                sessions: Vec::new(),
            }
        });

        assert!(reports.iter().all(|report| report.outcome.answered()));
    }

    #[test]
    fn an_empty_server_list_is_an_empty_census_not_a_panic() {
        assert!(take_census(&[], 4, Duration::from_secs(1), |_, _| {
            ProbeOutcome::NotAttempted
        })
        .is_empty());
    }

    /// A box without `hmux` answers with a shell error over a perfectly healthy
    /// SSH session. Calling that a protocol failure sends the user to look at
    /// the network.
    #[test]
    fn a_server_without_hmux_is_not_provisioned_rather_than_a_protocol_failure() {
        let outcome = classify(&RelayError::Gateway {
            detail: "bash: hmux: command not found".to_string(),
        });

        assert!(
            matches!(outcome, ProbeOutcome::NotProvisioned { .. }),
            "{outcome:?}"
        );
    }

    #[test]
    fn a_missing_key_is_the_phones_problem_not_the_servers() {
        let outcome = classify(&RelayError::Configuration {
            code: "relay_identity_missing",
            detail: "이 서버에 등록된 SSH 개인키가 없습니다".to_string(),
        });

        match outcome {
            ProbeOutcome::NotConfigured { code, .. } => assert_eq!(code, "relay_identity_missing"),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn a_session_level_refusal_is_reported_with_its_own_code() {
        let outcome = classify(&RelayError::Session(ClientError::MissingCapability {
            capability: "terminal_surface_v1",
        }));

        match outcome {
            ProbeOutcome::Unreachable { code, .. } => assert!(!code.is_empty()),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn a_timeout_keeps_its_own_classification() {
        let outcome = classify(&RelayError::TimedOut {
            after: Duration::from_secs(12),
        });

        assert!(
            matches!(outcome, ProbeOutcome::TimedOut { seconds: 12 }),
            "{outcome:?}"
        );
    }

    /// The census's time left goes to each probe, so the last one started
    /// cannot run past the deadline on a budget of its own.
    #[test]
    fn each_probe_is_handed_the_time_the_census_has_left() {
        let targets = targets(2);
        let budgets = Mutex::new(Vec::new());

        take_census(&targets, 1, Duration::from_secs(5), |_, left| {
            budgets.lock().unwrap().push(left);
            std::thread::sleep(Duration::from_millis(150));
            ProbeOutcome::NotAttempted
        });

        let budgets = budgets.into_inner().unwrap();
        assert_eq!(budgets.len(), 2, "{budgets:?}");
        assert!(budgets[0] <= Duration::from_secs(5), "{budgets:?}");
        assert!(
            budgets[1] <= budgets[0] - Duration::from_millis(150),
            "{budgets:?}"
        );
    }

    /// Every bound a census gives one server, as at the start of a census.
    const FULL: Duration = CENSUS_BUDGET;

    fn ssh_timeout(phase: &'static str) -> RelayError {
        RelayError::Ssh(SshTransportError::Timeout {
            phase,
            after: CONNECT_TIMEOUT,
        })
    }

    /// A dial that ran out of its whole connect bound.
    fn timed_out() -> Dialed {
        Dialed::failed(&ssh_timeout(SSH_HANDSHAKE), FULL)
    }

    /// Only a dial whose own handshake or listing spent its whole bound on the
    /// box is worth not repeating. A refusal or a failed connection answers at
    /// once, a dial the census's own deadline cut short says nothing about the
    /// server, and one that ran out waiting behind another caller's handshake,
    /// or opening a channel on a pooled connection, never dialed it.
    #[test]
    fn only_a_timeout_with_every_bound_is_a_miss() {
        let handshake = ssh_timeout(SSH_HANDSHAKE);
        let listing = RelayError::TimedOut {
            after: DEFAULT_LIST_BUDGET,
        };
        assert!(missed(&handshake, FULL));
        assert!(missed(&listing, FULL));

        assert!(!missed(
            &handshake,
            CONNECT_TIMEOUT - Duration::from_millis(1)
        ));
        assert!(!missed(
            &listing,
            DEFAULT_LIST_BUDGET - Duration::from_millis(1)
        ));
        assert!(!missed(
            &ssh_timeout("waiting for the shared SSH connection"),
            FULL
        ));
        assert!(!missed(&ssh_timeout("opening the SSH exec channel"), FULL));

        let answered = [
            RelayError::Ssh(SshTransportError::Connect {
                target: "seung@10.0.0.2:22".to_string(),
                detail: "connection refused".to_string(),
            }),
            RelayError::Ssh(SshTransportError::HostKeyRejected {
                target: "seung@10.0.0.2:22".to_string(),
                fingerprint: "SHA256:other".to_string(),
                advice: None,
            }),
            RelayError::Ssh(SshTransportError::Authentication {
                user: "seung".to_string(),
                agent: None,
            }),
            RelayError::Gateway {
                detail: "bash: hmux: command not found".to_string(),
            },
        ];
        assert!(
            !answered.iter().any(|error| missed(error, FULL)),
            "{answered:?}"
        );
    }

    #[test]
    fn a_miss_is_answered_from_memory_for_a_wait_that_doubles_up_to_the_cap() {
        let memory = CensusMemory::default();
        let start = Instant::now();

        memory.note("srv", &timed_out(), start);
        assert!(memory
            .recall("srv", start + RECALL_FIRST - Duration::from_secs(1))
            .is_some());
        assert!(memory.recall("srv", start + RECALL_FIRST).is_none());
        assert!(memory.recall("other", start).is_none());

        let again = start + RECALL_FIRST;
        memory.note("srv", &timed_out(), again);
        assert!(memory.recall("srv", again + RECALL_FIRST).is_some());
        assert!(memory.recall("srv", again + RECALL_FIRST * 2).is_none());

        for _ in 0..20 {
            memory.note("srv", &timed_out(), again);
        }
        assert!(memory
            .recall("srv", again + RECALL_CAP - Duration::from_secs(1))
            .is_some());
        assert!(memory.recall("srv", again + RECALL_CAP).is_none());

        // Long after that wait, a miss starts a new run.
        let later = again + RECALL_CAP * 3;
        memory.note("srv", &timed_out(), later);
        assert!(memory.recall("srv", later + RECALL_FIRST).is_none());
    }

    #[test]
    fn an_answer_or_other_networks_end_the_wait() {
        let memory = CensusMemory::default();
        let now = Instant::now();
        memory.on_networks(vec!["en0 192.168.0.5".to_string()]);

        memory.note("srv", &timed_out(), now);
        memory.note(
            "srv",
            &Dialed::answered(ProbeOutcome::Listed {
                forced_command_applied: None,
                sessions: Vec::new(),
            }),
            now,
        );
        assert!(
            memory.recall("srv", now).is_none(),
            "an answer to the census"
        );

        memory.note("srv", &timed_out(), now);
        memory.forget("srv");
        assert!(memory.recall("srv", now).is_none(), "the person dialed it");

        memory.note("srv", &timed_out(), now);
        memory.on_networks(vec!["en0 192.168.0.5".to_string()]);
        assert!(memory.recall("srv", now).is_some(), "the same networks");
        memory.on_networks(vec![
            "en0 192.168.0.5".to_string(),
            "utun4 100.64.0.7".to_string(),
        ]);
        assert!(memory.recall("srv", now).is_none(), "other networks");
    }

    /// While an address waits out a miss it is still reported, with the
    /// outcome that put it there, and not dialed; another address is.
    #[test]
    fn a_waiting_address_is_reported_without_a_dial() {
        let memory = CensusMemory::default();
        let dials = AtomicUsize::new(0);
        let probe = || {
            dials.fetch_add(1, Ordering::SeqCst);
            timed_out()
        };

        let first = memory.ask("seung@10.0.0.2:22", probe);
        let second = memory.ask("seung@10.0.0.2:22", probe);
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        assert_eq!(format!("{first:?}"), format!("{second:?}"));

        // The same server, edited to another address, is dialed at once.
        memory.ask("seung@100.64.0.9:22", probe);
        assert_eq!(dials.load(Ordering::SeqCst), 2);
    }

    /// A failed probe must contribute no sessions, so a caller merging the
    /// reports cannot turn a failure into "that server has nothing running".
    #[test]
    fn a_failed_probe_contributes_no_sessions_and_does_not_count_as_answered() {
        let outcome = ProbeOutcome::NotProvisioned {
            detail: "no hmux".to_string(),
        };

        assert!(outcome.sessions().is_empty());
        assert!(!outcome.answered());
    }

    #[test]
    fn each_build_is_listed_once_and_dialed_only_while_its_computer_is_away() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.json");
        let coverage = HubCoverage::default();
        for (computer, user) in [("studio", "alice"), ("laptop", "bob")] {
            let entry = serde_json::from_value(serde_json::json!({
                "id":"build", "label":"Build", "host":"example", "port":22,
                "username": user, "paired":true, "granted_by":[computer]
            }))
            .unwrap();
            crate::server_store::adopt(&path, vec![entry]).unwrap();
        }
        let rows = crate::server_store::load(&path).unwrap().servers;
        assert_eq!(rows.len(), 2);
        for (index, away) in ["studio", "laptop"].iter().enumerate() {
            let now = Instant::now();
            for computer in ["studio", "laptop"] {
                coverage.answered(computer, now, vec!["build".into()], None);
            }
            assert!(rows.iter().all(|row| coverage.covers(row)));
            coverage.failed(away, now);
            let dial: Vec<_> = rows.iter().filter(|row| !coverage.covers(row)).collect();
            assert_eq!(dial, [&rows[index]]);
        }
    }

    fn granted(computers: &[&str]) -> Vec<String> {
        computers
            .iter()
            .map(|computer| computer.to_string())
            .collect()
    }

    /// A server is left to its computer only while that computer granted it,
    /// lists its box, and answered recently.
    #[test]
    fn a_server_is_covered_only_by_a_computer_that_granted_it_and_lists_it() {
        let coverage = HubCoverage::default();
        let now = Instant::now();
        coverage.answered(
            "laptop",
            now,
            vec!["box-a".to_string(), "box-b".to_string()],
            None,
        );

        assert!(coverage.covers_at("box-a", &granted(&["laptop"]), now));
        assert!(!coverage.covers_at("box-c", &granted(&["laptop"]), now));
        assert!(!coverage.covers_at("box-a", &granted(&["desk"]), now));
        assert!(!coverage.covers_at("box-a", &granted(&[]), now));
        assert!(coverage.covers_at("box-a", &granted(&["desk", "laptop"]), now));
        assert!(!coverage.covers_at(
            "box-a",
            &granted(&["laptop"]),
            now + COVERAGE_FRESH + Duration::from_secs(1)
        ));
    }

    /// A computer that did not answer covers nothing, and the phone dials its
    /// servers itself.
    #[test]
    fn a_computer_that_failed_covers_nothing() {
        let coverage = HubCoverage::default();
        let now = Instant::now();
        coverage.answered("laptop", now, vec!["box-a".to_string()], None);
        coverage.failed("laptop", now + Duration::from_millis(1));

        assert!(!coverage.covers_at("box-a", &granted(&["laptop"]), Instant::now()));
    }

    /// Asks finish out of order. Only a later ask's outcome replaces an
    /// earlier one's, so an old answer landing late cannot cover a box a newer
    /// ask found gone, nor bring back a computer that failed or was forgotten.
    #[test]
    fn an_older_ask_landing_late_does_not_replace_a_newer_outcome() {
        let coverage = HubCoverage::default();
        let older = Instant::now();
        let newer = older + Duration::from_millis(5);
        let laptop = granted(&["laptop"]);

        coverage.failed("laptop", newer);
        coverage.answered("laptop", older, vec!["box-a".to_string()], None);
        assert!(!coverage.covers_at("box-a", &laptop, newer));

        coverage.answered(
            "laptop",
            newer + Duration::from_millis(5),
            vec!["box-a".to_string()],
            None,
        );
        assert!(coverage.covers_at("box-a", &laptop, newer));
        coverage.answered("laptop", older, Vec::new(), None);
        assert!(coverage.covers_at("box-a", &laptop, newer));
    }

    /// A full Host's own hub that answered lately covers the server this
    /// phone logs in to as the account it runs as, whoever granted it; another
    /// account there it does not.
    #[test]
    fn a_hosts_own_hub_covers_the_servers_of_its_account() {
        let coverage = HubCoverage::default();
        let key = dure_hub_protocol::fingerprint::of_der(b"an ssh host key");
        let account = HostMachine {
            user: "dev".into(),
            host_key_fingerprints: vec![key.clone()],
        };
        let now = Instant::now();
        coverage.answered("build-box", now, vec!["this-laptop".into()], Some(&account));

        assert!(coverage.holds_at("dev", &key, now));
        assert!(!coverage.holds_at("root", &key, now));
        assert!(!coverage.holds_at("dev", "SHA256:another", now));
        assert!(!coverage.holds_at("dev", &key, now + COVERAGE_FRESH + Duration::from_secs(1)));
        coverage.failed("build-box", now + Duration::from_millis(1));
        assert!(!coverage.holds_at("dev", &key, now + Duration::from_millis(1)));

        // A hub that answers with none of its sessions (its own list failed)
        // leaves the server to this phone's census.
        let later = now + Duration::from_millis(2);
        coverage.answered("build-box", later, Vec::new(), Some(&account));
        assert!(!coverage.holds_at("dev", &key, later));
    }
}
