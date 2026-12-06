//! A small team organization built through the host's own commands, with
//! two people's backends linked to it.
//!
//! Harbor has Mina (owner), Theo and Zoe (members) and Vera (viewer). Mina's
//! backend runs `lead`, which manages `reviewer`; Theo's runs `bot`.

use dure_team::conversation::Visibility;
use dure_team::home::HomeAgent;
use dure_team::host::{Answer, Caller, Command, Query, Refusal, Reply};
use dure_team::id::{
    AgentRef, ClientId, HomeId, OrgId, PrincipalId, PrincipalKind, RelationId, ResourceId, RoleName,
};
use dure_team::memory::{Link, MemoryHome, MemoryHost};
use dure_team::policy::{Condition, Context, Policy, RelationRow, Subject};
use dure_team::principal::{OrganizationFacts, OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};

pub const NOW: i64 = 1_000;
pub const HARBOR: &str = "org-harbor";

pub fn principal(id: &str) -> PrincipalId {
    PrincipalId::new(id).expect("a principal id")
}

pub fn conversation(id: &str) -> ResourceId {
    ResourceId::new(id).expect("a conversation id")
}

pub fn agent(id: &str) -> AgentRef {
    AgentRef::new(id).expect("an agent ref")
}

pub fn home(id: &str) -> HomeId {
    HomeId::new(id).expect("a home id")
}

pub fn org(id: &str) -> OrgId {
    OrgId::new(id).expect("an organization id")
}

pub struct World {
    pub policy: Policy,
    pub host: MemoryHost,
    pub mina_home: MemoryHome,
    pub theo_home: MemoryHome,
    clients: u64,
}

/// A person's caller on a device that holds the organization's key.
pub fn caller(person: &str) -> Caller {
    Caller {
        principal: principal(person),
        device: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: true,
        },
    }
}

/// An organization with its people and their roles in it. What no command
/// creates yet is written straight into the facts.
pub fn organization(id: &str, kind: OrganizationKind, people: &[(&str, &[&str])]) -> MemoryHost {
    let organization = org(id);
    let person = (kind == OrganizationKind::Personal).then(|| principal(people[0].0));
    let mut host = MemoryHost::new(organization.clone(), OrganizationFacts { kind, person });
    let scope = Scope::Organization(organization.clone());
    let on = ResourceRef::new(
        scope.clone(),
        dure_team::id::ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&organization),
    );
    for (name, roles) in people {
        host.policy_facts().add_principal(
            principal(name),
            PrincipalFacts {
                scope: scope.clone(),
                kind: PrincipalKind::new("person").expect("valid"),
                standing: Standing::Active,
                owner: None,
                expires_at_ms: None,
            },
        );
        for role in *roles {
            host.policy_facts().add_row(RelationRow {
                id: RelationId::new(format!("r-{name}-{role}")).expect("valid"),
                subject: Subject::Principal {
                    id: principal(name),
                },
                role: RoleName::new(*role).expect("valid"),
                object: on.clone(),
                condition: Condition::default(),
            });
        }
    }
    host
}

/// A member row as a command would write it, for what no command writes
/// yet: entering a private channel.
pub fn member_row(id: &str, person: &str, channel: &str) -> RelationRow {
    RelationRow {
        id: RelationId::new(id).expect("valid"),
        subject: Subject::Principal {
            id: principal(person),
        },
        role: RoleName::new("conversation.member").expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            dure_team::id::ResourceKind::new("conversation").expect("valid"),
            conversation(channel),
        ),
        condition: Condition::default(),
    }
}

impl World {
    /// The principal Mina's backend recorded for one of her agents.
    pub fn mina_home_principal(&self, name: &str) -> PrincipalId {
        use dure_team::home::HomeFacts;
        self.mina_home
            .principal_of(&agent(name))
            .expect("a registered agent")
    }

