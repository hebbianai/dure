//! One organization, held in memory.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use super::cursors::PlainCursors;
use super::keys::{Handed, NoKeys};
use crate::admission::{Counter, CounterKey, Limit, LimitPlace, kibibytes};
use crate::ask::AskState;
use crate::audit::{AuditEntry, AuditRecord, Denial, Window};
use crate::conversation::{
    Conversation, Delivery, DeliveryState, Message, PersonOrigin, Range, looks_like, set_reaction,
};
use crate::decision::Decision;
use crate::file::Upload;
use crate::host::{
    Among, Answer, Caller, Change, Command, Deliver, Disk, Dispatch, FEATURES, Founded,
    FoundedPersonal, Founding, Greeted, Host, HostFacts, HostFrame, IdSource, JoinerFrame,
    LogEntry, Notice, Outcome, Query, Refusal, Reply, Route, SearchCursor, Served, Sought,
    announce, decide, dispatch, forgotten, found, found_personal, freeze, greeted, log_keeps,
    opened, serve_command, serve_held_command, serve_join, serve_person_command, serve_query,
    swept,
};
use crate::id::{
    AgentRef, AttachmentId, ClientId, DeliveryId, DeviceId, Handle, HomeId, InviteId, LimitKind,
    OrgId, PrincipalId, QuoteId, ResourceId, ResourceKind, RoleName,
};
use crate::identity::{
    self, EntryHash, Gone, IdentityKeys, LogHead, LoggedPerson, Membership, PublicKey,
};
use crate::member::{Charter, Device, Invite, Person};
use crate::names::kind;
use crate::notify::{Alert, NotificationPref};
use crate::policy::{Policy, PolicyFacts, PolicySnapshot, RelationRow};
use crate::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts, Standing};
use crate::quote::Quote;
use crate::resource::{ResourceRef, Scope};
use crate::retention::Retention;

#[derive(Clone, Debug)]
pub struct MemoryHost {
    organization: OrgId,
    /// Principals, devices and relation rows. Parents and owners of what the
    /// host itself holds are answered from the records below.
    policy: PolicySnapshot,
    people: BTreeMap<PrincipalId, Person>,
    devices: BTreeMap<DeviceId, Device>,
    charter: Option<Charter>,
    /// Whether its host froze the organization, and the number of its newest
    /// freeze.
    frozen: bool,
    freezes: u64,
    /// The membership log, each entry with its hash. An entry's number is
    /// its place.
    membership: Vec<(identity::LogEntry, EntryHash)>,
    /// What is kept beside it, in the order it came.
    superseded: Vec<(PrincipalId, identity::LogEntry, EntryHash)>,
    invites: BTreeMap<InviteId, Invite>,
    keys: Handed,
    route: Route,
    features: &'static [&'static str],
    conversations: BTreeMap<ResourceId, Conversation>,
    /// The conversation each creator's request made, by its client id.
    requests: BTreeMap<(PrincipalId, ClientId), ResourceId>,
    messages: BTreeMap<(ResourceId, u64), Message>,
    /// A message's place, by its resource id.
    places: BTreeMap<ResourceId, (ResourceId, u64)>,
    agents: BTreeMap<PrincipalId, (HomeId, AgentRef)>,
    managers: BTreeMap<PrincipalId, Vec<PrincipalId>>,
    /// The oldest first.
    deliveries: Vec<Delivery>,
    /// The files received, by conversation. Their bytes are not kept here.
    uploads: BTreeMap<(ResourceId, AttachmentId), Upload>,
    /// What the person decided, by number.
    decisions: BTreeMap<u64, Decision>,
    /// The highest number a decision was given.
    last_decision: u64,
    /// Verifiable quote references, by quote id.
    quotes: BTreeMap<QuoteId, Quote>,
    /// Verified connection origins recorded for person messages.
    origins: BTreeMap<(ResourceId, u64), PersonOrigin>,
    disk: Disk,
    retention: BTreeMap<Option<ResourceId>, Retention>,
    prefs: BTreeMap<(PrincipalId, Option<ResourceId>), NotificationPref>,
    /// The people each principal muted, in the order they did.
    muted: BTreeMap<PrincipalId, Vec<PrincipalId>>,
    /// Who was recorded as following, or as not following, each thread, in
    /// the order they were.
    follows: BTreeMap<(ResourceId, u64), Vec<(PrincipalId, bool)>>,
    /// The alerts not yet handed to whatever sends them.
    alerts: Vec<Alert>,
    limits: BTreeMap<(LimitKind, LimitPlace), Limit>,
    counters: BTreeMap<CounterKey, Counter>,
    /// The log, oldest first. An entry's sequence number is its place.
    log: Vec<LogEntry>,
    read: BTreeMap<(PrincipalId, ResourceId), u64>,
    /// The audit log, oldest first. It is kept apart from the rest so that
    /// a read can be recorded: reading changes nothing else.
    audit: RefCell<Vec<AuditEntry>>,
    ids: Ids,
    written: usize,
}

/// Values as if drawn at random, and the same ones each time a test runs. A
/// host draws from outside its store, so copies of one share what was drawn:
/// a host that is put back to an older copy gives no id a second time.
#[derive(Clone, Debug, Default)]
struct Drawn(Arc<AtomicU64>);

impl IdSource for Drawn {
    fn random(&mut self) -> u128 {
        let drawn = self.0.fetch_add(1, Ordering::Relaxed);
        let digest = Sha256::digest(drawn.to_be_bytes());
        let bits = digest.first_chunk().expect("a digest has 32 bytes");
        u128::from_be_bytes(*bits)
    }
}

/// The ids of a host in memory. A store that is tested beside it takes a copy
/// of these where it would draw its own.
#[derive(Clone, Debug, Default)]
pub struct Ids {
    drawn: Drawn,
    /// The id the next conversation gets, when whoever runs the host chose
    /// one for it ([`MemoryHost::run_naming`]).
    conversation: Option<ResourceId>,
}

impl IdSource for Ids {
    fn random(&mut self) -> u128 {
        self.drawn.random()
    }

    fn conversation(&mut self) -> ResourceId {
        let chosen = self.conversation.take();
        chosen.unwrap_or_else(|| self.drawn.conversation())
    }
}

impl MemoryHost {
    /// A store that holds an organization with nobody in it, for a test to
    /// fill in.
    pub fn new(organization: OrgId, facts: OrganizationFacts) -> Self {
        let mut host = Self::empty(organization.clone());
        host.policy.add_organization(organization, facts);
        host
    }

