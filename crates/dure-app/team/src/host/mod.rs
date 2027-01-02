//! The host role: the one backend that holds an organization and is its only
//! writer.
//!
//! Every command is a pure transition. [`decide`] reads the organization
//! through [`HostFacts`], asks [`authorize`] for every permission, and
//! returns the changes to store. It writes nothing itself, so a store applies
//! a transition's changes in one transaction or not at all.

mod admit;
mod agents;
mod ask;
mod asked;
mod audit;
mod channel_members;
mod command;
mod decide;
mod decisions;
mod deliver;
mod directory;
mod entries;
mod facts;
pub mod feature;
mod files;
mod found;
mod frozen;
mod hello;
mod ids;
mod join;
mod limits;
mod log;
mod membership;
mod notify;
mod page;
mod post;
mod query;
mod quotes;
mod react;
mod read;
mod recent;
mod replace;
mod retention;
mod search;
mod serve;
mod signed;
mod staged;
mod watch;

pub use ask::{AskTo, MAX_OPEN_ASKS};
pub use audit::AuditPage;
pub use channel_members::{ChannelMember, ChannelMembersPage};
pub use command::{
    Acting, Caller, Change, Command, Effect, Outcome, Refusal, Reply, Settlement, Why,
};
pub use decide::decide;
pub use deliver::{Deliver, Dispatch, dispatch};
pub use directory::{Newcomer, forgotten};
pub use entries::{Logged, MAX_REVOKED_ENTRIES, MembersPage};
pub use facts::{Among, Disk, HostFacts};
pub use feature::{FEATURES, PERSONAL_FEATURES};
pub use found::{
    Founded, FoundedPersonal, Founding, FoundingName, SEAL_WITHIN_MS, found, found_personal,
};
pub use frozen::{freeze, goes_on_frozen};
pub use hello::{Answered, Greeted, Greeting, Hello, Route, You, greeted};
pub use ids::IdSource;
pub use join::{
    Challenge, HostFrame, INVITE_LASTS_MS, JoinerFrame, MAX_INVITE_CONVERSATIONS, PendingJoin,
    PendingJoinsPage, RequestFrame, opened,
};
pub use log::{Happened, LogEntry};
pub use notify::{Chosen, Notice, announce};
pub use page::{MAX_PAGE_BYTES, MAX_PAGE_ITEMS};
pub use query::{
    AgentDelivery, Answer, ConversationProgress, MessagePage, MessageReceipt, MessageStatus, Query,
    answer,
};
pub use read::{Listed, MAX_MENTIONS_COUNTED};
pub use recent::{Newest, Party, RECENT_TEXT_CHARACTERS, Recent, RecentCursor, RecentPage};
pub use retention::swept;
pub use search::{Hits, MAX_SEARCH_BYTES, MAX_SEARCHED, SearchCursor, Sought};
pub use serve::{
    Served, serve_command, serve_framed_command, serve_framed_query, serve_held_command,
    serve_join, serve_person_command, serve_query,
};
pub use signed::{SignedDelete, SignedEdit, SignedPost};
pub use watch::{CURSOR_LASTS_MS, CursorAt, CursorFor, Cursors, Event, Watched, log_keeps};

use crate::id::{Action, DeviceId, OrgId, PrincipalId, ResourceId};
use crate::identity::IdentityKeys;
use crate::names::{action, kind};
use crate::policy::{AccessRequest, Actor, Allowance, Context, Decision, Policy, authorize, could};
use crate::principal::OrganizationKind;
use crate::resource::{ResourceRef, Scope};

/// One organization on its host: the vocabulary, the facts, which
/// organization they are about, what checks a signature, and where the host
/// is.
pub struct Host<'a> {
    pub policy: &'a Policy,
    pub facts: &'a dyn HostFacts,
    pub organization: &'a OrgId,
    /// What checks the signatures people send. A host signs nothing.
    pub keys: &'a dyn IdentityKeys,
    /// What makes and reads the cursors of whoever watches.
    pub cursors: &'a dyn Cursors,
    /// How this host is reached.
    pub route: &'a Route,
    /// What it does for its members ([`feature`]).
    pub features: &'a [&'static str],
}

