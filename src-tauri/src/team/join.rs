//! A join this app runs as the joiner (contract D0 5.2-5.5). One link runs one
//! join. The join is kept in the sealed record (`record.rs`) with its keys
//! before anything goes to the host, and the link is spent there before frame
//! 1 goes out. The workspace is joined only when the host says active with
//! this device's own certificate, signed by the inviter, in a log this app
//! followed from the link's root key, and the person said that the inviter
//! heard the same number.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dure_hub_client::invite_link::{self as wrapping, InviteLinkError};
use dure_hub_client::team::{JoinCall, JoinRequest as HubRequest, TeamHost};
use dure_hub_client::HubClientError;
use dure_hub_protocol::team::{MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES};
use dure_team::conversation::check_called;
use dure_team::frame::FromHost;
use dure_team::host::feature::JOIN;
use dure_team::host::{
    Command, Hello, HostFrame, JoinerFrame, Newcomer, Refusal, Reply, RequestFrame, Route,
};
use dure_team::id::{
    ClientId, DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, OrgId, PrincipalId,
};
use dure_team::identity::{
    Change, CommittedJoin, Credential, HostFingerprint, IdentityKeys, JoinAnswer, JoinCode, Joiner,
    JoinerKeys, KeyUnavailable, LogEntry, Member, Membership, Opener, PublicKey, Random, Session,
    Signature, Signed, SigningInput, MEMBER_DEVICE,
};
use dure_team::invite_link::{InviteLink, InviteSeed};
use dure_team::principal::Standing;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::client::{
    host_fingerprint, team_host_at, written, ClientError, DeviceClient, Failed, Signer,
};
use super::keys::{verify, OrganizationKeys};
use super::keystore::Class;
use super::lock;
use super::management::NotManaged;
use super::membership::{revocation, Reading};
use super::pending::fresh_client_id;
use super::presence::{self, Action, PresenceError, Request};
use super::record::{Host, JoiningRecord, Kept, Organizations, Progress, RecordError};

/// How often a waiting app asks `hello`: every 3 seconds for two minutes,
/// then every 15 (5.3 step 2).
const FIRST_POLLS: Duration = Duration::from_secs(120);
const QUICK_POLL: Duration = Duration::from_secs(3);
const SLOW_POLL: Duration = Duration::from_secs(15);

/// How often the host may be silent in a row before a join that this
/// device's certificate does not hold yet gives up (9.4).
const SILENCES: u8 = 3;

/// The longest a busy host's word holds a join back before it is asked
/// again.
const MAX_BUSY_MS: u64 = 60 * 60 * 1_000;

/// How long an ended join is kept after its invite ran out: it keeps the
/// link from being run again while the link could still be used.
const ENDED_KEPT_MS: u64 = 24 * 60 * 60 * 1_000;

/// A join, as this app keeps it from the moment its keys are made.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Joining {
    /// Trusted from the link, and covered by the code.
    pub(super) organization: OrgId,
    /// From the link, for the join's dials: the fingerprint is trusted from it.
    pub(super) host: Host,
    /// Trusted from the link, and covered by the code.
    pub(super) root_key: PublicKey,
    pub(super) invite: InviteId,
    /// The public half of the link's seed. The seed itself is kept nowhere:
    /// the three frames run in one connection, and a join cut short in them
    /// ends.
    pub(super) invite_key: PublicKey,
    /// The link's hints, shown while it waits. The workspace's name is the
    /// one the person chose to join, so it is the one its record keeps.
    pub(super) organization_name: String,
    pub(super) inviter_name: String,
    /// When the invite ends, as the link hints; the host's clock decides.
    pub(super) expires_at_ms: u64,
    /// As this person chose it.
    pub(super) display_name: String,
    pub(super) person_key: PublicKey,
    pub(super) device_key: PublicKey,
    pub(super) keystore_class: KeystoreClass,
    /// What this app committed to. It goes to the host only once this app
    /// holds an answer, and is never used twice.
    pub(super) random: Random,
    pub(super) stage: Stage,
    /// Condition 1 of 5.5 held: the host said active with this device's own
    /// certificate, and the log this app followed holds it.
    #[serde(default)]
    pub(super) admitted: bool,
    /// Condition 2 of 5.5: the person said that the inviter heard the same
    /// number.
    #[serde(default)]
    pub(super) matched: bool,
    /// An ended join the person took off the list. It is kept until its
    /// invite ran out, so the link is not run again.
    #[serde(default)]
    pub(super) dismissed: bool,
    /// How far this device's key came, from its first hello on.
    #[serde(default)]
    pub(super) progress: Progress,
    /// The host, inside the session the link's fingerprint pins, gave
    /// another route than the link's: the workspace keeps the host's, and
    /// the person is told.
    #[serde(default)]
    pub(super) route_changed: bool,
}

/// The random is the joiner's own until it reveals it: never printed.
impl fmt::Debug for Joining {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Joining")
            .field("organization", &self.organization)
            .field("invite", &self.invite)
            .field("stage", &self.stage)
            .field("admitted", &self.admitted)
            .field("matched", &self.matched)
            .field("dismissed", &self.dismissed)
            .finish_non_exhaustive()
    }
}