    /// A store made for `organization`, which is not founded yet.
    pub fn empty(organization: OrgId) -> Self {
        Self {
            organization,
            policy: PolicySnapshot::new(),
            people: BTreeMap::new(),
            devices: BTreeMap::new(),
            charter: None,
            frozen: false,
            freezes: 0,
            membership: Vec::new(),
            superseded: Vec::new(),
            invites: BTreeMap::new(),
            keys: Handed(Arc::new(NoKeys)),
            route: Route {
                server_id: "team-hub".to_string(),
                relay: "relay.example:443".to_string(),
            },
            features: FEATURES,
            conversations: BTreeMap::new(),
            requests: BTreeMap::new(),
            messages: BTreeMap::new(),
            places: BTreeMap::new(),
            agents: BTreeMap::new(),
            managers: BTreeMap::new(),
            deliveries: Vec::new(),
            uploads: BTreeMap::new(),
            decisions: BTreeMap::new(),
            last_decision: 0,
            quotes: BTreeMap::new(),
            origins: BTreeMap::new(),
            disk: Disk::default(),
            retention: BTreeMap::new(),
            prefs: BTreeMap::new(),
            muted: BTreeMap::new(),
            follows: BTreeMap::new(),
            alerts: Vec::new(),
            limits: BTreeMap::new(),
            counters: BTreeMap::new(),
            log: Vec::new(),
            read: BTreeMap::new(),
            audit: RefCell::new(Vec::new()),
            ids: Ids::default(),
            written: 0,
        }
    }

