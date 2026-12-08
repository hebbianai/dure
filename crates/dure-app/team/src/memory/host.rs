//! One organization, held in memory.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::admission::{Counter, CounterKey, Limit, LimitPlace};
use crate::audit::{AuditEntry, AuditRecord};
use crate::conversation::{Conversation, Delivery, DeliveryState, Message, Range, Reaction};
use crate::file::Upload;
use crate::host::{
    Answer, Caller, Change, Command, Deliver, Dispatch, Founded, Founding, Host, HostFacts,
    IdSource, LogEntry, Notice, Outcome, Query, Refusal, Reply, Request, SearchCursor, announce,
    answer, decide, dispatch, found, swept, witnessed,
};
use crate::id::{
    AgentRef, AttachmentId, ClientId, DeliveryId, DeviceId, Handle, HomeId, LimitKind, OrgId,
    PrincipalId, RelationId, ResourceId, ResourceKind, RoleName,
};
use crate::names::kind;
use crate::notify::{Alert, NotificationPref};
use crate::policy::{Context, Policy, PolicyFacts, PolicySnapshot, RelationRow};
use crate::principal::{
    Device, DeviceFacts, OrganizationFacts, Person, PrincipalFacts, Standing, Tombstone,
};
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
    tombstones: BTreeMap<PrincipalId, Tombstone>,
    conversations: BTreeMap<ResourceId, Conversation>,
    /// The conversation each creator's request made, by its client id.
    requests: BTreeMap<(PrincipalId, ClientId), ResourceId>,
    messages: BTreeMap<(ResourceId, u64), Message>,
    /// A message's place, by its resource id.
    places: BTreeMap<ResourceId, (ResourceId, u64)>,
    agents: BTreeMap<PrincipalId, (HomeId, AgentRef)>,
    managers: BTreeMap<PrincipalId, Vec<PrincipalId>>,
    deliveries: BTreeMap<DeliveryId, Delivery>,
    /// The files received, by conversation. Their bytes are not kept here.
    uploads: BTreeMap<(ResourceId, AttachmentId), Upload>,
    disk_low: bool,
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

/// Adds one principal's reaction of one kind, or takes it away. A kind
/// nobody gives any more is gone.
fn set_reaction(reactions: &mut Vec<Reaction>, principal: PrincipalId, emoji: String, on: bool) {
    let kind = reactions
        .iter()
        .position(|reaction| reaction.emoji == emoji);
    match (kind, on) {
        (Some(kind), true) => {
            if !reactions[kind].by.contains(&principal) {
                reactions[kind].by.push(principal);
            }
        }
        (None, true) => reactions.push(Reaction {
            emoji,
            by: vec![principal],
        }),
        (Some(kind), false) => {
            reactions[kind].by.retain(|by| by != &principal);
            if reactions[kind].by.is_empty() {
                reactions.remove(kind);
            }
        }
        (None, false) => {}
    }
}

/// Ids that count up, so the order of ids is the order of creation.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ids {
    counted: u64,
    /// The id the next conversation gets, when whoever runs the host chose
    /// one for it ([`MemoryHost::run_naming`]).
    conversation: Option<ResourceId>,
}

impl Ids {
    fn next(&mut self, prefix: &str) -> String {
        self.counted += 1;
        format!("{prefix}-{:06}", self.counted)
    }
}

impl IdSource for Ids {
    fn relation(&mut self) -> RelationId {
        RelationId::new(self.next("rel")).expect("a counted id is valid")
    }

    fn conversation(&mut self) -> ResourceId {
        self.conversation
            .take()
            .unwrap_or_else(|| ResourceId::new(self.next("cnv")).expect("a counted id is valid"))
    }

    fn principal(&mut self) -> PrincipalId {
        PrincipalId::new(self.next("prn")).expect("a counted id is valid")
    }

    fn device(&mut self) -> DeviceId {
        DeviceId::new(self.next("mdev")).expect("a counted id is valid")
    }

    fn message(&mut self) -> ResourceId {
        ResourceId::new(self.next("msg")).expect("a counted id is valid")
    }