/// How far a join came.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "stage",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Stage {
    /// Its keys are made and kept. Nothing was written to the host yet, so
    /// the link may be tried again.
    Made,
    /// The link is spent: frame 1 may have gone out, and nothing runs a join
    /// with that link again (5.2).
    Spent,
    /// The host named this device in its challenge, which held.
    Named { named: Named },
    /// The inviter's answer, checked and kept: the first that held, and never
    /// another (5.3 step 2).
    Answered {
        named: Named,
        answer: Box<JoinAnswer>,
        /// The host took this app's random.
        revealed: bool,
        /// What the reveal is sent under, each time the same (9.4).
        reveal_id: ClientId,
    },
    /// It ended without joining, and its keys are dropped.
    Ended { reason: String },
}

/// What the host's challenge named, after the checks of 5.2 held.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub(super) principal: PrincipalId,
    pub(super) device: DeviceId,
    /// The inviting owner's certificate, as frame 2 led to it from the root
    /// key: whose answer, and whose certificate of this person, this app
    /// takes.
    pub(super) inviter: Member,
    /// The host's choice, once it answered frame 3.
    #[serde(default)]
    pub(super) handle: Option<Handle>,
}

impl Joining {
    /// What this app committed to, which opens the commitment.
    pub fn joiner_keys(&self) -> JoinerKeys {
        JoinerKeys {
            invite_key: self.invite_key,
            person_key: self.person_key,
            device_key: self.device_key,
            random: self.random,
        }
    }

    /// What the host named, once it did.
    pub fn named(&self) -> Option<&Named> {
        match &self.stage {
            Stage::Named { named } | Stage::Answered { named, .. } => Some(named),
            Stage::Made | Stage::Spent | Stage::Ended { .. } => None,
        }
    }

    /// The number to read out, once this app holds the inviter's answer
    /// (5.4): from the link's fingerprint and root key, its own keys and
    /// random, and the answer's random.
    pub fn code(&self) -> Option<JoinCode> {
        let Stage::Answered { answer, .. } = &self.stage else {
            return None;
        };
        let fingerprint = host_fingerprint(&self.host.fingerprint).ok()?;
        Some(JoinCode::of(
            &fingerprint,
            &self.organization,
            &self.root_key,
            &self.joiner_keys(),
            &answer.random,
        ))
    }

    /// What this join asks the host with: the request frame 3 carries, and
    /// the answer covers.
    fn joiner(&self, named: &Named) -> Result<Joiner, ClientError> {
        Ok(Joiner {
            principal: named.principal.clone(),
            device: named.device.clone(),
            person_key: self.person_key,
            device_key: self.device_key,
            display_name: self.display_name.clone(),
            device_kind: desktop()?,
            keystore_class: self.keystore_class.clone(),
        })
    }

    fn keys(&self, organizations: &Organizations) -> Result<OrganizationKeys, ClientError> {
        OrganizationKeys::open(
            organizations.keystore(),
            &self.keystore_class,
            self.person_key,
            self.device_key,
        )
        .map_err(ClientError::from)
    }
}

/// Why a join did not go on, as a window is told it.
#[derive(Debug)]
pub enum Stopped {
    /// The app's own reason: `link.*`, `display_name.*`, `invalid_name.*` or
    /// `join.*`.
    App(&'static str),
    /// The host refused, as it wrote it.
    Host(Value),
    Client(Failed),
}

impl From<Failed> for Stopped {
    fn from(failed: Failed) -> Self {
        Self::Client(failed)
    }
}

impl From<ClientError> for Stopped {
    fn from(error: ClientError) -> Self {
        Self::Client(error.into())
    }
}

impl From<RecordError> for Stopped {
    fn from(error: RecordError) -> Self {
        ClientError::from(error).into()
    }
}

/// What this process knows of the joins it runs, beside their records.
#[derive(Debug, Default)]
pub struct JoinState {
    /// Joins whose three frames run now: nothing else touches them.
    in_flight: Mutex<HashSet<String>>,
    /// When each waiting join was first asked about, and how often in a row
    /// the host was silent since it last answered.
    polls: Mutex<HashMap<String, Polls>>,
    /// Joins made organizations in this process, until the person takes
    /// them off the list.
    joined: Mutex<HashMap<String, Joined>>,
    /// Whether the task that asks after waiting joins runs, and whether it
    /// was told of a change since it last looked.
    running: Mutex<Running>,
    woken: Condvar,
}

#[derive(Debug, Default)]
struct Running {
    running: bool,
    woken: bool,
}

#[derive(Clone, Copy, Debug)]
struct Polls {
    since: Instant,
    silent: u8,
}

/// A join that became an organization this device belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Joined {
    pub organization: OrgId,
    pub organization_name: String,
    pub inviter_name: String,
    pub display_name: String,
    /// The workspace keeps the route its host stated, not the link's.
    pub route_changed: bool,
}

/// Marks a join as running its three frames while it lives.
struct Flight<'a> {
    state: &'a JoinState,
    id: String,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        lock(&self.state.in_flight).remove(&self.id);
    }
}

