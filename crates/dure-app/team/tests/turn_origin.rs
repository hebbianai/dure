//! Whose request an agent's turn belongs to, from
//! `testdata/turn-origin-v1.json`.

mod support;

use std::collections::BTreeMap;

use dure_team::conversation::{Delivery, DeliveryState, Sender};
use dure_team::home::{
    AgentSettings, Held, HomeAgent, HomeChange, HomeFacts, HomeRefusal, InboxRef, MAX_HELD,
    MentionPolicy, Moved, Observed, Origin, Produced, Receipt, Released, Turn, TurnCause, act,
    acting_for, clear_origin, observe, receive, receive_produced, spawned, start_child,
};
use dure_team::host::Deliver;
use dure_team::id::{DeliveryId, InputId, PrincipalId, PrincipalKind, TurnId};
use dure_team::memory::MemoryHome;
use serde::Deserialize;
use support::world::{HARBOR, agent, conversation, home, org, principal};

#[derive(Deserialize)]
struct Vectors {
    scenarios: Vec<Scenario>,
}

#[derive(Deserialize)]
struct Scenario {
    name: String,
    agents: BTreeMap<String, AgentEntry>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AgentEntry {
    manager: Option<String>,
    #[serde(default)]
    skips_prompts: bool,
    mentions: Option<MentionPolicy>,
    #[serde(default)]
    starts_for_others: bool,
}

/// One step: exactly one of the things that can happen, and what the step
/// expects of it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Step {
    deliver: Option<DeliverEntry>,
    produced: Option<ProducedEntry>,
    started: Option<StartedEntry>,
    ended: Option<String>,
    exited: Option<String>,
    acts: Option<String>,
    start_child: Option<StartChildEntry>,
    settings: Option<SettingsEntry>,
    registered: Option<RegisteredEntry>,
    holds: Option<HoldsEntry>,
    acting_for: Option<ActingForEntry>,
    clear: Option<String>,
    expect: Option<String>,
    by_owner: Option<bool>,
    released: Option<Vec<String>>,
    dropped: Option<Vec<String>>,
    on_behalf_of: Option<String>,
    requester: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliverEntry {
    id: String,
    to: String,
    from: String,
    thread: u64,
    organization: Option<String>,
    /// The owners of the agents the request passed through, when it did.
    #[serde(default)]
    through: Vec<String>,
    /// The principal the host names the agent as, when not its own.
    principal: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProducedEntry {
    id: String,
    to: String,
    from: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartedEntry {
    agent: String,
    cause: TurnCause,
    turn: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartChildEntry {
    agent: String,
    child: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsEntry {
    agent: String,
    mentions: Option<MentionPolicy>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisteredEntry {
    agent: String,
    principal: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoldsEntry {
    agent: String,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActingForEntry {
    agent: String,
    requester: Option<String>,
}

fn person(name: &str) -> PrincipalId {
    principal(&format!("prn-{name}"))
}

fn deliver(entry: &DeliverEntry) -> Deliver {
    let sender = if entry.through.is_empty() {
        Sender::person(
            person(&entry.from),
            PrincipalKind::new("person").expect("valid"),
        )
    } else {
        Sender {
            author: principal("prn-relay"),
            kind: PrincipalKind::new("agent").expect("valid"),
            requester: person(&entry.from),
            through: entry.through.iter().map(|owner| person(owner)).collect(),
        }
    };
    Deliver {
        organization: org(entry.organization.as_deref().unwrap_or(HARBOR)),
        delivery: Delivery {
            id: DeliveryId::new(entry.id.as_str()).expect("valid"),
            home: home("home-mina"),
            agent: agent(&entry.to),
            principal: entry
                .principal
                .as_deref()
                .map_or_else(|| person(&entry.to), principal),
            conversation: conversation("design"),
            seq: entry.thread,
            thread: entry.thread,
            sender,
            update: None,
            body: "a message".to_string(),
            state: DeliveryState::Pending,
            created_at_ms: 1_000,
        },
    }
}

/// Mina's backend with the scenario's agents, each registered in Harbor,
/// which this backend hosts.
fn backend(agents: &BTreeMap<String, AgentEntry>) -> MemoryHome {
    let mut backend = MemoryHome::new(home("home-mina"));
    backend.join(org(HARBOR), person("mina"));
    for (name, entry) in agents {
        backend
            .set_agent(
                agent(name),
                HomeAgent {
                    organization: org(HARBOR),
                    manager: entry.manager.as_deref().map(agent),
                    skips_prompts: entry.skips_prompts,
                },
            )
            .set_settings(
                agent(name),
                AgentSettings {
                    mentions: entry.mentions,
                    starts_for_others: entry.starts_for_others,
                },
            )
            .set_principal(agent(name), person(name));
    }
    backend
}

fn refusal(name: &str) -> HomeRefusal {
    serde_json::from_value(serde_json::Value::String(name.to_string())).expect("a home refusal")
}

fn ids(items: &[InboxRef]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            InboxRef::Delivery(id) => id.to_string(),
            InboxRef::Input(id) => id.to_string(),
        })
        .collect()
}

fn released(items: &[Released]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            Released::Team(inbox) => inbox.delivery.to_string(),
            Released::Produced(input) => input.to_string(),
        })
        .collect()
}

/// One scenario as it plays: the backend, who each delivery came from, and
/// the turn ids handed out so far.
struct Play {
    backend: MemoryHome,
    requesters: BTreeMap<String, String>,
    turns: u64,
}

impl Play {
    fn observe(&mut self, name: &str, observed: &Observed, step: &Step, at: &str) -> Moved {
        let moved = observe(&self.backend, &agent(name), observed);
        self.backend.apply(moved.changes.clone());
        if let Some(expected) = &step.released {
            assert_eq!(&released(&moved.inbox), expected, "{at}: released");
        }
        assert_eq!(
            ids(&moved.dropped),
            step.dropped.clone().unwrap_or_default(),
            "{at}: dropped"
        );
        moved
    }

    fn run(&mut self, step: &Step, at: &str) {
        let expect = || {
            step.expect
                .as_deref()
                .unwrap_or_else(|| panic!("{at}: expects nothing"))
        };
        if let Some(entry) = &step.deliver {
            self.requesters.insert(entry.id.clone(), entry.from.clone());
            match (receive(&self.backend, &deliver(entry)), expect()) {
                (Receipt::Taken { inbox, changes }, "taken") => {
                    assert_eq!(inbox.delivery.as_str(), entry.id, "{at}");
                    let own = entry.from == "mina" && entry.through.iter().all(|by| by == "mina");
                    assert_eq!(
                        inbox.by_owner,
                        step.by_owner.unwrap_or(own),
                        "{at}: by owner"
                    );
                    self.backend.apply(changes);
                }
                (Receipt::Held { changes }, "held") => self.backend.apply(changes),
                (Receipt::Duplicate { .. }, "duplicate") => {}
                (Receipt::Refused(reason), expected) if !["taken", "held"].contains(&expected) => {
                    assert_eq!(reason, refusal(expected), "{at}");
                }
                (receipt, expected) => panic!("{at}: expected {expected}, got {receipt:?}"),
            }
        } else if let Some(entry) = &step.produced {
            // What a turn produces carries the origin of that turn.
            let origin = self.backend.turn(&agent(&entry.from)).origin().clone();
            let input = InputId::new(entry.id.as_str()).expect("valid");
            match (
                receive_produced(&self.backend, &agent(&entry.to), &input, &origin),
                expect(),
            ) {
                (Produced::Taken { changes }, "taken") | (Produced::Held { changes }, "held") => {
                    self.backend.apply(changes);
                }
                (Produced::Duplicate, "duplicate") => {}
                (Produced::Refused(reason), expected) if !["taken", "held"].contains(&expected) => {
                    assert_eq!(reason, refusal(expected), "{at}");
                }
                (receipt, expected) => panic!("{at}: expected {expected}, got {receipt:?}"),
            }
        } else if let Some(entry) = &step.started {
            let turn = entry.turn.clone().unwrap_or_else(|| {
                self.turns += 1;
                format!("auto-{}", self.turns)
            });
            let turn = TurnId::new(turn).expect("valid");
            let observed = Observed::Running {
                turn: turn.clone(),
                cause: entry.cause,
            };
            self.observe(&entry.agent, &observed, step, at);
            let running = self.backend.turn(&agent(&entry.agent));
            assert!(
                matches!(running, Turn::Running { turn: now, .. } if now == turn),
                "{at}"
            );
        } else if let Some(name) = &step.ended {
            self.observe(name, &Observed::Waiting, step, at);
            assert!(
                !matches!(self.backend.turn(&agent(name)), Turn::Running { .. }),
                "{at}"
            );
        } else if let Some(name) = &step.exited {
            let moved = self.observe(name, &Observed::Exited, step, at);
            assert!(
                moved.inbox.is_empty(),
                "{at}: nothing enters a gone agent's inbox"
            );
            assert!(
                !matches!(self.backend.turn(&agent(name)), Turn::Running { .. }),
                "{at}"
            );
        } else if let Some(name) = &step.acts {
            let acting = act(&self.backend, &agent(name), &org(HARBOR)).expect("the agent acts");
            assert_eq!(acting.agent, person(name), "{at}");
            // The home names the delivery that started the turn and nobody:
            // the scenario knows who that delivery came from.
            let for_whom = acting.for_delivery.map(|delivery| {
                self.requesters
                    .get(delivery.as_str())
                    .expect("a delivery of this play")
                    .clone()
            });
            assert_eq!(for_whom, step.on_behalf_of, "{at}");
        } else if let Some(entry) = &step.start_child {
            match (start_child(&self.backend, &agent(&entry.agent)), expect()) {
                (Ok(Origin::Direct), "direct") => {
                    self.backend
                        .apply(spawned(&agent(&entry.child), Origin::Direct));
                }
                (Ok(Origin::Team(origin)), "inherits") => {
                    let requester = step.requester.as_deref().expect("whom it inherits");
                    assert_eq!(origin.requester, person(requester), "{at}");
                    self.backend
                        .apply(spawned(&agent(&entry.child), Origin::Team(origin)));
                }
                (Err(reason), expected) => assert_eq!(reason, refusal(expected), "{at}"),
                (started, expected) => panic!("{at}: expected {expected}, got {started:?}"),
            }
        } else if let Some(entry) = &step.settings {
            let settings = AgentSettings {
                mentions: entry.mentions,
                starts_for_others: false,
            };
            self.backend.set_settings(agent(&entry.agent), settings);
        } else if let Some(entry) = &step.registered {
            self.backend
                .set_principal(agent(&entry.agent), principal(&entry.principal));
        } else if let Some(entry) = &step.holds {
            assert_eq!(
                self.backend.held(&agent(&entry.agent)).len(),
                entry.count,
                "{at}"
            );
        } else if let Some(entry) = &step.acting_for {
            let shown = acting_for(&self.backend, &agent(&entry.agent));
            let requester = shown.map(|origin| origin.requester);
            assert_eq!(requester, entry.requester.as_deref().map(person), "{at}");
        } else if let Some(name) = &step.clear {
            match (clear_origin(&self.backend, &agent(name)), expect()) {
                (Ok(moved), "cleared") => {
                    assert!(!moved.changes.is_empty(), "{at}");
                    self.backend.apply(moved.changes);
                }
                (Ok(moved), "unchanged") => assert_eq!(moved, Moved::default(), "{at}"),
                (Err(reason), expected) => assert_eq!(reason, refusal(expected), "{at}"),
                (cleared, expected) => panic!("{at}: expected {expected}, got {cleared:?}"),
            }
        } else {
            panic!("{at}: a step that does nothing");
        }
    }
}

#[test]
fn every_scenario_plays_out_as_written() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/turn-origin-v1.json");
    let body = std::fs::read_to_string(path).expect("read the scenarios");
    let vectors: Vectors = serde_json::from_str(&body).expect("the scenarios decode");
    assert!(!vectors.scenarios.is_empty());

    for scenario in &vectors.scenarios {
        let mut play = Play {
            backend: backend(&scenario.agents),
            requesters: BTreeMap::new(),
            turns: 0,
        };
        for (index, step) in scenario.steps.iter().enumerate() {
            play.run(step, &format!("{} (step {})", scenario.name, index + 1));
        }
    }
}

fn lead() -> AgentEntry {
    AgentEntry {
        manager: None,
        skips_prompts: false,
        mentions: None,
        starts_for_others: false,
    }
}

fn waiting(id: String) -> DeliverEntry {
    DeliverEntry {
        id,
        to: "lead".to_string(),
        from: "theo".to_string(),
        thread: 10,
        organization: None,
        through: Vec::new(),
        principal: None,
    }
}

fn owner_turn(backend: &mut MemoryHome) {
    let turn = TurnId::new("turn-1").expect("valid");
    let running = Observed::Running {
        turn,
        cause: TurnCause::Owner,
    };
    backend.apply(observe(&*backend, &agent("lead"), &running).changes);
}

#[test]
fn only_so_much_waits_for_one_agent() {
    let mut backend = backend(&BTreeMap::from([("lead".to_string(), lead())]));
    owner_turn(&mut backend);

    for index in 0..MAX_HELD {
        match receive(&backend, &deliver(&waiting(format!("d-{index}")))) {
            Receipt::Held { changes } => backend.apply(changes),
            other => panic!("delivery {index} waits: {other:?}"),
        }
    }
    let one_more = format!("d-{MAX_HELD}");
    assert_eq!(
        receive(&backend, &deliver(&waiting(one_more.clone()))),
        Receipt::Refused(HomeRefusal::Busy)
    );
    // The refused one was not remembered: it may come again later.
    let refused = InboxRef::Delivery(DeliveryId::new(one_more).expect("valid"));
    assert!(!backend.seen(&refused));
    // What another agent's turn produced meets the same limit.
    let team = deliver(&waiting("d-origin".to_string()));
    let origin = Origin::Team(dure_team::home::TeamOrigin {
        organization: team.organization.clone(),
        requester: person("zoe"),
        through: Vec::new(),
        by_owner: false,
        conversation: conversation("design"),
        thread: 3,
        delivery: team.delivery.id.clone(),
    });
    let input = InputId::new("i-1").expect("valid");
    assert_eq!(
        receive_produced(&backend, &agent("lead"), &input, &origin),
        Produced::Refused(HomeRefusal::Busy)
    );
    let stranger = receive_produced(&backend, &agent("nobody"), &input, &Origin::Direct);
    assert_eq!(stranger, Produced::Refused(HomeRefusal::UnknownAgent));
}

/// A backend before this rule held what the owner wrote as it holds anyone's
/// (#2973): that goes at the next look at the agent, whatever it is doing,
/// oldest first and once. A teammate's beside it waits on.
#[test]
fn what_the_owner_wrote_and_an_older_backend_held_goes_in_the_middle_of_a_turn() {
    let from = |id: &str, from: &str, thread: u64| DeliverEntry {
        from: from.to_string(),
        thread,
        ..waiting(id.to_string())
    };
    let running = |turn: &str| Observed::Running {
        turn: TurnId::new(turn).expect("valid"),
        cause: TurnCause::Unattributed,
    };
    let held_before = |backend: &mut MemoryHome| {
        for entry in [
            from("d-1", "mina", 10),
            from("d-2", "theo", 10),
            from("d-3", "mina", 11),
        ] {
            let held = Held::Team(deliver(&entry));
            backend.apply(vec![
                HomeChange::Seen(held.id()),
                HomeChange::Hold {
                    agent: agent("lead"),
                    held,
                },
            ]);
        }
    };
    let lead_alone = || backend(&BTreeMap::from([("lead".to_string(), lead())]));

    // The turn it waited for still runs.
    let mut backend = lead_alone();
    owner_turn(&mut backend);
    held_before(&mut backend);
    let before = backend.turn(&agent("lead"));
    let moved = observe(&backend, &agent("lead"), &running("turn-1"));
    assert_eq!(released(&moved.inbox), ["d-1", "d-3"]);
    assert_eq!(moved.settled.len(), 2);
    assert!(moved.dropped.is_empty());
    backend.apply(moved.changes);
    assert_eq!(backend.turn(&agent("lead")), before, "the turn goes on");
    let again = observe(&backend, &agent("lead"), &running("turn-1"));
    assert_eq!(again, Moved::default(), "each goes once");
    let ended = observe(&backend, &agent("lead"), &Observed::Waiting);
    assert_eq!(released(&ended.inbox), ["d-2"]);

    // Something else claims the agent's next turn, and none runs.
    let mut backend = lead_alone();
    backend.apply(vec![HomeChange::SetTurn {
        agent: agent("lead"),
        turn: Turn::Claimed {
            origin: Origin::Direct,
            gone: false,
        },
    }]);
    held_before(&mut backend);
    let moved = observe(&backend, &agent("lead"), &Observed::Waiting);
    assert_eq!(released(&moved.inbox), ["d-1", "d-3"]);
    backend.apply(moved.changes);
    assert_eq!(backend.held(&agent("lead")).len(), 1);

    // The turn ends, and a teammate's was first: the owner's go with it, and
    // the next turn is that teammate's.
    let mut backend = lead_alone();
    owner_turn(&mut backend);
    let first = Held::Team(deliver(&from("d-0", "theo", 10)));
    backend.apply(vec![HomeChange::Hold {
        agent: agent("lead"),
        held: first,
    }]);
    held_before(&mut backend);
    let moved = observe(&backend, &agent("lead"), &Observed::Waiting);
    assert_eq!(released(&moved.inbox), ["d-0", "d-1", "d-2", "d-3"]);
    backend.apply(moved.changes);
    let acting = acting_for(&backend, &agent("lead")).map(|origin| origin.requester);
    assert_eq!(acting, Some(person("theo")));
}

/// In the middle of a turn nothing that waits is let go unread: what may not
/// go now is looked at again when the turn ends.
#[test]
fn nothing_that_waits_is_dropped_in_the_middle_of_a_turn() {
    let mut backend = backend(&BTreeMap::from([("lead".to_string(), lead())]));
    owner_turn(&mut backend);
    let entry = DeliverEntry {
        from: "mina".to_string(),
        ..waiting("d-1".to_string())
    };
    let held = Held::Team(deliver(&entry));
    backend.apply(vec![HomeChange::Hold {
        agent: agent("lead"),
        held: held.clone(),
    }]);
    let InboxRef::Delivery(id) = held.id() else {
        panic!("a delivery");
    };
    backend.withdraw(id);
    let running = Observed::Running {
        turn: TurnId::new("turn-1").expect("valid"),
        cause: TurnCause::Owner,
    };
    assert_eq!(
        observe(&backend, &agent("lead"), &running),
        Moved::default()
    );
    let ended = observe(&backend, &agent("lead"), &Observed::Waiting);
    assert_eq!(ids(&ended.dropped), ["d-1"]);
}

#[test]
fn what_another_backend_s_host_says_makes_nobody_the_owner() {
    let agents = BTreeMap::from([
        ("lead".to_string(), lead()),
        (
            "bold".to_string(),
            AgentEntry {
                skips_prompts: true,
                ..lead()
            },
        ),
    ]);
    let mut backend = backend(&agents);
    // Harbor is hosted by another backend.
    backend.join_remote(org(HARBOR), person("mina"));
    let from_mina = |id: &str, to: &str| DeliverEntry {
        to: to.to_string(),
        from: "mina".to_string(),
        ..waiting(id.to_string())
    };

    // The host names the owner as the sender. An agent only its owner may
    // reach is not reached on that word alone.
    assert_eq!(
        receive(&backend, &deliver(&from_mina("d1", "bold"))),
        Receipt::Refused(HomeRefusal::OwnerOnly)
    );
    // An agent open to members takes it, as a member's request: it starts
    // no other agent for it.
    match receive(&backend, &deliver(&from_mina("d2", "lead"))) {
        Receipt::Taken { inbox, changes } => {
            assert!(!inbox.by_owner);
            backend.apply(changes);
        }
        other => panic!("taken as a member's: {other:?}"),
    }
    assert_eq!(
        start_child(&backend, &agent("lead")),
        Err(HomeRefusal::StartNeedsOwner)
    );
    assert_eq!(
        clear_origin(&backend, &agent("nobody")),
        Err(HomeRefusal::UnknownAgent)
    );
}