    /// Offers `features`, in place of what a host offers a team.
    pub fn with_features(self, features: &'static [&'static str]) -> Self {
        Self { features, ..self }
    }

    /// Checks signatures with `keys`, in place of believing none.
    pub fn with_keys(self, keys: Arc<dyn IdentityKeys + Send + Sync>) -> Self {
        Self {
            keys: Handed(keys),
            ..self
        }
    }

    pub fn organization(&self) -> &OrgId {
        &self.organization
    }

    /// How the host says it is reached.
    pub fn route(&self) -> &Route {
        &self.route
    }

    pub(super) fn hosting<'a>(&'a self, policy: &'a Policy) -> Host<'a> {
        Host {
            policy,
            facts: self,
            organization: &self.organization,
            keys: &*self.keys.0,
            cursors: &PlainCursors,
            route: &self.route,
            features: self.features,
        }
    }

    /// The principals, devices and relation rows, for a test to set up what
    /// no command creates yet: people, their devices and their roles in the
    /// organization.
    pub fn policy_facts(&mut self) -> &mut PolicySnapshot {
        &mut self.policy
    }

    pub fn rows(&self) -> &[RelationRow] {
        self.policy.rows()
    }

    pub fn deliveries(&self) -> impl Iterator<Item = &Delivery> {
        self.deliveries.iter()
    }

    /// Says what the disk has left, as a store on a real disk would find
    /// out.
    pub fn set_disk(&mut self, disk: Disk) {
        self.disk = disk;
    }

    /// The whole log, oldest first, for a test to read what was written.
    pub fn log(&self) -> &[LogEntry] {
        &self.log
    }

    /// Founds the organization this store was made for.
    pub fn found(
        &mut self,
        policy: &Policy,
        now_ms: i64,
        founding: &Founding,
    ) -> Result<Founded, Refusal> {
        let mut ids = self.ids.clone();
        let founded = found(&self.hosting(policy), &mut ids, now_ms, founding)?;
        self.ids = ids;
        self.apply(founded.changes.clone());
        Ok(founded)
    }

    /// Founds the personal organization of one person ([`found_personal`]),
    /// as a backend founds its own.
    pub fn found_personal(
        &mut self,
        policy: &Policy,
        now_ms: i64,
        name: &str,
    ) -> Result<FoundedPersonal, Refusal> {
        let mut ids = self.ids.clone();
        let founded = found_personal(&self.hosting(policy), &mut ids, now_ms, name)?;
        self.ids = ids;
        self.apply(founded.changes.clone());
        Ok(founded)
    }

    /// Counts a connection opened with the key of `device`, and says how
    /// often one was.
    pub fn greeted(&mut self, policy: &Policy, device: &DeviceId) -> Result<u64, Refusal> {
        let Greeted { changes, uses } = greeted(&self.hosting(policy), device)?;
        self.apply(changes);
        Ok(uses)
    }

    /// Counts a connection opened with the key of `invite`.
    pub fn opened(
        &mut self,
        policy: &Policy,
        invite: &InviteId,
        now_ms: i64,
    ) -> Result<(), Refusal> {
        let changes = opened(&self.hosting(policy), invite, now_ms)?;
        self.apply(changes);
        Ok(())
    }

    /// Takes one frame of whoever holds the key of `invite`, and answers
    /// it.
    pub fn join(
        &mut self,
        policy: &Policy,
        invite: &InviteId,
        now_ms: i64,
        frame: &JoinerFrame,
    ) -> Result<HostFrame, Refusal> {
        let mut ids = self.ids.clone();
        let served = serve_join(&self.hosting(policy), &mut ids, invite, now_ms, frame);
        self.ids = ids;
        self.apply(served.changes);
        served.answer
    }

    /// Freezes the organization, as its host does by itself: it says
    /// whether that changed anything.
    pub fn freeze(&mut self, policy: &Policy) -> bool {
        let changes = freeze(&self.hosting(policy));
        let froze = !changes.is_empty();
        self.apply(changes);
        froze
    }

    /// Forgets who waited until their time ran out, and says how many.
    pub fn forget(&mut self, policy: &Policy, now_ms: i64) -> usize {
        let changes = forgotten(&self.hosting(policy), now_ms);
        let forgot = changes.len();
        self.apply(changes);
        forgot
    }

    /// What one command would do: everything [`MemoryHost::run`] does with
    /// it, done by nobody.
    pub fn decide(
        &self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
    ) -> Result<Outcome, Refusal> {
        let host = self.hosting(policy);
        decide(&host, &mut self.ids.clone(), caller, command)
    }

    /// Carries out one command: decides it, and applies what it decided.
    pub fn run(
        &mut self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        self.carry_out(policy, caller, command, serve_command)
    }

    /// Carries out one command of the backend that holds its agents'
    /// secrets, as [`crate::host::serve_held_command`] decides it (#2843).
    pub fn run_held(
        &mut self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        self.carry_out(policy, caller, command, serve_held_command)
    }

    /// Carries out one command whose connection the backend proved came from
    /// the person's verified Dure app or paired phone (#5695).
    pub fn run_from_person(
        &mut self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
        origin: PersonOrigin,
    ) -> Result<Reply, Refusal> {
        let mut ids = self.ids.clone();
        let host = self.hosting(policy);
        let Served {
            answer, changes, ..
        } = serve_person_command(&host, &mut ids, caller, command, origin);
        if answer.is_ok() {
            self.ids = ids;
        }
        self.apply(changes);
        answer
    }

    fn carry_out(
        &mut self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
        serve: fn(&Host<'_>, &mut dyn IdSource, &Caller, &Command) -> Served<Reply>,
    ) -> Result<Reply, Refusal> {
        let mut ids = self.ids.clone();
        let host = self.hosting(policy);
        let Served {
            answer, changes, ..
        } = serve(&host, &mut ids, caller, command);
        if answer.is_ok() {
            self.ids = ids;
        }
        self.apply(changes);
        answer
    }

    /// Carries out one command as [`MemoryHost::run`] does, with `id` as
    /// the id of the conversation it makes, if it makes one. A host gives
    /// a conversation its id; this lets a test choose a readable one.
    pub fn run_naming(
        &mut self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
        id: &ResourceId,
    ) -> Result<Reply, Refusal> {
        self.ids.conversation = Some(id.clone());
        let reply = self.run(policy, caller, command);
        self.ids.conversation = None;
        reply
    }

    /// Answers one query, and records in the audit log that it was asked,
    /// as whatever runs a host does. Nothing else is changed by reading.
    pub fn ask(&self, policy: &Policy, caller: &Caller, query: &Query) -> Result<Answer, Refusal> {
        let host = self.hosting(policy);
        let Served {
            answer, changes, ..
        } = serve_query(&host, caller, query);
        for change in changes {
            if let Change::Audit(entry) = change {
                self.audit.borrow_mut().push(entry);
            }
        }
        answer
    }

    /// Refuses a frame that relies on what this host does not offer, as
    /// whatever runs a host asks before it decides the frame's request.
    pub fn speaks(&self, policy: &Policy, requires: &[String]) -> Result<(), Refusal> {
        self.hosting(policy).speaks(requires)
    }

    /// The whole audit log, oldest first, for a test to read what was
    /// recorded.
    pub fn audit(&self) -> Vec<AuditEntry> {
        self.audit.borrow().clone()
    }

    /// What goes out to `home` now: each pending delivery, decided again.
    /// One that may no longer go is closed here.
    pub fn outgoing(&mut self, policy: &Policy, home: &HomeId, now_ms: i64) -> Vec<Deliver> {
        let mut sent = Vec::new();
        let mut closed = Vec::new();
        for delivery in self.pending_deliveries(home, None, usize::MAX) {
            let host = self.hosting(policy);
            match dispatch(&host, &delivery, now_ms) {
                Dispatch::Send(deliver) => sent.push(deliver),
                Dispatch::Cancel(change) => closed.push(change),
            }
        }
        self.apply(closed);
        sent
    }

    /// Sweeps every conversation once at `now_ms`, and says how many
    /// changes that made. Whatever runs sweeps runs them again while one
    /// removes anything.
    pub fn sweep(&mut self, policy: &Policy, now_ms: i64) -> usize {
        let conversations: Vec<ResourceId> = self.conversations.keys().cloned().collect();
        let mut changes = Vec::new();
        for conversation in conversations {
            let host = self.hosting(policy);
            changes.extend(swept(&host, &conversation, now_ms));
        }
        let made = changes.len();
        self.apply(changes);
        made
    }

    /// The alerts that wait to be sent, for a test to read what was queued.
    pub fn alerts(&self) -> &[Alert] {
        &self.alerts
    }

    /// What goes to people's devices now: each waiting alert, decided
    /// again. One that may no longer go is dropped here.
    pub fn notices(&mut self, policy: &Policy, now_ms: i64) -> Vec<Notice> {
        let waiting = std::mem::take(&mut self.alerts);
        let host = self.hosting(policy);
        waiting
            .iter()
            .filter_map(|alert| announce(&host, alert, now_ms))
            .collect()
    }

    /// How many changes have been applied so far, the audit log's own
    /// entries aside: a command that changes nothing leaves it as it was,
    /// whether or not it was recorded.
    pub fn written(&self) -> usize {
        self.written
    }

    pub fn apply(&mut self, changes: Vec<Change>) {
        for change in changes {
            if !matches!(change, Change::Audit(_)) {
                self.written += 1;
            }
            match change {
                Change::Audit(entry) => self.audit.borrow_mut().push(entry),
                Change::Found(charter) => {
                    self.policy
                        .add_organization(self.organization.clone(), charter.facts());
                    let scope = Scope::Organization(self.organization.clone());
                    if let Some((person, facts)) = charter.person(&scope) {
                        self.policy.add_principal(person, facts);
                    }
                    self.charter = Some(charter);
                }
                Change::Freeze { number } => {
                    self.frozen = true;
                    self.freezes = number;
                }
                Change::Unfreeze => self.frozen = false,
                Change::AddPerson { facts, person } => {
                    self.policy.add_principal(person.id.clone(), facts);
                    self.people.insert(person.id.clone(), *person);
                }
                Change::AddDevice(device) => {
                    self.policy.add_device(device.id.clone(), device.facts());
                    self.devices.insert(device.id.clone(), device);
                }
                // A change to a row is made only by rules that read it in the
                // same state, so one that is not there is never changed: it is
                // refused, as the host's store refuses it.
                Change::UseDevice { device, uses } => {
                    let device = self.devices.get_mut(&device);
                    device.expect("a device counted is on record").uses = uses;
                }
                Change::CertifyDevice(certificate) => {
                    let device = self.devices.get_mut(&certificate.statement.device);
                    device.expect("a device certified is on record").certificate =
                        Some(certificate);
                }
                Change::AddInvite { facts, invite } => {
                    self.policy
                        .add_principal(PrincipalId::of_invite(&invite.id), facts);
                    self.invites.insert(invite.id.clone(), invite);
                }
                Change::PutInvite(invite) => {
                    let kept = self.invites.get_mut(&invite.id);
                    *kept.expect("an invite put back is on record") = invite;
                }
                Change::SetJoin { principal, join } => {
                    let person = self.people.get_mut(&principal);
                    person.expect("a join is set for someone on record").join = Some(*join);
                }
                Change::Record { entry, hash } => self.record(*entry, hash),
                Change::Supersede { by, entry, hash } => {
                    self.superseded.push((by, *entry, hash));
                }
                Change::TurnAway(person) => self.restand(&person, PrincipalFacts::removed),
                Change::Forget(person) => {
                    self.policy.remove_principal(&person);
                    self.people.remove(&person);
                    let theirs = self.devices.values().filter(|it| it.principal == person);
                    let theirs: Vec<DeviceId> = theirs.map(|it| it.id.clone()).collect();
                    for device in theirs {
                        self.policy.remove_device(&device);
                        self.devices.remove(&device);
                    }
                }
                Change::PutConversation(conversation) => {
                    self.conversations
                        .insert(conversation.id.clone(), conversation);
                }
                Change::Requested {
                    by,
                    client_id,
                    conversation,
                } => {
                    self.requests.insert((by, client_id), conversation);
                }
                Change::AddAgent {
                    id,
                    facts,
                    home,
                    agent,
                } => {
                    self.policy.add_principal(id.clone(), facts);
                    self.agents.insert(id, (home, agent));
                }
                Change::SetManagers { agent, managers } => {
                    self.managers.insert(agent, managers);
                }
                Change::AddRelation(row) => {
                    self.policy.add_row(row);
                }
                Change::RevokeRelation(row) => {
                    self.policy.remove_row(&row.id);
                }
                Change::AppendMessage(message) => {
                    if let Some(conversation) = self.conversations.get_mut(&message.conversation) {
                        conversation.last_seq = message.seq;
                    }
                    if let Some(root) = message.thread_root {
                        let key = (message.conversation.clone(), root);
                        if let Some(root) = self.messages.get_mut(&key) {
                            root.replies += 1;
                        }
                    }
                    for file in &message.attachments {
                        let key = (message.conversation.clone(), file.id.clone());
                        if let Some(upload) = self.uploads.get_mut(&key) {
                            upload.attached_to = Some(message.seq);
                        }
                    }
                    let place = (message.conversation.clone(), message.seq);
                    self.places.insert(message.id.clone(), place.clone());
                    self.messages.insert(place, *message);
                }
                Change::SetAsk {
                    conversation,
                    seq,
                    ask,
                } => {
                    if let Some(message) = self.messages.get_mut(&(conversation, seq)) {
                        message.ask = Some(*ask);
                    }
                }
                Change::SetReplacedBy {
                    conversation,
                    seq,
                    by,
                } => {
                    if let Some(message) = self.messages.get_mut(&(conversation, seq)) {
                        message.replaced_by = by;
                    }
                }
                Change::EditMessage {
                    conversation,
                    seq,
                    body,
                    edited_at_ms,
                    signed,
                } => {
                    if let Some(message) = self.messages.get_mut(&(conversation, seq)) {
                        message.body = body;
                        message.edited_at_ms = Some(edited_at_ms);
                        message.signed = signed;
                    }
                }
                Change::DeleteMessage {
                    conversation,
                    seq,
                    deleted_at_ms,
                    signed,
                } => {
                    self.origins.remove(&(conversation.clone(), seq));
                    if let Some(message) = self.messages.get_mut(&(conversation.clone(), seq)) {
                        for file in &message.attachments {
                            let file = (conversation.clone(), file.id.clone());
                            self.uploads.remove(&file);
                        }
                        message.empty(deleted_at_ms, signed);
                    }
                    for delivery in &mut self.deliveries {
                        if delivery.conversation == conversation && delivery.seq == seq {
                            delivery.body.clear();
                        }
                    }
                }
                Change::PutUpload(upload) => {
                    let key = (upload.conversation.clone(), upload.file.id.clone());
                    self.uploads.insert(key, upload);
                }
                Change::SetReaction {
                    conversation,
                    seq,
                    principal,
                    emoji,
                    on,
                } => {
                    if let Some(message) = self.messages.get_mut(&(conversation, seq)) {
                        set_reaction(&mut message.reactions, principal, emoji, on);
                    }
                }
                Change::AddDelivery(delivery) => {
                    self.deliveries.push(delivery);
                }
                Change::ReviseDelivery(mut updated) => {
                    if let Some(current) = self.deliveries.iter_mut().find(|it| it.id == updated.id)
                    {
                        if updated.state == DeliveryState::Held {
                            updated.body.clear();
                        }
                        *current = updated;
                    }
                }
                Change::SettleDelivery { id, state } => {
                    let settled = self.deliveries.iter_mut().find(|it| it.id == id);
                    if let Some(delivery) = settled {
                        // Sent no more: its copy of the text serves nobody.
                        delivery.state = state;
                        delivery.body.clear();
                    }
                }
                Change::SetNotifications {
                    principal,
                    conversation,
                    to,
                } => match to {
                    Some(to) => {
                        self.prefs.insert((principal, conversation), to);
                    }
                    None => {
                        self.prefs.remove(&(principal, conversation));
                    }
                },
                Change::Mute {
                    principal,
                    person,
                    on,
                } => {
                    let muted = self.muted.entry(principal).or_default();
                    muted.retain(|already| already != &person);
                    if on {
                        muted.push(person);
                    }
                }
                Change::Follow {
                    principal,
                    conversation,
                    root,
                    on,
                } => {
                    let thread = self.follows.entry((conversation, root)).or_default();
                    thread.retain(|(already, _)| already != &principal);
                    thread.push((principal, on));
                }
                Change::Alert(alert) => self.alerts.push(alert),
                Change::SetRetention { conversation, to } => match to {
                    Some(to) => {
                        self.retention.insert(conversation, to);
                    }
                    None => {
                        self.retention.remove(&conversation);
                    }
                },
                Change::Purge {
                    conversation,
                    through,
                    at_ms,
                } => {
                    // How many replies each thread keeps that began before.
                    let mut go_on: BTreeMap<u64, u32> = BTreeMap::new();
                    for ((at, seq), message) in &self.messages {
                        if at == &conversation
                            && *seq > through
                            && let Some(root) = message.thread_root.filter(|root| *root <= through)
                        {
                            *go_on.entry(root).or_default() += 1;
                        }
                    }
                    let swept = |at: &ResourceId, seq: u64| at == &conversation && seq <= through;
                    let gone = |at: &ResourceId, seq| swept(at, seq) && !go_on.contains_key(&seq);
                    self.messages.retain(|(at, seq), _| !gone(at, *seq));
                    self.places.retain(|_, (at, seq)| !gone(at, *seq));
                    for (root, replies) in &go_on {
                        if let Some(root) = self.messages.get_mut(&(conversation.clone(), *root)) {
                            root.mark(at_ms);
                            root.replies = *replies;
                        }
                    }
                    self.uploads.retain(|(at, _), upload| {
                        !upload.attached_to.is_some_and(|seq| swept(at, seq))
                    });
                    for delivery in &mut self.deliveries {
                        if swept(&delivery.conversation, delivery.seq) {
                            delivery.body.clear();
                        }
                    }
                    self.follows.retain(|(at, root), _| !gone(at, *root));
                    self.quotes
                        .retain(|_, quote| !swept(&quote.conversation, quote.seq));
                    self.origins.retain(|(at, seq), _| !swept(at, *seq));
                    if let Some(found) = self.conversations.get_mut(&conversation) {
                        found.purged_through = through;
                    }
                }
                Change::DropUpload { conversation, id } => {
                    self.uploads.remove(&(conversation, id));
                }
                Change::PutDecision(decision) => {
                    self.last_decision = self.last_decision.max(decision.number);
                    self.decisions.insert(decision.number, *decision);
                }
                Change::DropDecision { number } => {
                    self.decisions.remove(&number);
                }
                Change::PutQuote(quote) => {
                    self.quotes.insert(quote.id.clone(), *quote);
                }
                Change::SetMessageOrigin {
                    conversation,
                    seq,
                    origin,
                } => match origin {
                    Some(origin) => {
                        self.origins.insert((conversation, seq), origin);
                    }
                    None => {
                        self.origins.remove(&(conversation, seq));
                    }
                },
                Change::SetLimit { limit, place, to } => match to {
                    Some(to) => {
                        self.limits.insert((limit, place), to);
                    }
                    None => {
                        self.limits.remove(&(limit, place));
                    }
                },
                Change::Count { key, counter } => {
                    self.counters.insert(key, counter);
                }
                Change::MarkRead {
                    principal,
                    conversation,
                    seq,
                } => {
                    self.read.insert((principal, conversation), seq);
                }
                Change::Log { at_ms, happened } => {
                    let seq = self.log_head() + 1;
                    self.log.push(LogEntry {
                        seq,
                        at_ms,
                        happened,
                    });
                    let keeps = log_keeps(at_ms);
                    let stays = |entry: &LogEntry| keeps.contains(&entry.at_ms);
                    let first = self.log.iter().position(stays).unwrap_or(0);
                    self.log.drain(..first);
                }
            }
        }
    }

    /// Appends an entry to the membership log and makes what it says hold.
    fn record(&mut self, entry: identity::LogEntry, hash: EntryHash) {
        let seq = entry.statement.seq;
        match &entry.statement.change {
            identity::Change::Member { member, .. } => {
                self.restand(&member.principal, PrincipalFacts::certified);
                if let Some(person) = self.people.get_mut(&member.principal) {
                    person.came = Some(seq);
                }
            }
            identity::Change::Removal { departed, .. } => {
                self.take_out(&departed.principal, Gone::Removed { seq });
            }
            identity::Change::Leave { departed } => {
                self.take_out(&departed.principal, Gone::Left { seq });
            }
            identity::Change::Unknown => {}
        }
        self.membership.push((entry, hash));
    }

    fn take_out(&mut self, id: &PrincipalId, gone: Gone) {
        self.restand(id, PrincipalFacts::removed);
        if let Some(person) = self.people.get_mut(id) {
            person.gone = Some(gone);
        }
    }

    /// Replaces what the policy knows of someone by what `change` makes of
    /// it.
    fn restand(&mut self, id: &PrincipalId, change: impl Fn(PrincipalFacts) -> PrincipalFacts) {
        if let Some(facts) = self.policy.principal(id) {
            self.policy.add_principal(id.clone(), change(facts));
        }
    }

    fn scope(&self) -> Scope {
        Scope::Organization(self.organization.clone())
    }

    fn organization_ref(&self) -> ResourceRef {
        ResourceRef::new(
            self.scope(),
            kind::of(kind::ORGANIZATION),
            ResourceId::of_organization(&self.organization),
        )
    }

    fn message_of(&self, resource: &ResourceRef) -> Option<&Message> {
        self.places
            .get(&resource.id)
            .and_then(|place| self.messages.get(place))
    }
}