impl JoinState {
    fn flying(&self, id: &str) -> Flight<'_> {
        lock(&self.in_flight).insert(id.to_owned());
        Flight {
            state: self,
            id: id.to_owned(),
        }
    }

    fn is_flying(&self, id: &str) -> bool {
        lock(&self.in_flight).contains(id)
    }

    /// The joins made organizations in this process, by the join's name.
    pub fn joined(&self) -> Vec<(String, Joined)> {
        let mut joined: Vec<_> = lock(&self.joined)
            .iter()
            .map(|(id, joined)| (id.clone(), joined.clone()))
            .collect();
        joined.sort_by(|a, b| a.0.cmp(&b.0));
        joined
    }

    /// Says whether the caller is to start the task. One that runs is told
    /// to look again instead.
    pub fn begin_running(&self) -> bool {
        let mut running = lock(&self.running);
        if running.running {
            running.woken = true;
            self.woken.notify_all();
            return false;
        }
        *running = Running {
            running: true,
            woken: false,
        };
        true
    }

    /// The task found nothing waiting. It ends, unless it was told of a
    /// change meanwhile: then it looks again.
    pub fn finish(&self) -> bool {
        let mut running = lock(&self.running);
        if running.woken {
            running.woken = false;
            return false;
        }
        running.running = false;
        true
    }

    /// Tells a task that runs to look again.
    pub fn wake(&self) {
        let mut running = lock(&self.running);
        if running.running {
            running.woken = true;
            self.woken.notify_all();
        }
    }

    /// Waits until `after` has passed, or the task is told of a change.
    pub fn wait_until(&self, after: Duration) {
        let running = lock(&self.running);
        let (mut running, _) = self
            .woken
            .wait_timeout_while(running, after, |running| !running.woken)
            .unwrap_or_else(PoisonError::into_inner);
        running.woken = false;
    }

    /// When a waiting join is next asked about.
    pub fn next_poll(&self, id: &str) -> Duration {
        match lock(&self.polls).get(id) {
            Some(polls) if polls.since.elapsed() >= FIRST_POLLS => SLOW_POLL,
            _ => QUICK_POLL,
        }
    }

    /// Counts one silence, and says whether the host was silent often
    /// enough in a row to give up.
    fn silent(&self, id: &str) -> bool {
        let mut polls = lock(&self.polls);
        let polls = polls.entry(id.to_owned()).or_insert_with(Polls::new);
        polls.silent = polls.silent.saturating_add(1);
        polls.silent >= SILENCES
    }

    fn answered(&self, id: &str) {
        lock(&self.polls)
            .entry(id.to_owned())
            .or_insert_with(Polls::new)
            .silent = 0;
    }

    fn done(&self, id: &str) {
        lock(&self.polls).remove(id);
    }
}

impl Polls {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            silent: 0,
        }
    }
}

/// Why a pasted link is not one to join with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkRefused {
    Malformed,
    /// A link of a later version: this build has to be updated.
    Newer,
    /// An organization this app already belongs to, or joins with another
    /// link (2.2).
    Held,
    /// This app ran a join with this link already (5.2).
    Spent,
    /// Its hint says it ran out.
    Expired,
}

impl LinkRefused {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "link.malformed",
            Self::Newer => "link.newer",
            Self::Held => "link.held",
            Self::Spent => "link.spent",
            Self::Expired => "link.expired",
        }
    }
}

/// What a pasted link says, read before any key is made or any host is
/// dialed. Every name in it is a hint: the invite the host proves is what
/// counts.
pub fn read_link(
    organizations: &Organizations,
    text: &str,
    now_ms: u64,
) -> Result<InviteLink, LinkRefused> {
    let document = wrapping::unwrap(text.trim()).map_err(|error| match error {
        InviteLinkError::LaterVersion => LinkRefused::Newer,
        InviteLinkError::NotAnInvite | InviteLinkError::Damaged => LinkRefused::Malformed,
    })?;
    let link = InviteLink::read(&document).map_err(|_| LinkRefused::Malformed)?;
    if host_fingerprint(&link.host_fingerprint).is_err() {
        return Err(LinkRefused::Malformed);
    }
    if link.expires_at_ms <= now_ms {
        return Err(LinkRefused::Expired);
    }
    // A record that can't be read is read as one that holds it: nothing is
    // joined twice because a check failed.
    match organizations.find(&link.organization_id) {
        Ok(None) => {}
        Ok(Some(_)) | Err(_) => return Err(LinkRefused::Held),
    }
    let joinings = organizations.joinings().map_err(|_| LinkRefused::Held)?;
    // This link's own join first, whatever came of it: it is never run
    // again (5.2).
    if joinings
        .iter()
        .any(|record| record.joining().invite == link.invite_id)
    {
        return Err(LinkRefused::Spent);
    }
    // A join of that workspace that goes on holds it. One that ended keeps
    // only its own link from being run again: someone can be invited anew
    // after a code that did not match.
    let running = joinings.iter().any(|record| {
        let joining = record.joining();
        joining.organization == link.organization_id
            && !matches!(joining.stage, Stage::Ended { .. })
    });
    if running {
        return Err(LinkRefused::Held);
    }
    Ok(link)
}

/// Whether a display name may be joined with: a name a person could be
/// called by, and nothing that could be read as a code (4.7 rule 1).
fn check_display_name(name: &str) -> Result<(), &'static str> {
    if presence::holds_a_number(name) {
        return Err("display_name.digits");
    }
    check_called(name).map_err(|why| match why {
        "too_long" => "display_name.long",
        "empty" => "invalid_name.empty",
        "not_one_line" => "invalid_name.not_one_line",
        _ => "invalid_name.invisible_character",
    })
}

/// The three frames of a join, through the relay to the host (5.2). The
/// tests have their own.
pub(super) trait JoinCalls: Send + Sync {
    /// Opens a join with the `inv1` hello `sign` makes. When this fails,
    /// nothing of the join was written.
    fn open(
        &self,
        host: &TeamHost,
        sign: Signer<'_>,
    ) -> Result<Box<dyn Committing>, HubClientError>;
}