    pub fn harbor() -> Self {
        let host = organization(
            HARBOR,
            OrganizationKind::Team,
            &[
                ("prn-mina", &["organization.owner", "organization.member"]),
                ("prn-theo", &["organization.member"]),
                ("prn-zoe", &["organization.member"]),
                ("prn-vera", &["organization.viewer"]),
            ],
        );
        let mut mina_home = MemoryHome::new(home("home-mina"));
        mina_home.join(org(HARBOR), principal("prn-mina"));
        let mut theo_home = MemoryHome::new(home("home-theo"));
        theo_home.join(org(HARBOR), principal("prn-theo"));
        Self {
            policy: Policy::v1(),
            host,
            mina_home,
            theo_home,
            clients: 0,
        }
    }

    pub fn run(&mut self, person: &str, command: Command) -> Result<Reply, Refusal> {
        self.host.run(&self.policy, &caller(person), &command)
    }

    pub fn ask(&self, person: &str, query: Query) -> Result<Answer, Refusal> {
        self.host.ask(&self.policy, &caller(person), &query)
    }

    pub fn channel(&mut self, creator: &str, id: &str, visibility: Visibility) {
        let command = Command::CreateChannel {
            id: conversation(id),
            name: id.to_string(),
            visibility,
        };
        self.run(creator, command).expect("the channel is created");
    }

    pub fn join(&mut self, person: &str, id: &str) {
        self.run(
            person,
            Command::Join {
                conversation: conversation(id),
            },
        )
        .expect("joined");
    }

    fn home_of(&mut self, person: &str) -> &mut MemoryHome {
        match person {
            "prn-mina" => &mut self.mina_home,
            "prn-theo" => &mut self.theo_home,
            other => panic!("{other} has no backend in this world"),
        }
    }

    /// Makes one of `owner`'s agents known to the organization and to the
    /// owner's backend, and returns its principal.
    pub fn register(&mut self, owner: &str, name: &str, manager: Option<&str>) -> PrincipalId {
        let home_id = self.home_of(owner).id().clone();
        let command = Command::RegisterAgent {
            home: home_id,
            agent: agent(name),
        };
        let Ok(Reply::Agent { principal }) = self.run(owner, command) else {
            panic!("{name} is registered");
        };
        let facts = HomeAgent {
            organization: org(HARBOR),
            manager: manager.map(agent),
            skips_prompts: false,
        };
        self.home_of(owner)
            .set_agent(agent(name), facts)
            .set_principal(agent(name), principal.clone());
        principal
    }

    pub fn seat(&mut self, owner: &str, id: &str, agent: &PrincipalId) -> Result<Reply, Refusal> {
        let command = Command::SeatAgent {
            conversation: conversation(id),
            agent: agent.clone(),
            managers: Vec::new(),
            with_managers: false,
        };
        self.run(owner, command)
    }

    /// The link between `person`'s backend and the organization's host.
    pub fn link(&mut self, person: &str) -> Link<'_> {
        let home = match person {
            "prn-mina" => &mut self.mina_home,
            "prn-theo" => &mut self.theo_home,
            other => panic!("{other} has no backend in this world"),
        };
        Link {
            policy: &self.policy,
            host: &mut self.host,
            home,
            person: principal(person),
        }
    }

    /// A post command under a client id of its own.
    pub fn message(
        &mut self,
        id: &str,
        thread: Option<u64>,
        body: &str,
        mentions: &[&PrincipalId],
    ) -> Command {
        self.clients += 1;
        Command::Post {
            conversation: conversation(id),
            thread,
            body: body.to_string(),
            mentions: mentions.iter().map(|mention| (*mention).clone()).collect(),
            client_id: ClientId::new(format!("c-{}", self.clients)).expect("valid"),
        }
    }

    /// Posts as a person and returns the message's sequence number.
    pub fn post(
        &mut self,
        person: &str,
        id: &str,
        thread: Option<u64>,
        body: &str,
        mentions: &[&PrincipalId],
    ) -> u64 {
        let command = self.message(id, thread, body, mentions);
        match self.run(person, command) {
            Ok(Reply::Posted { seq }) => seq,
            other => panic!("{person} posts in {id}: {other:?}"),
        }
    }
}