    fn delivery(&mut self) -> DeliveryId {
        DeliveryId::new(self.next("dlv")).expect("a counted id is valid")
    }

    fn attachment(&mut self) -> AttachmentId {
        AttachmentId::new(self.next("att")).expect("a counted id is valid")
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
            tombstones: BTreeMap::new(),
            conversations: BTreeMap::new(),
            requests: BTreeMap::new(),
            messages: BTreeMap::new(),
            places: BTreeMap::new(),
            agents: BTreeMap::new(),
            managers: BTreeMap::new(),
            deliveries: BTreeMap::new(),
            uploads: BTreeMap::new(),
            disk_low: false,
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

    pub fn organization(&self) -> &OrgId {
        &self.organization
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
        self.deliveries.values()
    }

    /// Says whether the disk has less free than the host keeps, as a store
    /// on a real disk would find out.
    pub fn set_disk_low(&mut self, low: bool) {
        self.disk_low = low;
    }

    /// The whole log, oldest first, for a test to read what was written.
    pub fn log(&self) -> &[LogEntry] {
        &self.log
    }

    /// Founds the organization this store was made for.
    pub fn found(
        &mut self,
        policy: &Policy,
        context: &Context,
        founding: &Founding,
    ) -> Result<Founded, Refusal> {
        let mut ids = self.ids.clone();
        let host = Host {
            policy,
            facts: &*self,
            organization: &self.organization,
        };
        let founded = found(&host, &mut ids, context, founding)?;
        self.ids = ids;
        self.apply(founded.changes.clone());
        Ok(founded)
    }

    /// What one command would do: everything [`MemoryHost::run`] does with
    /// it, done by nobody.
    pub fn decide(
        &self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
    ) -> Result<Outcome, Refusal> {
        let host = Host {
            policy,
            facts: self,
            organization: &self.organization,
        };
        decide(&host, &mut self.ids.clone(), caller, command)
    }

    /// Carries out one command: decides it, and applies what it decided.
    pub fn run(
        &mut self,
        policy: &Policy,
        caller: &Caller,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        let mut ids = self.ids.clone();
        let host = Host {
            policy,
            facts: &*self,
            organization: &self.organization,
        };
        match decide(&host, &mut ids, caller, command) {
            Ok(outcome) => {
                self.ids = ids;
                self.apply(outcome.changes);
                Ok(outcome.reply)
            }
            Err(refusal) => {
                // Nothing was changed. That it was refused is recorded.
                let request = Request::Command(command);
                let recorded = witnessed(&host, caller, request, Some(&refusal));
                self.apply(recorded);
                Err(refusal)
            }
        }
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
        let host = Host {
            policy,
            facts: self,
            organization: &self.organization,
        };
        let answered = answer(&host, caller, query);
        let request = Request::Query(query);
        for change in witnessed(&host, caller, request, answered.as_ref().err()) {
            if let Change::Audit(entry) = change {
                self.audit.borrow_mut().push(entry);
            }
        }
        answered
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
        for delivery in self.pending_deliveries(home, usize::MAX) {
            let host = Host {
                policy,
                facts: &*self,
                organization: &self.organization,
            };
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
            let host = Host {
                policy,
                facts: &*self,
                organization: &self.organization,
            };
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
        let host = Host {
            policy,
            facts: &*self,
            organization: &self.organization,
        };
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
                Change::Found { facts, .. } => {
                    self.policy
                        .add_organization(self.organization.clone(), facts);
                }
                Change::AddPerson { facts, person } => {
                    self.policy.add_principal(person.id.clone(), facts);
                    self.people.insert(person.id.clone(), person);
                }
                Change::AddDevice(device) => {
                    self.policy.add_device(device.id.clone(), device.facts());
                    self.devices.insert(device.id.clone(), device);
                }
                Change::Remove(tombstone) => {
                    if let Some(facts) = self.policy.principal(&tombstone.person) {
                        let removed = PrincipalFacts {
                            standing: Standing::Removed,
                            ..facts
                        };
                        self.policy.add_principal(tombstone.person.clone(), removed);
                    }
                    self.tombstones.insert(tombstone.person.clone(), tombstone);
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
                    self.messages.insert(place, message);
                }
                Change::EditMessage {
                    conversation,
                    seq,
                    body,
                    edited_at_ms,
                } => {
                    if let Some(message) = self.messages.get_mut(&(conversation, seq)) {
                        message.body = body;
                        message.edited_at_ms = Some(edited_at_ms);
                    }
                }
                Change::DeleteMessage {
                    conversation,
                    seq,
                    deleted_at_ms,
                } => {
                    if let Some(message) = self.messages.get_mut(&(conversation.clone(), seq)) {
                        message.body.clear();
                        message.reactions.clear();
                        for file in message.attachments.drain(..) {
                            self.uploads.remove(&(conversation.clone(), file.id));
                        }
                        message.deleted_at_ms = Some(deleted_at_ms);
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
                    self.deliveries.insert(delivery.id.clone(), delivery);
                }
                Change::SettleDelivery { id, state } => {
                    if let Some(delivery) = self.deliveries.get_mut(&id) {
                        delivery.state = state;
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
                } => {
                    let gone = |at: &ResourceId, seq: u64| at == &conversation && seq <= through;
                    self.messages.retain(|(at, seq), _| !gone(at, *seq));
                    self.places.retain(|_, (at, seq)| !gone(at, *seq));
                    self.uploads.retain(|(at, _), upload| {
                        !upload.attached_to.is_some_and(|seq| gone(at, seq))
                    });
                    self.deliveries
                        .retain(|_, delivery| !gone(&delivery.conversation, delivery.seq));
                    self.follows.retain(|(at, root), _| !gone(at, *root));
                    if let Some(found) = self.conversations.get_mut(&conversation) {
                        found.purged_through = through;
                    }
                }
                Change::DropUpload { conversation, id } => {
                    self.uploads.remove(&(conversation, id));
                }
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
                }
            }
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

    /// The messages of `conversation` under `root` (or the top-level ones)
    /// in `range`, ascending.
    fn page(
        &self,
        conversation: &ResourceId,
        root: Option<u64>,
        range: Range,
        limit: usize,
    ) -> Vec<Message> {
        let wanted = self
            .messages
            .range((conversation.clone(), 0)..=(conversation.clone(), u64::MAX))
            .map(|(_, message)| message)
            .filter(|message| message.thread_root == root);
        match range {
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
        after: Option<&ResourceId>,
        limit: usize,
    ) -> Vec<ResourceId> {
        self.policy
            .candidate_objects(principal, scope, kind, after, limit)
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

impl HostFacts for MemoryHost {
    fn person(&self, id: &PrincipalId) -> Option<Person> {
        self.people.get(id).cloned()
    }

    fn person_called(&self, handle: &Handle) -> Option<PrincipalId> {
        self.people
            .values()
            .filter(|person| &person.handle == handle)
            .find(|person| {
                self.policy
                    .principal(&person.id)
                    .is_some_and(|facts| facts.standing != Standing::Removed)
            })
            .map(|person| person.id.clone())
    }

    fn tombstone(&self, person: &PrincipalId) -> Option<Tombstone> {
        self.tombstones.get(person).cloned()
    }

    fn people(&self, after: Option<&PrincipalId>, limit: usize) -> Vec<Person> {
        self.people
            .values()
            .filter(|person| after.is_none_or(|after| &person.id > after))
            .take(limit)
            .cloned()
            .collect()
    }

    fn devices_of(&self, person: &PrincipalId, limit: usize) -> Vec<Device> {
        self.devices
            .values()
            .filter(|device| &device.principal == person)
            .take(limit)
            .cloned()
            .collect()
    }

    fn conversation(&self, id: &ResourceId) -> Option<Conversation> {
        self.conversations.get(id).cloned()
    }

    fn channel_named(&self, name: &str) -> Option<ResourceId> {
        self.conversations
            .values()
            .find(|conversation| conversation.name.as_deref() == Some(name))
            .map(|conversation| conversation.id.clone())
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

    fn message(&self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        self.messages.get(&(conversation.clone(), seq)).cloned()
    }

    fn message_by_client(&self, author: &PrincipalId, client_id: &ClientId) -> Option<Message> {
        self.messages
            .values()
            .find(|message| &message.author == author && &message.client_id == client_id)
            .cloned()
    }

    fn timeline(&self, conversation: &ResourceId, range: Range, limit: usize) -> Vec<Message> {
        self.page(conversation, None, range, limit)
    }

    fn replies(
        &self,
        conversation: &ResourceId,
        root: u64,
        range: Range,
        limit: usize,
    ) -> Vec<Message> {
        self.page(conversation, Some(root), range, limit)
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
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let mut found: Vec<&Message> = self
            .messages
            .values()
            .filter(|message| {
                let body = message.body.to_lowercase();
                conversations.contains(&message.conversation)
                    && message.deleted_at_ms.is_none()
                    && words.iter().all(|word| body.contains(word))
                    && before.is_none_or(|before| &SearchCursor::of(message) < before)
            })
            .collect();
        found.sort_by_key(|message| std::cmp::Reverse(SearchCursor::of(message)));
        found.into_iter().take(limit).cloned().collect()
    }

    fn agent_principal(
        &self,
        owner: &PrincipalId,
        home: &HomeId,
        agent: &AgentRef,
    ) -> Option<PrincipalId> {
        self.agents
            .iter()
            .find(|(principal, (at, named))| {
                at == home
                    && named == agent
                    && self
                        .policy
                        .principal(principal)
                        .is_some_and(|facts| facts.owner.as_ref() == Some(owner))
            })
            .map(|(principal, _)| principal.clone())
    }

    fn agent_home(&self, principal: &PrincipalId) -> Option<(HomeId, AgentRef)> {
        self.agents.get(principal).cloned()
    }

    fn managers(&self, agent: &PrincipalId) -> Vec<PrincipalId> {
        self.managers.get(agent).cloned().unwrap_or_default()
    }

    fn delivery(&self, id: &DeliveryId) -> Option<Delivery> {
        self.deliveries.get(id).cloned()
    }

    fn pending_deliveries(&self, home: &HomeId, limit: usize) -> Vec<Delivery> {
        self.deliveries
            .values()
            .filter(|delivery| &delivery.home == home && delivery.state == DeliveryState::Pending)
            .take(limit)
            .cloned()
            .collect()
    }

    fn queued(&self, agent: &PrincipalId, limit: usize) -> usize {
        self.deliveries
            .values()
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

    fn stored_bytes(&self, member: &PrincipalId) -> u64 {
        self.uploads
            .values()
            .filter(|upload| &upload.member == member)
            .map(|upload| upload.file.bytes)
            .sum()
    }

    fn disk_low(&self) -> bool {
        self.disk_low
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

    fn followers(&self, conversation: &ResourceId, root: u64, limit: usize) -> Vec<PrincipalId> {
        self.follows
            .get(&(conversation.clone(), root))
            .map(|thread| {
                thread
                    .iter()
                    .filter(|(_, on)| *on)
                    .take(limit)
                    .map(|(follower, _)| follower.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn retention(&self, conversation: Option<&ResourceId>) -> Option<Retention> {
        self.retention.get(&conversation.cloned()).copied()
    }

    fn seq_before(&self, conversation: &ResourceId, at_ms: i64) -> u64 {
        let mut through = 0;
        for ((_, seq), message) in self
            .messages
            .range((conversation.clone(), 0)..=(conversation.clone(), u64::MAX))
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

    fn denials_since(&self, caller: &PrincipalId, since_ms: i64, limit: usize) -> usize {
        self.audit
            .borrow()
            .iter()
            .rev()
            .take_while(|entry| entry.record.at_ms >= since_ms)
            .filter(|entry| &entry.record.caller == caller && entry.record.denied.is_some())
            .take(limit)
            .count()
    }

    fn audited_since(&self, record: &AuditRecord, since_ms: i64) -> bool {
        self.audit
            .borrow()
            .iter()
            .rev()
            .take_while(|entry| entry.record.at_ms >= since_ms)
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
