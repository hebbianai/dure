//! This backend's records as the home of its personal workspace's agents
//! (#2651): kept as the in-memory home keeps them, written with the host's
//! in one transaction, and holding no text a delete took.

use dure_team::conversation::{DeliveryState, Visibility};
use dure_team::home::{Held, HomeChange, HomeFacts, InboxRef, Origin, TeamOrigin, Turn};
use dure_team::host::{
    Caller, Command, Deliver, Refusal, Reply, Served, Settlement, serve_command,
};
use dure_team::id::{AgentRef, ClientId, DeliveryId, InputId, PrincipalId, ResourceId, TurnId};
use dure_team::memory::MemoryHome;
use dure_team::policy::{Attested, Context};

use super::support::{Both, HARBOR, NOW, look, org};
use crate::HomeRecords;
use crate::store::TeamStore;

fn home() -> dure_team::id::HomeId {
    dure_team::id::HomeId::new("home-mina").expect("a home id")
}

fn agent(name: &str) -> AgentRef {
    AgentRef::new(name).expect("an agent ref")
}

fn local(person: &PrincipalId) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home()),
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    }
}

/// A personal workspace whose `lead` is seated in `notes`, and Mina's
/// message there that names it: one delivery on its way.
async fn named(both: &mut Both, mina: &PrincipalId) -> (ResourceId, Deliver) {
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-notes").expect("a client id"),
    };
    let Ok(Reply::Conversation { id: notes }) = both.run(&local(mina), &create).await else {
        panic!("notes is made");
    };
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal: lead }) = both.run(&local(mina), &register).await else {
        panic!("the lead is registered");
    };
    let seat = Command::SeatAgent {
        conversation: notes.clone(),
        agent: lead.clone(),
        with_managers: false,
    };
    assert_eq!(both.run(&local(mina), &seat).await, Ok(Reply::Done));
    let post = Command::Post {
        conversation: notes.clone(),
        thread: None,
        body: "look at the build".to_string(),
        mentions: vec![lead],
        attachments: Vec::new(),
        client_id: ClientId::new("c-post").expect("a client id"),
        signed: None,
    };
    assert!(both.run(&local(mina), &post).await.is_ok());
    let pending = look(&both.store, |facts| {
        facts.pending_deliveries(&home(), None, 10)
    });
    let [delivery] = <[_; 1]>::try_from(pending.await.expect("looked")).expect("one");
    let deliver = Deliver {
        organization: org(HARBOR),
        delivery,
    };
    (notes, deliver)
}

/// What the store's home records say of `agent` and `items`, and whether
/// `agent` is among the busy.
async fn recorded(
    store: &TeamStore,
    agent: AgentRef,
    items: Vec<InboxRef>,
) -> (Turn, Vec<Held>, Vec<(bool, bool)>, bool) {
    let read = move |records: &HomeRecords<'_>| {
        let marks = items
            .iter()
            .map(|item| (records.seen(item), records.dropped(item)));
        let busy = records.busy(None, 10);
        assert!(busy.len() <= 1, "{busy:?}");
        // A reader past the agent's name finds none after it.
        assert_eq!(records.busy(Some(&agent), 10), Vec::<AgentRef>::new());
        let turn = records.turn(&agent);
        (turn, records.held(&agent), marks.collect(), busy == [agent])
    };
    let served = store.serve_home(move |_, records, _| {
        let answer = Ok(read(records));
        let nothing = Served {
            answer,
            changes: Vec::new(),
            effects: Vec::new(),
        };
        (nothing, Vec::new())
    });
    served.await.expect("served").expect("read")
}

/// The same of the in-memory home: an agent is busy while its turn runs or
/// is claimed.
fn kept_alike(
    memory: &MemoryHome,
    agent: &AgentRef,
    items: &[InboxRef],
) -> (Turn, Vec<Held>, Vec<(bool, bool)>, bool) {
    let marks = items
        .iter()
        .map(|item| (memory.seen(item), memory.dropped(item)));
    let turn = memory.turn(agent);
    let busy = !matches!(turn, Turn::Idle { .. });
    (turn, memory.held(agent), marks.collect(), busy)
}

