//! Whose request an agent's turn belongs to, from
//! `testdata/turn-origin-v1.json`.

mod support;

use std::collections::BTreeMap;

use dure_team::conversation::{Delivery, DeliveryState, Sender};
use dure_team::home::{
    AgentSettings, HomeAgent, HomeFacts, HomeRefusal, MAX_HELD, MentionPolicy, Origin, Receipt,
    Turn, TurnCause, act, receive, spawned, start_child, turn_ended, turn_started,
};
use dure_team::host::Deliver;
use dure_team::id::{DeliveryId, PrincipalKind};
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
    started: Option<StartedEntry>,
    ended: Option<String>,
    acts: Option<String>,
    start_child: Option<StartChildEntry>,
    settings: Option<SettingsEntry>,
    holds: Option<HoldsEntry>,
    expect: Option<String>,
    released: Option<Vec<String>>,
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartedEntry {
    agent: String,
    cause: String,
    from: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartChildEntry {
    agent: String,
    child: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoldsEntry {
    agent: String,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsEntry {
    agent: String,
    mentions: Option<MentionPolicy>,
}

fn person(name: &str) -> dure_team::id::PrincipalId {
    principal(&format!("prn-{name}"))
}

fn deliver(entry: &DeliverEntry) -> Deliver {
    Deliver {
        organization: org(entry.organization.as_deref().unwrap_or(HARBOR)),
        delivery: Delivery {
            id: DeliveryId::new(entry.id.as_str()).expect("valid"),
            home: home("home-mina"),
            agent: agent(&entry.to),
            principal: person(&entry.to),
            conversation: conversation("design"),
            seq: entry.thread,
            thread: entry.thread,
            sender: Sender {
                author: person(&entry.from),
                kind: PrincipalKind::new("person").expect("valid"),
                requester: person(&entry.from),
            },
            body: "a message".to_string(),
            state: DeliveryState::Pending,
            created_at_ms: 1_000,
        },
    }
}

/// Mina's backend with the scenario's agents, each registered in Harbor.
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

fn run(backend: &mut MemoryHome, step: &Step, at: &str) {
    if let Some(entry) = &step.deliver {
        let expect = step
            .expect
            .as_deref()
            .expect("a delivery names what it expects");
        match (receive(&*backend, &deliver(entry)), expect) {
            (Receipt::Taken { inbox, changes }, "taken") => {
                assert_eq!(inbox.delivery.as_str(), entry.id, "{at}");
                assert_eq!(inbox.by_owner, entry.from == "mina", "{at}");
                backend.apply(changes);
            }
            (Receipt::Held { changes }, "held") => backend.apply(changes),
            (Receipt::Duplicate, "duplicate") => {}
            (Receipt::Refused(reason), expected) if expected != "taken" && expected != "held" => {
                assert_eq!(reason, refusal(expected), "{at}");
            }
            (receipt, expected) => panic!("{at}: expected {expected}, got {receipt:?}"),
        }
    } else if let Some(entry) = &step.started {
        let cause = match entry.cause.as_str() {
            "owner" => TurnCause::Owner,
            "unattributed" => TurnCause::Unattributed,
            "agent" => {
                let from = agent(entry.from.as_deref().expect("the agent that produced it"));
                TurnCause::Agent(match backend.turn(&from).origin() {
                    Origin::Team(origin) => Some(origin),
                    Origin::Direct => None,
                })
            }
            other => panic!("{at}: unknown cause {other}"),
        };
        let changes = turn_started(&*backend, &agent(&entry.agent), &cause);
        backend.apply(changes);
        assert!(
            matches!(backend.turn(&agent(&entry.agent)), Turn::Running(_)),
            "{at}"
        );
    } else if let Some(name) = &step.ended {
        let ended = turn_ended(&*backend, &agent(name));
        let released: Vec<String> = ended
            .inbox
            .iter()
            .map(|item| item.delivery.to_string())
            .collect();
        assert_eq!(
            &released,
            step.released.as_ref().expect("what is released"),
            "{at}"
        );
        backend.apply(ended.changes);
        assert!(
            !matches!(backend.turn(&agent(name)), Turn::Running(_)),
            "{at}"
        );
    } else if let Some(name) = &step.acts {
        let acting = act(&*backend, &agent(name), &org(HARBOR)).expect("the agent may act");
        assert_eq!(acting.agent, person(name), "{at}");
        assert_eq!(
            acting.on_behalf_of,
            step.on_behalf_of.as_deref().map(person),
            "{at}"
        );
    } else if let Some(entry) = &step.start_child {
        let expect = step
            .expect
            .as_deref()
            .expect("a start names what it expects");
        match (start_child(&*backend, &agent(&entry.agent)), expect) {
            (Ok(None), "direct") => backend.apply(spawned(&agent(&entry.child), None)),
            (Ok(Some(origin)), "inherits") => {
                let requester = step.requester.as_deref().expect("whom it inherits");
                assert_eq!(origin.requester, person(requester), "{at}");
                backend.apply(spawned(&agent(&entry.child), Some(origin)));
            }
            (Err(reason), expected) => assert_eq!(reason, refusal(expected), "{at}"),
            (started, expected) => panic!("{at}: expected {expected}, got {started:?}"),
        }
    } else if let Some(entry) = &step.settings {
        let settings = AgentSettings {
            mentions: entry.mentions,
            starts_for_others: false,
        };
        backend.set_settings(agent(&entry.agent), settings);
    } else if let Some(entry) = &step.holds {
        assert_eq!(
            backend.held(&agent(&entry.agent)).len(),
            entry.count,
            "{at}"
        );
    } else {
        panic!("{at}: a step that does nothing");
    }
}

#[test]
fn every_scenario_plays_out_as_written() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/turn-origin-v1.json");
    let body = std::fs::read_to_string(path).expect("read the scenarios");
    let vectors: Vectors = serde_json::from_str(&body).expect("the scenarios decode");
    assert!(!vectors.scenarios.is_empty());

    for scenario in &vectors.scenarios {
        let mut backend = backend(&scenario.agents);
        for (index, step) in scenario.steps.iter().enumerate() {
            run(
                &mut backend,
                step,
                &format!("{} (step {})", scenario.name, index + 1),
            );
        }
    }
}

#[test]
fn only_so_many_deliveries_wait_for_one_agent() {
    let mut backend = backend(&BTreeMap::from([("lead".to_string(), lead())]));
    backend.apply(turn_started(&backend, &agent("lead"), &TurnCause::Owner));
    let waiting = |index: usize| DeliverEntry {
        id: format!("d-{index}"),
        to: "lead".to_string(),
        from: "theo".to_string(),
        thread: 10,
        organization: None,
    };

    for index in 0..MAX_HELD {
        match receive(&backend, &deliver(&waiting(index))) {
            Receipt::Held { changes } => backend.apply(changes),
            other => panic!("delivery {index} waits: {other:?}"),
        }
    }
    assert_eq!(
        receive(&backend, &deliver(&waiting(MAX_HELD))),
        Receipt::Refused(HomeRefusal::Busy)
    );
    // The refused one was not remembered: it may come again later.
    assert!(!backend.seen(&DeliveryId::new(format!("d-{MAX_HELD}")).expect("valid")));
}

#[test]
fn a_turn_that_is_not_running_neither_starts_twice_nor_ends() {
    let mut backend = backend(&BTreeMap::from([("lead".to_string(), lead())]));
    assert_eq!(turn_ended(&backend, &agent("lead")).changes, Vec::new());

    backend.apply(turn_started(&backend, &agent("lead"), &TurnCause::Owner));
    // A second start while the turn runs changes nothing.
    assert_eq!(
        turn_started(&backend, &agent("lead"), &TurnCause::Unattributed),
        Vec::new()
    );
    assert_eq!(backend.turn(&agent("lead")), Turn::Running(Origin::Direct));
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
        id: id.to_string(),
        to: to.to_string(),
        from: "mina".to_string(),
        thread: 10,
        organization: None,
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
    backend.apply(turn_started(
        &backend,
        &agent("lead"),
        &TurnCause::Unattributed,
    ));
    assert_eq!(
        start_child(&backend, &agent("lead")),
        Err(HomeRefusal::StartNeedsOwner)
    );
}

fn lead() -> AgentEntry {
    AgentEntry {
        manager: None,
        skips_prompts: false,
        mentions: None,
        starts_for_others: false,
    }
}