impl PolicyFacts for MemoryHost {
    fn principal(&self, id: &PrincipalId) -> Option<PrincipalFacts> {
        self.policy.principal(id)
    }

    fn device(&self, id: &DeviceId) -> Option<DeviceFacts> {
        self.policy.device(id)
    }

    fn organization(&self, id: &OrgId) -> Option<OrganizationFacts> {
        self.policy.organization(id)
    }

    fn parent(&self, resource: &ResourceRef) -> Option<ResourceRef> {
        if resource.scope != self.scope() {
            return None;
        }
        match resource.kind.as_str() {
            kind::CONVERSATION => self
                .conversations
                .contains_key(&resource.id)
                .then(|| self.organization_ref()),
            kind::AGENT => Some(self.organization_ref()),
            kind::MESSAGE => self.message_of(resource).map(|message| {
                ResourceRef::new(
                    self.scope(),
                    kind::of(kind::CONVERSATION),
                    message.conversation.clone(),
                )
            }),
            _ => None,
        }
    }

    fn owner(&self, resource: &ResourceRef) -> Option<PrincipalId> {
        if resource.scope != self.scope() {
            return None;
        }
        match resource.kind.as_str() {
            kind::MESSAGE => self
                .message_of(resource)
                .map(|message| message.author.clone()),
            kind::AGENT => {
                let agent = self
                    .agents
                    .keys()
                    .find(|agent| agent.as_str() == resource.id.as_str())?;
                self.policy.principal(agent)?.owner
            }
            _ => None,
        }
    }