/// A join the host opened.
pub(super) trait Committing: Send {
    /// Writes frame 1 and reads frame 2. This spends the invite.
    fn commit(
        self: Box<Self>,
        commit: &[u8],
    ) -> Result<(Vec<u8>, Box<dyn Requesting>), HubClientError>;
}

/// A join the host named.
pub(super) trait Requesting: Send {
    /// Writes frame 3 and reads the host's `joined`.
    fn request(self: Box<Self>, request: &[u8]) -> Result<Vec<u8>, HubClientError>;
}

/// The calls, through the relay to the host.
pub(super) struct Hub;

impl JoinCalls for Hub {
    fn open(
        &self,
        host: &TeamHost,
        sign: Signer<'_>,
    ) -> Result<Box<dyn Committing>, HubClientError> {
        JoinCall::open(host, sign).map(|call| Box::new(call) as Box<dyn Committing>)
    }
}

impl Committing for JoinCall {
    fn commit(
        self: Box<Self>,
        commit: &[u8],
    ) -> Result<(Vec<u8>, Box<dyn Requesting>), HubClientError> {
        let (challenge, request) = JoinCall::commit(*self, commit)?;
        Ok((challenge, Box::new(request)))
    }
}

impl Requesting for HubRequest {
    fn request(self: Box<Self>, request: &[u8]) -> Result<Vec<u8>, HubClientError> {
        HubRequest::request(*self, request)
    }
}

/// The invite's key, held only while the three frames run.
struct InviteKeys {
    pair: Ed25519KeyPair,
    public: PublicKey,
}

impl InviteKeys {
    fn of(seed: &InviteSeed) -> Option<Self> {
        let pair = Ed25519KeyPair::from_seed_unchecked(seed.as_bytes()).ok()?;
        let public = PublicKey::from_bytes(pair.public_key().as_ref().try_into().ok()?).ok()?;
        Some(Self { pair, public })
    }
}

impl IdentityKeys for InviteKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        verify(key, input.as_bytes(), signature)
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        if *key != self.public {
            return Err(KeyUnavailable);
        }
        let signature = self.pair.sign(input.as_bytes());
        Ok(Signature::new(
            signature.as_ref().try_into().map_err(|_| KeyUnavailable)?,
        ))
    }
}

/// Starts the one join a link allows, and runs its three frames (5.2).
///
/// A failure before frame 1 drops the join and its keys, and the link may
/// be tried again. From frame 1 on the link is spent: a join the host did
/// not take ends, and one it may hold waits for its hellos to say.
pub(super) fn start(
    client: &DeviceClient,
    calls: &dyn JoinCalls,
    state: &JoinState,
    link: &str,
    display_name: &str,
    now_ms: u64,
) -> Result<JoiningRecord, Stopped> {
    let organizations = &client.organizations;
    let link = read_link(organizations, link, now_ms).map_err(|why| Stopped::App(why.as_str()))?;
    check_display_name(display_name).map_err(Stopped::App)?;
    let invite =
        InviteKeys::of(&link.invite_key).ok_or(Stopped::App(LinkRefused::Malformed.as_str()))?;
    let host = Host {
        relay_endpoint: link.relay.clone(),
        server_id: link.server_id.clone(),
        fingerprint: link.host_fingerprint.clone(),
    };
    let route = team_host_at(&host, &link.organization_id)?;
    let fingerprint = host_fingerprint(&host.fingerprint)?;

    let keys = OrganizationKeys::generate(organizations.keystore()).map_err(ClientError::from)?;
    let joining = Joining {
        organization: link.organization_id.clone(),
        host,
        root_key: link.root_key,
        invite: link.invite_id.clone(),
        invite_key: invite.public,
        organization_name: link.organization_name.clone(),
        inviter_name: link.inviter_name.clone(),
        expires_at_ms: link.expires_at_ms,
        display_name: display_name.to_owned(),
        person_key: *keys.person(),
        device_key: *keys.device(),
        keystore_class: keys.class(),
        random: draw()?,
        stage: Stage::Made,
        admitted: false,
        matched: false,
        dismissed: false,
        progress: Progress::default(),
        route_changed: false,
    };
    let record = match organizations.add_joining(joining) {
        Ok(record) => record,
        Err(error) => {
            // Nothing names the keys yet.
            let _ = keys.forget();
            return Err(match error {
                RecordError::Exists => Stopped::App(LinkRefused::Held.as_str()),
                error => error.into(),
            });
        }
    };
    let _flight = state.flying(record.id());

    let sign = invite_hello(&invite, &link.invite_id, &link.organization_id, fingerprint);
    let call = match calls.open(&route, sign) {
        Ok(call) => call,
        Err(error) => {
            // Frame 1 was not written: the link may be tried again.
            let _ = organizations.forget_joining(&record);
            return Err(ClientError::Hub(error).into());
        }
    };
    // Spent before frame 1 goes out. If that can't be kept, nothing goes.
    let made = |joining: &Joining| joining.stage == Stage::Made;
    let record = match organizations.update_joining(&record, made, |joining| {
        joining.stage = Stage::Spent;
    }) {
        Ok((record, ())) => record,
        Err(error) => {
            drop(call);
            let _ = organizations.forget_joining(&record);
            return Err(error.into());
        }
    };
    let commitment = record.joining().joiner_keys().commitment();
    let commit = written(&JoinerFrame::Commit { commitment }, MAX_TEAM_SMALL_BYTES)?;
    let (challenge, requesting) = match call.commit(&commit) {
        Ok(answered) => answered,
        Err(error) => return Err(end_for(organizations, &record, &error)),
    };

    let Some((named, invite_ends_at_ms)) = checked(&challenge, record.joining(), &invite) else {
        return Err(end(organizations, &record, "join.mismatch"));
    };
    // The ids are kept before frame 3: a host that took it holds a device
    // this app can then ask as. The invite's own end, as its maker signed
    // it, keeps the record no shorter than the link could be used.
    let spent = |joining: &Joining| joining.stage == Stage::Spent;
    let (record, ()) = organizations.update_joining(&record, spent, |joining| {
        joining.stage = Stage::Named {
            named: named.clone(),
        };
        joining.expires_at_ms = joining.expires_at_ms.max(invite_ends_at_ms);
    })?;
    let request = request(record.joining(), &named, &keys, &invite)?;
    match requesting.request(&request) {
        Ok(frame) => match serde_json::from_slice::<HostFrame>(&frame) {
            Ok(HostFrame::Joined { handle }) => {
                let (record, ()) = organizations.update_joining(&record, is_named, |joining| {
                    if let Stage::Named { named } = &mut joining.stage {
                        named.handle = Some(handle);
                    }
                })?;
                Ok(record)
            }
            // The host broke the contract; its hellos say what it holds.
            _ => Ok(record),
        },
        Err(HubClientError::Refused(frame)) => Err(end_refused(organizations, &record, &frame)),
        // The host may hold it: its hellos say.
        Err(_) => Ok(record),
    }
}