impl Host<'_> {
    fn questions_owner(&self) -> Option<PrincipalId> {
        self.facts
            .charter()
            .filter(|charter| charter.kind == OrganizationKind::AgentQuestions)
            .map(|charter| charter.root)
    }

    fn scope(&self) -> Scope {
        Scope::Organization(self.organization.clone())
    }

    /// The organization itself, as the resource organization-wide actions
    /// are asked on. Its id is the organization's.
    fn organization_ref(&self) -> ResourceRef {
        let id = ResourceId::of_organization(self.organization);
        ResourceRef::new(self.scope(), kind::of(kind::ORGANIZATION), id)
    }

    fn conversation_ref(&self, id: &ResourceId) -> ResourceRef {
        ResourceRef::new(self.scope(), kind::of(kind::CONVERSATION), id.clone())
    }

    fn message_ref(&self, id: &ResourceId) -> ResourceRef {
        ResourceRef::new(self.scope(), kind::of(kind::MESSAGE), id.clone())
    }

    /// An agent as a resource. Its id is its principal's.
    fn agent_ref(&self, principal: &PrincipalId) -> ResourceRef {
        let id = ResourceId::of_principal(principal);
        ResourceRef::new(self.scope(), kind::of(kind::AGENT), id)
    }

    fn decision(
        &self,
        actor: &Actor,
        action: Action,
        resource: &ResourceRef,
        context: &Context,
    ) -> Decision {
        let request = AccessRequest {
            actor: actor.clone(),
            action,
            resource: resource.clone(),
            context: context.clone(),
        };
        authorize(self.policy, self.facts, &request)
    }

    fn allow(
        &self,
        actor: &Actor,
        action: Action,
        resource: &ResourceRef,
        context: &Context,
    ) -> Result<Allowance, Refusal> {
        match self.decision(actor, action, resource, context) {
            Decision::Allow(allowance) => Ok(allowance),
            Decision::Deny(reason) => Err(Refusal::Denied(reason)),
        }
    }

    fn allows(
        &self,
        actor: &Actor,
        action: Action,
        resource: &ResourceRef,
        context: &Context,
    ) -> bool {
        self.decision(actor, action, resource, context).is_allowed()
    }

    /// Refuses whatever needs more room than a full disk has.
    fn has_room(&self) -> Result<(), Refusal> {
        match self.facts.disk() {
            Disk::Full => Err(Refusal::DiskLow),
            Disk::Enough | Disk::Low => Ok(()),
        }
    }

    /// What a transition decided, if there is room for it. Every one of them
    /// ends here, whoever asked for it. What only takes away still works on a
    /// full disk: whoever has to be removed is, and whoever wants to leave or
    /// delete does.
    fn taken(&self, changes: Vec<Change>) -> Result<Vec<Change>, Refusal> {
        if changes.iter().any(Change::adds) {
            self.has_room()?;
        }
        Ok(changes)
    }

    /// Whether `actor` could do `name` on `resource` at `now_ms`, were they
    /// to confirm it ([`could`]). Never asked about a request that came in.
    fn could(
        &self,
        actor: &Actor,
        name: &'static str,
        resource: &ResourceRef,
        now_ms: i64,
    ) -> bool {
        could(
            self.policy,
            self.facts,
            actor,
            &action::of(name),
            resource,
            now_ms,
        )
    }

    /// Where `actor` may do `name` on `resource`: asked about someone as
    /// they are, not as one request of theirs came in, so whatever device
    /// the actor is on does not count. They are asked about as themselves,
    /// and then on each device of theirs that is in use.
    ///
    /// It is the evaluator that answers each time. So a row that has run
    /// out, a standing that has ended, a device that was revoked and what
    /// a role requires count as they do for anyone, and a row bound to
    /// some of their devices is theirs all the same, on those devices.
    fn allowed_on(
        &self,
        actor: &Actor,
        name: &'static str,
        resource: &ResourceRef,
        now_ms: i64,
    ) -> Allowed {
        let on = |device: Option<DeviceId>| {
            let there = Actor {
                device,
                ..actor.clone()
            };
            self.could(&there, name, resource, now_ms)
        };
        if on(None) {
            return Allowed::Anywhere;
        }
        let devices: Vec<DeviceId> = self
            .facts
            .devices_of(&actor.principal, now_ms, MAX_DEVICES_ASKED)
            .into_iter()
            .filter(|device| on(Some(device.clone())))
            .collect();
        if devices.is_empty() {
            Allowed::Nowhere
        } else {
            Allowed::On(devices)
        }
    }

    /// Whether `actor` may do `name` on `resource` on any device of theirs
    /// ([`Host::allowed_on`]).
    fn allows_anywhere(
        &self,
        actor: &Actor,
        name: &'static str,
        resource: &ResourceRef,
        now_ms: i64,
    ) -> bool {
        self.allowed_on(actor, name, resource, now_ms) != Allowed::Nowhere
    }

    /// Where `principal` may do `name` on `resource` at `now_ms`, asked
    /// about what they are and not about a request of theirs
    /// ([`Host::allowed_on`]).
    fn may_on(
        &self,
        principal: &PrincipalId,
        name: &'static str,
        resource: &ResourceRef,
        now_ms: i64,
    ) -> Allowed {
        self.allowed_on(&self.standing(principal), name, resource, now_ms)
    }

    /// Whether `principal` may do `name` on `resource` at `now_ms`, on any
    /// device of theirs ([`Host::may_on`]).
    fn may(
        &self,
        principal: &PrincipalId,
        name: &'static str,
        resource: &ResourceRef,
        now_ms: i64,
    ) -> bool {
        self.may_on(principal, name, resource, now_ms) != Allowed::Nowhere
    }
}

/// Where someone may do something.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Allowed {
    /// As themselves, on any device of theirs that is in use.
    Anywhere,
    /// On these devices of theirs only: a row of theirs holds on no other.
    On(Vec<DeviceId>),
    Nowhere,
}

/// The most devices of one person that a question about them is asked on.
const MAX_DEVICES_ASKED: usize = 8;