    fn made_for(&self, resource: &ResourceRef) -> Vec<PrincipalId> {
        if resource.scope != self.scope() || resource.kind.as_str() != kind::MESSAGE {
            return Vec::new();
        }
        self.message_of(resource)
            .map(|message| message.on_behalf_of.clone())
            .unwrap_or_default()
    }

    fn own_rows(&self, principal: &PrincipalId, object: &ResourceRef) -> Vec<RelationRow> {
        self.policy.own_rows(principal, object)
    }

    fn set_rows(&self, object: &ResourceRef) -> Vec<RelationRow> {
        self.policy.set_rows(object)
    }

    fn candidate_objects(
        &self,
        principal: &PrincipalId,
        scope: &Scope,
        kind: &ResourceKind,
        set_roles: &[RoleName],
        after: Option<&ResourceId>,
        limit: usize,
    ) -> Vec<ResourceId> {
        self.policy
            .candidate_objects(principal, scope, kind, set_roles, after, limit)
    }

    fn holders(
        &self,
        object: &ResourceRef,
        role: Option<&RoleName>,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId> {
        self.policy.holders(object, role, after, limit)
    }
}

impl Membership for MemoryHost {
    fn head(&self) -> LogHead {
        self.membership
            .last()
            .map_or(LogHead::START, |(entry, hash)| LogHead {
                seq: entry.statement.seq,
                hash: *hash,
            })
    }

    fn hash_at(&self, seq: u64) -> Option<EntryHash> {
        self.membership
            .iter()
            .find(|(entry, _)| entry.statement.seq == seq)
            .map(|(_, hash)| *hash)
    }

    fn person(&self, principal: &PrincipalId) -> Option<LoggedPerson> {
        self.people.get(principal)?.logged()
    }

    fn key_was_given(&self, key: &PublicKey) -> bool {
        self.people
            .values()
            .any(|person| &person.key == key && person.came.is_some())
    }