/// The token of an `inv1` hello: the invite's key over this TLS session.
fn invite_hello<'a>(
    invite: &'a InviteKeys,
    id: &'a InviteId,
    organization: &'a OrgId,
    host: HostFingerprint,
) -> Signer<'a> {
    Box::new(move |exported| {
        let session = Session {
            organization: organization.clone(),
            host,
            exported: *exported,
        };
        Credential::sign(Opener::Invite(id.clone()), &session, invite, &invite.public)
            .map(|credential| credential.to_string())
            .map_err(|_| ClientError::NotSigned.to_string())
    })
}

/// What frame 2 names, when its checks hold (5.2): the owners lead from the
/// link's root key to the inviter, who made the invite whose key the link
/// has, and the device it names is a member's device.
fn checked(challenge: &[u8], joining: &Joining, invite: &InviteKeys) -> Option<(Named, u64)> {
    let HostFrame::Challenge(challenge) = serde_json::from_slice(challenge).ok()? else {
        return None;
    };
    let inviter = challenge.introduction().inviter(
        &joining.organization,
        &joining.root_key,
        &joining.invite_key,
        invite,
    )?;
    if !challenge.device.as_str().starts_with(MEMBER_DEVICE) {
        return None;
    }
    let named = Named {
        principal: challenge.principal.clone(),
        device: challenge.device.clone(),
        inviter: inviter.clone(),
        handle: None,
    };
    Some((named, challenge.invite.statement.expires_at_ms))
}

/// Frame 3: the keys, the device certificate and the join request, signed
/// over the ids of frame 2.
fn request(
    joining: &Joining,
    named: &Named,
    keys: &OrganizationKeys,
    invite: &InviteKeys,
) -> Result<Vec<u8>, ClientError> {
    let joiner = joining.joiner(named)?;
    let organization = &joining.organization;
    let device = Signed::sign(joiner.device(), organization, keys, &joining.person_key)
        .map_err(|_| ClientError::NotSigned)?;
    let request = Signed::sign(joiner.clone(), organization, invite, &invite.public)
        .map_err(|_| ClientError::NotSigned)?;
    let frame = JoinerFrame::Request(Box::new(RequestFrame {
        joiner: Newcomer {
            display_name: joiner.display_name,
            person_key: joiner.person_key,
            device_key: joiner.device_key,
            device_kind: joiner.device_kind,
            keystore_class: joiner.keystore_class,
        },
        device_certificate: device.signature,
        join_request: request.signature,
    }));
    written(&frame, MAX_TEAM_REQUEST_BYTES)
}

/// Ends a join whose frame 1 may have gone out, by what ended its call.
fn end_for(
    organizations: &Organizations,
    record: &JoiningRecord,
    error: &HubClientError,
) -> Stopped {
    match error {
        HubClientError::Refused(frame) => end_refused(organizations, record, frame),
        _ => end(organizations, record, "join.silent"),
    }
}

/// Ends a join the host refused, by its reason.
fn end_refused(organizations: &Organizations, record: &JoiningRecord, frame: &[u8]) -> Stopped {
    let refusal = match serde_json::from_slice::<FromHost<Value, Value>>(frame) {
        Ok(FromHost::Refused { document }) => document,
        _ => Value::Null,
    };
    let code = refusal
        .get("refused")
        .and_then(Value::as_str)
        .filter(|code| is_code(code))
        .unwrap_or("refused");
    let _ = ended(organizations, record, code);
    Stopped::Host(refusal)
}

/// Ends a join for the app's own reason.
fn end(organizations: &Organizations, record: &JoiningRecord, reason: &'static str) -> Stopped {
    match ended(organizations, record, reason) {
        Ok(_) => Stopped::App(reason),
        Err(error) => error.into(),
    }
}