/// Every home change, stored and read back as the in-memory home keeps it:
/// also once the file is opened again.
#[tokio::test]
async fn the_home_s_records_are_kept_as_the_in_memory_home_keeps_them() {
    let (mut both, mina) = Both::personal().await;
    let (_, deliver) = named(&mut both, &mina).await;
    let lead = agent("lead");
    let delivery = InboxRef::Delivery(deliver.delivery.id.clone());
    let input = InputId::new("in-child").expect("an input id");
    let produced = InboxRef::Input(input.clone());
    let items = vec![delivery.clone(), produced.clone()];
    let theirs = Origin::Team(TeamOrigin {
        organization: org(HARBOR),
        requester: mina.clone(),
        through: Vec::new(),
        by_owner: true,
        conversation: deliver.delivery.conversation.clone(),
        thread: deliver.delivery.thread,
        delivery: deliver.delivery.id.clone(),
    });
    let running = Turn::Running {
        origin: theirs.clone(),
        turn: TurnId::new("turn-1").expect("a turn id"),
    };
    let steps = vec![
        vec![HomeChange::SetTurn {
            agent: lead.clone(),
            turn: running,
        }],
        vec![
            HomeChange::Seen(delivery.clone()),
            HomeChange::Hold {
                agent: lead.clone(),
                held: Held::Team(deliver.clone()),
            },
            HomeChange::Seen(produced.clone()),
            HomeChange::Hold {
                agent: lead.clone(),
                held: Held::Produced {
                    input,
                    origin: theirs.clone(),
                },
            },
        ],
        vec![HomeChange::Release {
            agent: lead.clone(),
            held: delivery.clone(),
        }],
        vec![
            HomeChange::Drop {
                agent: lead.clone(),
                held: produced.clone(),
            },
            HomeChange::SetTurn {
                agent: lead.clone(),
                turn: Turn::Claimed {
                    origin: Origin::Direct,
                    gone: true,
                },
            },
        ],
        vec![HomeChange::SetTurn {
            agent: lead.clone(),
            turn: Turn::Idle { last: theirs },
        }],
    ];
    let mut memory = MemoryHome::new(home());
    assert_eq!(
        recorded(&both.store, lead.clone(), items.clone()).await,
        kept_alike(&memory, &lead, &items)
    );
    for changes in steps {
        memory.apply(changes.clone());
        let stored = both.store.serve_home(move |_, _, _| {
            let done = Served {
                answer: Ok(()),
                changes: Vec::new(),
                effects: Vec::new(),
            };
            (done, changes)
        });
        stored.await.expect("stored").expect("done");
        assert_eq!(
            recorded(&both.store, lead.clone(), items.clone()).await,
            kept_alike(&memory, &lead, &items)
        );
    }
    both.reopen().await;
    assert_eq!(
        recorded(&both.store, lead.clone(), items.clone()).await,
        kept_alike(&memory, &lead, &items)
    );
}

/// The home holds a delivery and the host hears it is held in one
/// transaction: when the home's write fails, the host's settle is not kept
/// either, and the delivery is sent again.
#[tokio::test]
async fn a_hold_and_the_host_s_settle_are_kept_together_or_not_at_all() {
    let (mut both, mina) = Both::personal().await;
    let (_, deliver) = named(&mut both, &mina).await;
    let hold = |deliver: &Deliver| {
        vec![
            HomeChange::Seen(InboxRef::Delivery(deliver.delivery.id.clone())),
            HomeChange::Hold {
                agent: agent("lead"),
                held: Held::Team(deliver.clone()),
            },
        ]
    };
    let settle = Command::Settle {
        delivery: deliver.delivery.id.clone(),
        settlement: Settlement::Held,
    };
    let as_home = |at_home: Vec<HomeChange>| {
        let (caller, settle) = (local(&mina), settle.clone());
        move |host: &dure_team::host::Host<'_>,
              _: &HomeRecords<'_>,
              ids: &mut dyn dure_team::host::IdSource| {
            (serve_command(host, ids, &caller, &settle), at_home)
        }
    };
    // Held twice in one request: the second write conflicts, and nothing of
    // the request is kept.
    let twice = [hold(&deliver), hold(&deliver)].concat();
    let failed = both.store.serve_home(as_home(twice)).await;
    assert!(failed.is_err(), "{failed:?}");
    let state = look(&both.store, {
        let id = deliver.delivery.id.clone();
        move |facts| facts.delivery(&id).map(|it| it.state)
    });
    assert_eq!(state.await.expect("looked"), Some(DeliveryState::Pending));
    let item = InboxRef::Delivery(deliver.delivery.id.clone());
    let (_, held, marks, _) = recorded(&both.store, agent("lead"), vec![item.clone()]).await;
    assert_eq!((held.len(), marks), (0, vec![(false, false)]));

    // Once: both are kept.
    let kept = both.store.serve_home(as_home(hold(&deliver))).await;
    assert_eq!(kept.expect("stored"), Ok(Reply::Done));
    let state = look(&both.store, {
        let id = deliver.delivery.id.clone();
        move |facts| facts.delivery(&id).map(|it| it.state)
    });
    assert_eq!(state.await.expect("looked"), Some(DeliveryState::Held));
    let (_, held, marks, _) = recorded(&both.store, agent("lead"), vec![item]).await;
    assert_eq!(
        (held, marks),
        (vec![Held::Team(deliver)], vec![(true, false)])
    );
}

