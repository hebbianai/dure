//! The host role: the one backend that holds an organization and is its only
//! writer.
//!
//! Every command is a pure transition. [`decide`] reads the organization
//! through [`HostFacts`], asks [`authorize`] for every permission, and
//! returns the changes to store. It writes nothing itself, so a store applies
//! a transition's changes in one transaction or not at all.

mod admit;
mod agents;
mod asked;
mod audit;
mod command;
mod decide;
mod deliver;
mod directory;
mod facts;
mod files;
mod found;
mod join;
mod limits;
mod log;
mod membership;
mod notify;
mod post;
mod query;
mod react;
mod read;
mod retention;
mod search;
mod staged;
mod watch;

pub use audit::{AuditPage, Request, witnessed};
pub use command::{
    Acting, Caller, Change, Command, Effect, IdSource, Outcome, Refusal, Reply, Settlement, Why,
};
pub use decide::decide;
pub use deliver::{Deliver, Dispatch, dispatch};
pub use directory::{ListedMember, MembersPage, Newcomer, forgotten};
pub use facts::HostFacts;
pub use found::{Founded, Founding, SEAL_WITHIN_MS, found};
pub use join::{
    Challenge, HostFrame, INVITE_LASTS_MS, JoinerFrame, Joining, MAX_INVITE_CONVERSATIONS,
    PendingJoin, PendingJoinsPage, Reveal, join,
};
pub use log::{Happened, LogEntry};
pub use notify::{Chosen, Notice, announce};
pub use query::{Answer, MessagePage, Query, answer};
pub use read::{Listed, MAX_MENTIONS_COUNTED};
pub use retention::swept;
pub use search::{Hits, MAX_SEARCH_BYTES, MAX_SEARCHED, SearchCursor};
pub use watch::{Event, MAX_BEHIND, Sent, Watched};

use crate::id::{Action, OrgId, PrincipalId, ResourceId};
use crate::identity::IdentityKeys;
use crate::names::{action, kind};
use crate::policy::{
    AccessRequest, Actor, Allowance, Attested, Context, Decision, Policy, authorize,
};
use crate::resource::{ResourceRef, Scope};

/// One organization on its host: the vocabulary, the facts, which
/// organization they are about, and what checks a signature.
pub struct Host<'a> {
    pub policy: &'a Policy,
    pub facts: &'a dyn HostFacts,
    pub organization: &'a OrgId,
    /// What checks the signatures people send. A host signs nothing.
    pub keys: &'a dyn IdentityKeys,
}

impl Host<'_> {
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

    /// What `actor` could have confirmed of something they only ask about. A
    /// question is not confirmed, and what it asks about would be: so a
    /// device is answered as if it had confirmed it, which what guards its
    /// keys still bounds.
    fn confirmable(&self, actor: &Actor, context: &Context) -> Context {
        let attested = match actor.device {
            Some(_) => Attested::Present,
            None => context.attested,
        };
        Context {
            attested,
            ..context.clone()
        }
    }

    /// Whether `actor` may do `name` on `resource`, on any device of
    /// theirs when the actor names none: asked about someone as they are,
    /// not as one request of theirs came in.
    ///
    /// It is the evaluator that answers each time. So a row that has run
    /// out, a standing that has ended, a device that was revoked and what
    /// a role requires count as they do for anyone, and a row bound to
    /// some of their devices is theirs all the same.
    fn allows_anywhere(
        &self,
        actor: &Actor,
        name: &'static str,
        resource: &ResourceRef,
        context: &Context,
    ) -> bool {
        let devices = match actor.device {
            Some(_) => Vec::new(),
            None => self.facts.devices_of(&actor.principal, MAX_DEVICES_ASKED),
        };
        std::iter::once(actor.device.clone())
            .chain(devices.into_iter().map(Some))
            .any(|device| {
                let on = Actor {
                    device,
                    ..actor.clone()
                };
                self.allows(&on, action::of(name), resource, context)
            })
    }

    /// Whether `principal` may do `name` on `resource` at `now_ms`, asked
    /// about what they are and not about a request of theirs: as
    /// themselves, as if they had confirmed it, on any device of theirs
    /// ([`Host::allows_anywhere`]).
    fn may(
        &self,
        principal: &PrincipalId,
        name: &'static str,
        resource: &ResourceRef,
        now_ms: i64,
    ) -> bool {
        let confirmed = Context {
            now_ms,
            attested: Attested::Present,
        };
        self.allows_anywhere(&self.standing(principal), name, resource, &confirmed)
    }
}

/// The most devices of one person that a question about them is asked on.
const MAX_DEVICES_ASKED: usize = 8;