/// Keeps a join as ended, then drops its keys (`Organizations::end_joining`).
/// One that ended already is not ended again.
fn ended(
    organizations: &Organizations,
    record: &JoiningRecord,
    reason: &str,
) -> Result<JoiningRecord, RecordError> {
    organizations.end_joining(
        record.id(),
        reason,
        |joining| !matches!(joining.stage, Stage::Ended { .. }),
        |_| {},
    )
}

fn is_named(joining: &Joining) -> bool {
    matches!(joining.stage, Stage::Named { .. })
}

fn is_answered(joining: &Joining) -> bool {
    matches!(joining.stage, Stage::Answered { .. })
}

/// A refusal's reason, as a record keeps it: a name and nothing else.
fn is_code(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.".contains(&byte))
}

/// What one look at a waiting join came to.
#[derive(Debug)]
pub enum Stepped {
    /// Still waiting: asked again after this long.
    Waiting(Duration),
    /// It ended, or is not one to ask about.
    Done,
    /// The workspace is joined.
    Joined,
}

/// Asks the host once about a join that waits (5.3 step 2, 5.5), and goes
/// on as far as its answer allows.
pub(super) fn step(
    client: &DeviceClient,
    state: &JoinState,
    id: &str,
    now_ms: u64,
) -> Result<Stepped, Failed> {
    let organizations = &client.organizations;
    if state.is_flying(id) {
        return Ok(Stepped::Waiting(QUICK_POLL));
    }
    let record = match organizations.find_joining(id) {
        Ok(record) => record,
        Err(RecordError::Missing) => {
            state.done(id);
            return Ok(Stepped::Done);
        }
        Err(error) => return Err(ClientError::from(error).into()),
    };
    match &record.joining().stage {
        // Left by a stop in the three frames: nothing of it can go on.
        Stage::Made => {
            organizations
                .forget_joining(&record)
                .map_err(ClientError::from)?;
            state.done(id);
            return Ok(Stepped::Done);
        }
        // Only as it is still: a join whose three frames go on meanwhile is
        // not ended from under them.
        Stage::Spent => {
            let still = |joining: &Joining| joining.stage == Stage::Spent;
            match organizations.end_joining(id, "join.silent", still, |_| {}) {
                Ok(_) | Err(RecordError::Changed) => {}
                Err(error) => return Err(ClientError::from(error).into()),
            }
            state.done(id);
            return Ok(Stepped::Done);
        }
        // Keys an end that stopped did not drop go now.
        Stage::Ended { .. } => {
            organizations
                .drop_joining_keys(&record)
                .map_err(ClientError::from)?;
            sweep(organizations, &record, now_ms)?;
            state.done(id);
            return Ok(Stepped::Done);
        }
        Stage::Named { .. } | Stage::Answered { .. } => {}
    }
    let Some(kept) = record.kept() else {
        return Ok(Stepped::Done);
    };
    let hello = match client.hello(&kept) {
        Ok(answered) => answered.document,
        Err(failed) => return failed_hello(client, state, &record, &kept, failed),
    };
    state.answered(id);
    let record = take_answer(client, &record, &hello)?;
    // A reveal the host did not take now is sent again at the next look; it
    // keeps nothing else from going on.
    let record = match reveal(client, &record) {
        Ok(revealed) => revealed,
        Err(_) => record,
    };
    let record = admit(client, &record, &hello)?;
    if promote(client, state, &record)?.is_some() {
        return Ok(Stepped::Joined);
    }
    Ok(Stepped::Waiting(state.next_poll(id)))
}

/// A hello the host did not answer as it should. Before this device's
/// certificate held, a refusal or a third silence in a row ends the join
/// (5.5); after, only section 11 or the person does.
fn failed_hello(
    client: &DeviceClient,
    state: &JoinState,
    record: &JoiningRecord,
    kept: &Kept,
    failed: Failed,
) -> Result<Stepped, Failed> {
    let organizations = &client.organizations;
    let id = record.id();
    let refusal = match &failed.error {
        ClientError::Refused(document) => serde_json::from_value::<Refusal>(document.clone()).ok(),
        _ => None,
    };
    // A busy host is asked again once it said, never sooner than the next
    // look (9.6, 11).
    if let Some(Refusal::Busy { retry_after_ms }) = refusal {
        let asked = Duration::from_millis(retry_after_ms.min(MAX_BUSY_MS));
        return Ok(Stepped::Waiting(asked.max(state.next_poll(id))));
    }
    if record.joining().admitted {
        // Once condition 1 held, only the log removes this device (section
        // 11): a host that says so with a proof is followed with it, and a
        // removal it proves ends the join as it ends an organization.
        if let Some((proof, _)) = revocation(&failed) {
            if let Ok(Reading::Removed) = client.follow_after(kept, Some(proof)) {
                state.done(id);
                return Ok(Stepped::Done);
            }
        }
        return Ok(Stepped::Waiting(state.next_poll(id)));
    }
    // Only the inviter turning it away, or the host's own closing three
    // times in a row (9.4), ends a join that waits (5.5); the person may
    // cancel it. A lost connection, a relay, this computer's keystore or
    // any other refusal says nothing of it.
    let reason = match (&failed.error, refusal) {
        (_, Some(Refusal::JoinRefused)) => "join_refused",
        (ClientError::Hub(HubClientError::Silent), _) if state.silent(id) => "join.silent",
        _ => return Ok(Stepped::Waiting(state.next_poll(id))),
    };
    ended(organizations, record, reason).map_err(ClientError::from)?;
    state.done(id);
    Ok(Stepped::Done)
}