/// What the home decided goes only with an answer of the host: with a
/// refusal, the home keeps nothing, so it never holds what its host did not
/// hear of.
#[tokio::test]
async fn the_home_keeps_nothing_of_a_request_the_host_refused() {
    let (mut both, mina) = Both::personal().await;
    let (_, deliver) = named(&mut both, &mina).await;
    let item = InboxRef::Delivery(deliver.delivery.id.clone());
    let unknown = Command::Settle {
        delivery: DeliveryId::new("dlv-unknown").expect("a delivery id"),
        settlement: Settlement::Held,
    };
    let at_home = vec![
        HomeChange::Seen(item.clone()),
        HomeChange::Hold {
            agent: agent("lead"),
            held: Held::Team(deliver.clone()),
        },
    ];
    let caller = local(&mina);
    let refused = both
        .store
        .serve_home(move |host, _, ids| (serve_command(host, ids, &caller, &unknown), at_home));
    assert_eq!(
        refused.await.expect("served"),
        Err(Refusal::UnknownDelivery)
    );
    let (_, held, marks, _) = recorded(&both.store, agent("lead"), vec![item]).await;
    assert_eq!((held, marks), (Vec::new(), vec![(false, false)]));
}

/// A message deleted while its delivery is held at the home leaves no text
/// in the home's copy either; what else is held keeps its own.
#[tokio::test]
async fn a_delete_takes_the_text_of_what_is_held_too() {
    let (mut both, mina) = Both::personal().await;
    let (notes, deliver) = named(&mut both, &mina).await;
    let mut other = deliver.clone();
    other.delivery.id = DeliveryId::new("dlv-other").expect("a delivery id");
    other.delivery.seq += 1;
    other.delivery.body = "and the docs".to_string();
    let changes = vec![
        HomeChange::Seen(InboxRef::Delivery(deliver.delivery.id.clone())),
        HomeChange::Hold {
            agent: agent("lead"),
            held: Held::Team(deliver.clone()),
        },
        HomeChange::Seen(InboxRef::Delivery(other.delivery.id.clone())),
        HomeChange::Hold {
            agent: agent("lead"),
            held: Held::Team(other.clone()),
        },
    ];
    let stored = both.store.serve_home(move |_, _, _| {
        let done = Served {
            answer: Ok(()),
            changes: Vec::new(),
            effects: Vec::new(),
        };
        (done, changes)
    });
    stored.await.expect("stored").expect("done");
    let delete = Command::Delete {
        conversation: notes,
        seq: deliver.delivery.seq,
        signed: None,
    };
    assert_eq!(both.run(&local(&mina), &delete).await, Ok(Reply::Done));
    let (_, held, _, _) = recorded(&both.store, agent("lead"), Vec::new()).await;
    let [Held::Team(deleted), Held::Team(kept)] = held.as_slice() else {
        panic!("both still held: {held:?}");
    };
    assert_eq!(
        (&deleted.delivery.id, deleted.delivery.body.as_str()),
        (&deliver.delivery.id, "")
    );
    assert_eq!(kept, &other);
}