    fn has_other_owner(&self, person: &PrincipalId) -> bool {
        self.people
            .values()
            .filter_map(Person::logged)
            .any(|other| {
                other.is_in() && other.member.is_owner() && &other.member.principal != person
            })
    }
}

impl MemoryHost {
    /// The messages of one conversation, in order.
    fn said_in(&self, conversation: &ResourceId) -> impl DoubleEndedIterator<Item = &Message> {
        let place = |seq| (conversation.clone(), seq);
        self.messages
            .range(place(0)..=place(u64::MAX))
            .map(|(_, message)| message)
    }
}

impl HostFacts for MemoryHost {
    fn charter(&self) -> Option<Charter> {
        self.charter.clone()
    }

    fn frozen(&self) -> bool {
        self.frozen
    }

    fn freezes(&self) -> u64 {
        self.freezes
    }

    fn person_record(&self, id: &PrincipalId) -> Option<Person> {
        self.people.get(id).cloned()
    }

    fn person_called(&self, handle: &Handle) -> Option<PrincipalId> {
        self.people
            .values()
            .filter(|person| &person.handle == handle)
            .find(|person| {
                let turned_away = self
                    .policy
                    .principal(&person.id)
                    .is_none_or(|facts| facts.standing == Standing::Removed);
                person.came.is_some() || !turned_away
            })
            .map(|person| person.id.clone())
    }

    fn uncertified(&self, after: Option<&PrincipalId>, limit: usize) -> Vec<Person> {
        self.people
            .values()
            .filter(|person| person.came.is_none())
            .filter(|person| after.is_none_or(|after| &person.id > after))
            .take(limit)
            .cloned()
            .collect()
    }

    fn membership_after(&self, seq: u64, limit: usize) -> Vec<identity::LogEntry> {
        self.membership
            .iter()
            .map(|(entry, _)| entry)
            .filter(|entry| entry.statement.seq > seq)
            .take(limit)
            .cloned()
            .collect()
    }

    fn devices_of(&self, principal: &PrincipalId, now_ms: i64, limit: usize) -> Vec<DeviceId> {
        self.policy.devices_of(principal, now_ms, limit)
    }

    fn superseded(&self, hash: &EntryHash) -> Option<identity::LogEntry> {
        self.superseded
            .iter()
            .find(|(_, _, kept)| kept == hash)
            .map(|(_, entry, _)| entry.clone())
    }

    fn superseded_after(&self, count: u64, limit: usize) -> Vec<identity::LogEntry> {
        self.superseded
            .iter()
            .skip(usize::try_from(count).unwrap_or(usize::MAX))
            .take(limit)
            .map(|(_, entry, _)| entry.clone())
            .collect()
    }

    fn superseded_by(&self, sender: &PrincipalId) -> u64 {
        let sent = self.superseded.iter().filter(|(by, ..)| by == sender);
        sent.count() as u64
    }

    fn device_record(&self, id: &DeviceId) -> Option<Device> {
        self.devices.get(id).cloned()
    }

    fn key_holder(&self, key: &PublicKey) -> Option<PrincipalId> {
        let person = self.people.values().find(|person| &person.key == key);
        let device = self.devices.values().find(|device| &device.key == key);
        person
            .map(|person| person.id.clone())
            .or_else(|| device.map(|device| device.principal.clone()))
    }

    fn invite(&self, id: &InviteId) -> Option<Invite> {
        self.invites.get(id).cloned()
    }

    fn invite_by_key(&self, key: &PublicKey) -> Option<Invite> {
        self.invites
            .values()
            .find(|invite| &invite.statement.statement.key == key)
            .cloned()
    }

    fn open_invites(&self, now_ms: i64, limit: usize) -> usize {
        self.invites
            .values()
            .filter(|invite| invite.is_open(now_ms))
            .filter(|invite| {
                let maker = self.people.get(&invite.statement.statement.by);
                maker.is_some_and(|person| person.gone.is_none())
            })
            .take(limit)
            .count()
    }

    fn conversation(&self, id: &ResourceId) -> Option<Conversation> {
        self.conversations.get(id).cloned()
    }

    fn channels_like(
        &self,
        name: &str,
        principal: &PrincipalId,
        set_roles: &[RoleName],
        limit: usize,
    ) -> Vec<ResourceId> {
        let looks = Some(looks_like(name));
        let kind = kind::of(kind::CONVERSATION);
        let scope = self.scope();
        let policy = &self.policy;
        let candidates =
            policy.candidate_objects(principal, &scope, &kind, set_roles, None, usize::MAX);
        let like = candidates.into_iter().filter(|id| {
            let named = self.conversations.get(id).and_then(|it| it.name.as_deref());
            named.map(looks_like) == looks
        });
        like.take(limit).collect()
    }

    fn channels_made(&self, creator: &PrincipalId, limit: usize) -> usize {
        let made = self.requests.keys().filter(|(by, _)| by == creator);
        made.take(limit).count()
    }

    fn conversation_by_client(
        &self,
        creator: &PrincipalId,
        client_id: &ClientId,
    ) -> Option<ResourceId> {
        self.requests
            .get(&(creator.clone(), client_id.clone()))
            .cloned()
    }

    fn dm_between(&self, parties: &[PrincipalId; 2]) -> Option<ResourceId> {
        self.conversations
            .values()
            .find(|conversation| conversation.parties.as_ref() == Some(parties))
            .map(|conversation| conversation.id.clone())
    }

    fn direct_newest(
        &self,
        party: &PrincipalId,
        before: Option<(i64, &ResourceId)>,
        limit: usize,
    ) -> Vec<(Conversation, i64)> {
        let mut found: Vec<(Conversation, i64)> = self
            .conversations
            .values()
            .filter(|conversation| {
                conversation
                    .parties
                    .as_ref()
                    .is_some_and(|parties| parties.contains(party))
            })
            .filter_map(|conversation| {
                let newest = self
                    .messages
                    .get(&(conversation.id.clone(), conversation.last_seq))?;
                Some((conversation.clone(), newest.created_at_ms))
            })
            .filter(|(conversation, at_ms)| {
                before.is_none_or(|(before_ms, before_id)| {
                    (*at_ms, &conversation.id) < (before_ms, before_id)
                })
            })
            .collect();
        found.sort_by(|(one, one_ms), (other, other_ms)| {
            (other_ms, &other.id).cmp(&(one_ms, &one.id))
        });
        found.truncate(limit);
        found
    }

    fn message(&self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        self.messages.get(&(conversation.clone(), seq)).cloned()
    }

    fn newest_version(&self, conversation: &ResourceId, first: u64) -> Option<u64> {
        self.said_in(conversation)
            .rfind(|message| {
                message.deleted_at_ms.is_none()
                    && message.replaces.is_some_and(|it| it.first == first)
            })
            .map(|message| message.seq)
    }

    fn replaced_after(&self, conversation: &ResourceId, seq: u64) -> u64 {
        self.said_in(conversation)
            .filter(|message| message.seq > seq && message.replaced_by.is_some())
            .count() as u64
    }