/// Keeps the first answer that holds (5.3 step 2): the answering device's
/// certificate verifies under the inviter's key from frame 2, and the answer
/// over this app's own commitment, ids, keys and names.
fn take_answer(
    client: &DeviceClient,
    record: &JoiningRecord,
    hello: &Hello,
) -> Result<JoiningRecord, Failed> {
    let joining = record.joining();
    let (Stage::Named { named }, Some(answered)) = (&joining.stage, &hello.join) else {
        return Ok(record.clone());
    };
    let joiner = joining.joiner(named)?;
    let commitment = joining.joiner_keys().commitment();
    let own = CommittedJoin {
        invite_key: &joining.invite_key,
        commitment: &commitment,
        joiner: &joiner,
    };
    let keys = joining.keys(&client.organizations)?;
    if !answered
        .answer
        .holds(&own, &named.inviter, &joining.organization, &keys)
    {
        return Ok(record.clone());
    }
    let answer = Box::new(answered.answer.clone());
    let reveal_id = fresh_client_id()?;
    let (record, ()) = client
        .organizations
        .update_joining(record, is_named, |joining| {
            if let Stage::Named { named } = &joining.stage {
                joining.stage = Stage::Answered {
                    named: named.clone(),
                    answer,
                    revealed: false,
                    reveal_id,
                };
            }
        })
        .map_err(ClientError::from)?;
    Ok(record)
}

/// Shows the host this app's random, once it holds an answer (5.3 step 2).
/// The host takes the same random again, so a reveal whose answer was lost
/// is sent again.
fn reveal(client: &DeviceClient, record: &JoiningRecord) -> Result<JoiningRecord, Failed> {
    let joining = record.joining();
    let Stage::Answered {
        revealed: false,
        reveal_id,
        ..
    } = &joining.stage
    else {
        return Ok(record.clone());
    };
    let Some(kept) = record.kept() else {
        return Ok(record.clone());
    };
    let command = Command::RevealJoin {
        random: joining.random,
    };
    match client.command(&kept, &[JOIN], &command, reveal_id) {
        Ok(answered) if matches!(answered.document, Reply::Done) => {}
        Ok(_) => return Err(ClientError::Frame.into()),
        // The host took it before and its answer was lost: it let them in
        // since, which only a revealed join is.
        Err(Failed {
            error: ClientError::Refused(document),
            ..
        }) if document.get("refused").and_then(Value::as_str) == Some("already_member") => {}
        Err(failed) => return Err(failed),
    }
    let (record, ()) = client
        .organizations
        .update_joining(record, is_answered, |joining| {
            if let Stage::Answered { revealed, .. } = &mut joining.stage {
                *revealed = true;
            }
        })
        .map_err(ClientError::from)?;
    Ok(record)
}

/// Condition 1 of 5.5: the host says active and carries this device's own
/// certificate, which names this app's principal, person key and display
/// name and is signed by the inviter from frame 2; and the log this app
/// follows from the link's root key holds that very entry. A false host can
/// say active by itself; it can't make a log that holds.
fn admit(
    client: &DeviceClient,
    record: &JoiningRecord,
    hello: &Hello,
) -> Result<JoiningRecord, Failed> {
    let joining = record.joining();
    // Only a join this app answered and revealed: one the host let in
    // before then was not answered by the inviter here.
    let (
        false,
        Stage::Answered {
            named,
            revealed: true,
            ..
        },
        Some(entry),
    ) = (joining.admitted, &joining.stage, hello.certificate.as_ref())
    else {
        return Ok(record.clone());
    };
    if hello.you.standing != Standing::Active
        || hello.you.principal != named.principal
        || hello.you.device != named.device
    {
        return Ok(record.clone());
    }
    let keys = joining.keys(&client.organizations)?;
    if !own_certificate(joining, named, entry, &keys) {
        return Ok(record.clone());
    }
    let Some(kept) = record.kept() else {
        return Ok(record.clone());
    };
    if !matches!(client.follow(&kept)?, Reading::Read { .. }) {
        return Ok(record.clone());
    }
    let followed = client.followed(&kept)?;
    let holds = {
        let followed = lock(&followed);
        let log = &followed.log;
        let in_log = entry
            .hash(&joining.organization)
            .is_some_and(|hash| log.hash_at(entry.statement.seq) == Some(hash));
        // And it took effect: the log let this person in by that very entry,
        // with this app's key. One passed over, as an inviter removed before
        // it signed, lets nobody in.
        let took_effect = log.person(&named.principal).is_some_and(|person| {
            person.came == Some(entry.statement.seq)
                && person.member.person_key == joining.person_key
        });
        in_log && took_effect
    };
    if !holds {
        return Ok(record.clone());
    }
    // The route the host states inside the session the link's fingerprint
    // pins is the workspace's from here (5.5), told when it is another.
    let route = usable_route(&hello.host);
    let (record, ()) = client
        .organizations
        .update_joining(record, is_answered, |joining| {
            joining.admitted = true;
            if let Some((relay, server)) = route {
                let host = &mut joining.host;
                if host.relay_endpoint != relay || host.server_id != server {
                    joining.route_changed = true;
                    host.relay_endpoint = relay;
                    host.server_id = server;
                }
            }
        })
        .map_err(ClientError::from)?;
    Ok(record)
}

/// A route a link could carry: not blank, at most 256 bytes, and no
/// control character.
fn usable_route(route: &Route) -> Option<(String, String)> {
    let usable = |text: &str| {
        !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
    };
    (usable(&route.relay) && usable(&route.server_id))
        .then(|| (route.relay.clone(), route.server_id.clone()))
}

/// Whether `entry` is this person's own certificate, as the inviter signed
/// it.
fn own_certificate(
    joining: &Joining,
    named: &Named,
    entry: &LogEntry,
    keys: &dyn IdentityKeys,
) -> bool {
    let Change::Member { by, member } = &entry.statement.change else {
        return false;
    };
    by == &named.inviter.principal
        && member.principal == named.principal
        && member.person_key == joining.person_key
        && member.display_name == joining.display_name
        && entry.holds(&joining.organization, &named.inviter.person_key, keys)
}

/// Makes a join whose two conditions hold the organization it joined, in one
/// sealed write (5.5).
fn promote(
    client: &DeviceClient,
    state: &JoinState,
    record: &JoiningRecord,
) -> Result<Option<Kept>, Failed> {
    let joining = record.joining();
    if !(joining.admitted && joining.matched) {
        return Ok(None);
    }
    let kept = client
        .organizations
        .promote(record)
        .map_err(ClientError::from)?;
    state.done(record.id());
    lock(&state.joined).insert(
        record.id().to_owned(),
        Joined {
            organization: joining.organization.clone(),
            organization_name: joining.organization_name.clone(),
            inviter_name: joining.inviter_name.clone(),
            display_name: joining.display_name.clone(),
            route_changed: joining.route_changed,
        },
    );
    Ok(Some(kept))
}

/// The person says that the inviter heard the same number (5.5 condition
/// 2). Where the keys are bound to this app, the system asks again, quoting
/// the number (5.4).
pub(super) fn confirm_match(
    client: &DeviceClient,
    state: &JoinState,
    id: &str,
    approve: impl FnOnce(Class, &Request<'_>) -> Result<(), PresenceError>,
) -> Result<Option<Kept>, Stopped> {
    let organizations = &client.organizations;
    let record = organizations.find_joining(id)?;
    let joining = record.joining();
    let (Some(code), Some(named)) = (joining.code(), joining.named()) else {
        return Err(Stopped::App("join.no_code"));
    };
    let class = Class::named(&joining.keystore_class).ok_or(ClientError::NotSigned)?;
    if class != Class::OsUnbound {
        let request = Request {
            organization: &joining.organization,
            workspace: &joining.organization_name,
            // The inviter as the owners' certificates name them, never the
            // link's unsigned hint.
            action: Action::KeepJoin {
                code: &code,
                inviter: &named.inviter.display_name,
            },
        };
        approve(class, &request)
            .map_err(|error| ClientError::Management(NotManaged::Presence(error)))?;
    }
    let (record, ()) =
        organizations.update_joining(&record, is_answered, |joining| joining.matched = true)?;
    Ok(promote(client, state, &record)?)
}

/// Gives a join up and drops its keys (5.5): the person cancels, also once
/// the host can no longer make it drop them.
pub(super) fn cancel(client: &DeviceClient, state: &JoinState, id: &str) -> Result<(), Stopped> {
    let organizations = &client.organizations;
    let record = organizations.find_joining(id)?;
    if matches!(record.joining().stage, Stage::Ended { .. }) {
        return Ok(());
    }
    if state.is_flying(id) {
        return Err(Stopped::App("join.busy"));
    }
    ended(organizations, &record, "join.cancelled")?;
    state.done(id);
    Ok(())
}

/// Takes a joined or ended join off the list. An ended one is kept, hidden,
/// until its invite ran out.
pub(super) fn dismiss(client: &DeviceClient, state: &JoinState, id: &str) -> Result<(), Stopped> {
    if lock(&state.joined).remove(id).is_some() {
        return Ok(());
    }
    let organizations = &client.organizations;
    let record = organizations.find_joining(id)?;
    if !matches!(record.joining().stage, Stage::Ended { .. }) {
        return Err(Stopped::App("join.running"));
    }
    let ended = |joining: &Joining| matches!(joining.stage, Stage::Ended { .. });
    organizations.update_joining(&record, ended, |joining| joining.dismissed = true)?;
    Ok(())
}

/// Forgets an ended join once its invite ran out long enough ago that its
/// link opens nothing.
fn sweep(organizations: &Organizations, record: &JoiningRecord, now_ms: u64) -> Result<(), Failed> {
    let joining = record.joining();
    if now_ms > joining.expires_at_ms.saturating_add(ENDED_KEPT_MS) {
        organizations
            .forget_joining(record)
            .map_err(ClientError::from)?;
    }
    Ok(())
}

/// A new random value from the system's generator.
fn draw() -> Result<Random, ClientError> {
    let mut random = [0_u8; 32];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| ClientError::NotSigned)?;
    Ok(Random::new(random))
}

fn desktop() -> Result<DeviceKind, ClientError> {
    DeviceKind::new("desktop").map_err(|_| ClientError::NotSigned)
}

#[cfg(test)]
#[path = "join_tests.rs"]
mod tests;