    fn last_by(&self, conversation: &ResourceId, author: &PrincipalId) -> Option<u64> {
        self.said_in(conversation)
            .rfind(|message| &message.author == author)
            .map(|message| message.seq)
    }

    fn file_sent_before(
        &self,
        conversation: &ResourceId,
        uploader: &PrincipalId,
        name: &str,
        seq: u64,
    ) -> Option<u64> {
        self.uploads
            .values()
            .filter(|upload| {
                &upload.conversation == conversation
                    && &upload.uploader == uploader
                    && upload.file.name == name
            })
            .filter_map(|upload| upload.attached_to)
            .filter(|at| *at < seq)
            .max()
    }

    fn open_asks(&self, conversation: &ResourceId, limit: usize) -> Vec<u64> {
        let from = (conversation.clone(), 0);
        let open = |message: &&Message| {
            message
                .ask
                .as_ref()
                .is_some_and(|ask| ask.state == AskState::Open)
        };
        self.messages
            .range(from..)
            .map(|(_, message)| message)
            .take_while(|message| &message.conversation == conversation)
            .filter(open)
            .take(limit)
            .map(|message| message.seq)
            .collect()
    }

    fn due_asks(&self, at_ms: i64, limit: usize) -> Vec<(ResourceId, u64)> {
        let mut due: Vec<(i64, ResourceId, u64)> = self
            .messages
            .values()
            .filter_map(|message| {
                let ask = message
                    .ask
                    .as_ref()
                    .filter(|ask| ask.state == AskState::Open)?;
                let by = ask.question.by_ms.filter(|by| *by <= at_ms)?;
                Some((by, message.conversation.clone(), message.seq))
            })
            .collect();
        due.sort();
        due.into_iter()
            .take(limit)
            .map(|(_, conversation, seq)| (conversation, seq))
            .collect()
    }

    fn next_due(&self, after_ms: i64) -> Option<i64> {
        self.messages
            .values()
            .filter_map(|message| message.ask.as_ref())
            .filter(|ask| ask.state == AskState::Open)
            .filter_map(|ask| ask.question.by_ms)
            .filter(|by| *by > after_ms)
            .min()
    }

    fn message_by_client(&self, author: &PrincipalId, client_id: &ClientId) -> Option<Message> {
        self.messages
            .values()
            .find(|message| &message.author == author && &message.client_id == client_id)
            .cloned()
    }

    fn messages(
        &self,
        conversation: &ResourceId,
        among: Among,
        range: Range,
        limit: usize,
    ) -> Vec<Message> {
        let wanted = self
            .messages
            .range((conversation.clone(), 0)..=(conversation.clone(), u64::MAX))
            .map(|(_, message)| message)
            .filter(|message| among.holds(message.thread_root));
        match range {
            Range::Unknown => Vec::new(),
            Range::After(seq) => wanted
                .filter(|message| message.seq > seq)
                .take(limit)
                .cloned()
                .collect(),
            Range::Latest | Range::Before(_) => {
                let before = match range {
                    Range::Before(seq) => seq,
                    _ => u64::MAX,
                };
                let mut newest: Vec<Message> = wanted
                    .rev()
                    .filter(|message| message.seq < before)
                    .take(limit)
                    .cloned()
                    .collect();
                newest.reverse();
                newest
            }
        }
    }

    /// A text matches when the message says every word of it, in any
    /// case.
    fn search(
        &self,
        text: &str,
        conversations: &[ResourceId],
        before: Option<&SearchCursor>,
        limit: usize,
    ) -> Vec<Message> {
        let sought = Sought::new(text);
        let mut found: Vec<&Message> = self
            .messages
            .values()
            .filter(|message| {
                conversations.contains(&message.conversation)
                    && message.deleted_at_ms.is_none()
                    && sought.is_in(&message.body)
                    && before.is_none_or(|before| &SearchCursor::of(message) < before)
            })
            .collect();
        found.sort_by_key(|message| std::cmp::Reverse(SearchCursor::of(message)));
        found.into_iter().take(limit).cloned().collect()
    }

    fn agent_principal(&self, home: &HomeId, agent: &AgentRef) -> Option<PrincipalId> {
        self.agents
            .iter()
            .find(|(_, (at, named))| at == home && named == agent)
            .map(|(principal, _)| principal.clone())
    }

    fn agent_home(&self, principal: &PrincipalId) -> Option<(HomeId, AgentRef)> {
        self.agents.get(principal).cloned()
    }

    fn managers(&self, agent: &PrincipalId) -> Vec<PrincipalId> {
        self.managers.get(agent).cloned().unwrap_or_default()
    }

    fn message_deliveries(&self, conversation: &ResourceId, seq: u64) -> Vec<Delivery> {
        let mut seen = std::collections::BTreeSet::new();
        let mut latest: Vec<_> = self
            .deliveries
            .iter()
            .rev()
            .filter(|d| {
                &d.conversation == conversation && d.seq == seq && seen.insert(&d.principal)
            })
            .cloned()
            .collect();
        latest.reverse();
        latest
    }

    fn unread_updates(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        through: u64,
    ) -> Vec<Delivery> {
        let mut seen = std::collections::BTreeSet::new();
        self.deliveries
            .iter()
            .rev()
            .filter(|d| {
                &d.conversation == conversation
                    && &d.principal == principal
                    && d.seq <= through
                    && seen.insert(d.seq)
                    && d.state == DeliveryState::Taken
                    && d.update.as_ref().is_some_and(|update| !update.read)
            })
            .cloned()
            .collect()
    }

    fn delivery(&self, id: &DeliveryId) -> Option<Delivery> {
        self.deliveries.iter().find(|it| &it.id == id).cloned()
    }

    fn pending_deliveries(
        &self,
        home: &HomeId,
        after: Option<&DeliveryId>,
        limit: usize,
    ) -> Vec<Delivery> {
        let made_after = after
            .and_then(|after| self.deliveries.iter().position(|it| &it.id == after))
            .map_or(0, |at| at + 1);
        self.deliveries[made_after..]
            .iter()
            .filter(|delivery| &delivery.home == home && delivery.state == DeliveryState::Pending)
            .take(limit)
            .cloned()
            .collect()
    }

    fn queued(&self, agent: &PrincipalId, limit: usize) -> usize {
        self.deliveries
            .iter()
            .filter(|delivery| {
                &delivery.principal == agent && delivery.state == DeliveryState::Pending
            })
            .take(limit)
            .count()
    }

    fn upload(&self, conversation: &ResourceId, id: &AttachmentId) -> Option<Upload> {
        self.uploads
            .get(&(conversation.clone(), id.clone()))
            .cloned()
    }

    fn upload_by_client(&self, uploader: &PrincipalId, client_id: &ClientId) -> Option<Upload> {
        self.uploads
            .values()
            .find(|upload| &upload.uploader == uploader && &upload.client_id == client_id)
            .cloned()
    }

    fn decisions(&self, project: &str, limit: usize) -> Vec<Decision> {
        self.decisions
            .values()
            .filter(|decision| decision.project == project)
            .take(limit)
            .cloned()
            .collect()
    }

    fn decision(&self, number: u64) -> Option<Decision> {
        self.decisions.get(&number).cloned()
    }

    fn decision_from(&self, conversation: &ResourceId, seq: u64) -> Option<Decision> {
        self.decisions
            .values()
            .find(|decision| &decision.conversation == conversation && decision.seq == seq)
            .cloned()
    }

    fn last_decision(&self) -> u64 {
        self.last_decision
    }

    fn quote(&self, id: &QuoteId) -> Option<Quote> {
        self.quotes.get(id).cloned()
    }

    fn quote_for(&self, conversation: &ResourceId, seq: u64) -> Option<Quote> {
        self.quotes
            .values()
            .find(|quote| &quote.conversation == conversation && quote.seq == seq)
            .cloned()
    }

    fn message_origin(&self, conversation: &ResourceId, seq: u64) -> Option<PersonOrigin> {
        self.origins.get(&(conversation.clone(), seq)).copied()
    }

    fn stored_kibibytes(&self, member: &PrincipalId) -> u32 {
        self.uploads
            .values()
            .filter(|upload| &upload.member == member)
            .fold(0, |kept: u32, upload| {
                kept.saturating_add(kibibytes(upload.file.bytes))
            })
    }

    fn disk(&self) -> Disk {
        self.disk
    }

    fn notification_pref(
        &self,
        principal: &PrincipalId,
        conversation: Option<&ResourceId>,
    ) -> Option<NotificationPref> {
        self.prefs
            .get(&(principal.clone(), conversation.cloned()))
            .copied()
    }

    fn muted(&self, principal: &PrincipalId, limit: usize) -> Vec<PrincipalId> {
        self.muted
            .get(principal)
            .map(|muted| muted.iter().take(limit).cloned().collect())
            .unwrap_or_default()
    }

    fn is_muted(&self, principal: &PrincipalId, person: &PrincipalId) -> bool {
        self.muted
            .get(principal)
            .is_some_and(|muted| muted.contains(person))
    }

    fn follows(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        root: u64,
    ) -> Option<bool> {
        self.follows
            .get(&(conversation.clone(), root))?
            .iter()
            .find(|(follower, _)| follower == principal)
            .map(|(_, on)| *on)
    }

    fn followers(
        &self,
        conversation: &ResourceId,
        root: u64,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId> {
        let thread = self.follows.get(&(conversation.clone(), root));
        let mut following: Vec<PrincipalId> = thread
            .into_iter()
            .flatten()
            .filter(|(follower, on)| *on && after.is_none_or(|after| follower > after))
            .map(|(follower, _)| follower.clone())
            .collect();
        following.sort();
        following.truncate(limit);
        following
    }

    fn retention(&self, conversation: Option<&ResourceId>) -> Option<Retention> {
        self.retention.get(&conversation.cloned()).copied()
    }

    fn seq_before(&self, conversation: &ResourceId, at_ms: i64) -> u64 {
        let found = self.conversations.get(conversation);
        let left = found.map_or(0, |found| found.purged_through) + 1;
        let mut through = 0;
        for ((_, seq), message) in self
            .messages
            .range((conversation.clone(), left)..=(conversation.clone(), u64::MAX))
        {
            if message.created_at_ms >= at_ms {
                break;
            }
            through = *seq;
        }
        through
    }

    fn stale_uploads(
        &self,
        conversation: &ResourceId,
        at_ms: i64,
        limit: usize,
    ) -> Vec<AttachmentId> {
        let mut stale: Vec<&Upload> = self
            .uploads
            .values()
            .filter(|upload| {
                &upload.conversation == conversation
                    && upload.attached_to.is_none()
                    && upload.created_at_ms < at_ms
            })
            .collect();
        stale.sort_by_key(|upload| upload.created_at_ms);
        stale
            .into_iter()
            .take(limit)
            .map(|upload| upload.file.id.clone())
            .collect()
    }

    fn audit_tail(&self) -> Option<AuditEntry> {
        self.audit.borrow().last().cloned()
    }

    fn audit_after(&self, seq: u64, limit: usize) -> Vec<AuditEntry> {
        self.audit
            .borrow()
            .iter()
            .filter(|entry| entry.seq > seq)
            .take(limit)
            .cloned()
            .collect()
    }

    fn denials_in(&self, caller: &PrincipalId, window: &Window, limit: usize) -> Vec<Denial> {
        let audit = self.audit.borrow();
        let theirs = audit
            .iter()
            .map(|entry| &entry.record)
            .filter(|record| window.contains(&record.at_ms) && &record.caller == caller);
        let mut denied: Vec<(i64, &Denial)> = theirs
            .filter_map(|record| Some((record.at_ms, record.denied.as_ref()?)))
            .collect();
        denied.sort_by_key(|(at_ms, _)| *at_ms);
        let denied = denied.into_iter().take(limit);
        denied.map(|(_, denial)| denial.clone()).collect()
    }

    fn audited_in(&self, record: &AuditRecord, window: &Window) -> bool {
        self.audit
            .borrow()
            .iter()
            .filter(|entry| window.contains(&entry.record.at_ms))
            .any(|entry| entry.record.repeats(record))
    }

    fn limit(&self, kind: &LimitKind, place: &LimitPlace) -> Option<Limit> {
        self.limits.get(&(kind.clone(), place.clone())).copied()
    }

    fn counter(&self, key: &CounterKey) -> Option<Counter> {
        self.counters.get(key).copied()
    }

    fn log_head(&self) -> u64 {
        self.log.last().map_or(0, |entry| entry.seq)
    }

    fn log_after(&self, seq: u64, limit: usize) -> Vec<LogEntry> {
        self.log
            .iter()
            .filter(|entry| entry.seq > seq)
            .take(limit)
            .cloned()
            .collect()
    }

    fn last_read(&self, principal: &PrincipalId, conversation: &ResourceId) -> u64 {
        self.read
            .get(&(principal.clone(), conversation.clone()))
            .copied()
            .unwrap_or(0)
    }

    fn mentions_after(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        seq: u64,
        limit: usize,
    ) -> usize {
        self.messages
            .range((conversation.clone(), seq.saturating_add(1))..=(conversation.clone(), u64::MAX))
            .filter(|(_, message)| {
                message.deleted_at_ms.is_none() && message.mentions.contains(principal)
            })
            .take(limit)
            .count()
    }
}
