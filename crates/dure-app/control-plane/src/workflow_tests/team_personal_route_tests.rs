//! The personal workspace's route (#2651): a mention reaches its agent's
//! inbox once, never in the middle of a turn, and not once its message is
//! gone, nor waits behind agents that can't move. The agent is the
//! fixture's coordinator, whose terminal Session's inbox a test reads; its
//! turns, and every other agent's, are what a stand-in reader says.

use std::sync::{Mutex, Weak};

use dure_team::conversation::DeliveryState;
use dure_team::home::{HomeChange, Origin, Turn};
use dure_team::host::{Command, Settlement};
use dure_team::id::{AgentRef, DeliveryId, HomeId, PrincipalId, ResourceId};
use futures_util::future::BoxFuture;

use super::child_result_delivery_tests::{chat_coordinator, manage_coordinator, parent_message};
use super::team_personal_tests::{add, client, command, notes, switch};
use super::*;
use crate::phone_hub::personal_route::{
    AgentTurns, Passed, Route, Runtimes, TurnReader, hand_only, mention_ids, pass,
};
use crate::team::{Opened, Planned};

const AGENT: &str = "coordinator-1";

/// The agents' turns as a test sets them: the coordinator's, and every
/// other agent's.
struct Turns {
    agent: Mutex<AgentTurns>,
    others: Mutex<AgentTurns>,
}

impl Turns {
    fn new(turns: AgentTurns) -> Self {
        Self {
            agent: Mutex::new(turns),
            others: Mutex::new(AgentTurns::Ended),
        }
    }

    fn set(&self, turns: AgentTurns) {
        *self.agent.lock().unwrap() = turns;
    }

    fn set_others(&self, turns: AgentTurns) {
        *self.others.lock().unwrap() = turns;
    }
}

impl TurnReader for Turns {
    fn read<'a>(&'a self, _: &'a ServiceState, agent: &'a AgentIdV1) -> BoxFuture<'a, AgentTurns> {
        let turns = if agent.as_str() == AGENT {
            &self.agent
        } else {
            &self.others
        };
        let turns = turns.lock().unwrap().clone();
        Box::pin(async move { turns })
    }
}

fn counted(finished: u64, working: bool) -> AgentTurns {
    AgentTurns::Counted {
        epoch: "epoch-1".to_owned(),
        finished,
        working,
    }
}

/// The backend, hosting with the workspace on, and the coordinator seated
/// in `notes`: the Run context its inbox is read in, the wakes it got, the
/// channel and its principal there.
struct Mentioned {
    _root: TempDir,
    state: ServiceState,
    context: Value,
    wakes: FakePromptDeliverer,
    notes: ResourceId,
    agent: PrincipalId,
}

impl Mentioned {
    async fn start() -> Self {
        let (root, state, _launcher, wakes) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed; 4],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        manage_coordinator(&state).await;
        state.phone_hub.host(Weak::new()).await.unwrap();
        switch(&state, true).await;
        let notes = notes(&state).await;
        let agent = add(&state, AGENT, &notes).await;
        Self {
            _root: root,
            state,
            context,
            wakes,
            notes,
            agent,
        }
    }

    async fn opened(&self) -> Opened {
        crate::phone_hub::personal_ops::opened_at_home(&self.state).await
    }

    fn home(&self) -> HomeId {
        HomeId::new(self.state.scope_id.as_str()).unwrap()
    }

    /// The person mentions the agent: the message's place, and the
    /// delivery that carries it.
    async fn mention(&self, body: &str, id: &str) -> (u64, DeliveryId) {
        let seq = self.post(body, id, vec![self.agent.clone()]).await;
        let pending = self.waiting().await;
        let [(delivery, agent)] = pending.as_slice() else {
            panic!("one delivery waits: {pending:?}");
        };
        assert_eq!(agent.as_str(), AGENT);
        (seq, delivery.clone())
    }

    /// The person posts in `notes`, mentioning `mentions`: the message's
    /// place.
    async fn post(&self, body: &str, id: &str, mentions: Vec<PrincipalId>) -> u64 {
        let post = Command::Post {
            conversation: self.notes.clone(),
            thread: None,
            body: body.to_owned(),
            mentions,
            attachments: Vec::new(),
            client_id: client(id),
            signed: None,
        };
        let posted = command(&self.state, None, &post).await.unwrap();
        posted["reply"]["seq"].as_u64().expect("posted")
    }

    /// The deliveries that wait, each with its agent.
    async fn waiting(&self) -> Vec<(DeliveryId, AgentRef)> {
        let opened = self.opened().await;
        opened.pending(&self.home(), None, 200).await.unwrap()
    }

    /// The agents whose turn runs or is claimed, by the home's records.
    async fn busy(&self) -> Vec<String> {
        let busy = self.opened().await.busy(None, 200).await.unwrap();
        busy.iter().map(|agent| agent.as_str().to_owned()).collect()
    }

    /// Another agent of this backend, seated in `notes`: its principal.
    async fn seat(&self, name: &str) -> PrincipalId {
        let record = AgentRecordV1 {
            agent_id: AgentIdV1::new(name).unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: name.to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        self.state.store.upsert_agent(&record).await.unwrap();
        add(&self.state, name, &self.notes).await
    }

    /// Writes `changes` into the home's records, as the route keeps them.
    async fn keep(&self, changes: Vec<HomeChange>, settled: Vec<(DeliveryId, Settlement)>) {
        let opened = self.opened().await;
        let planned = Planned::of(changes, settled);
        opened.keep(&self.home(), planned).await.unwrap();
    }

    async fn pass(&self, route: &mut Route, turns: &Turns) -> Passed {
        pass(&self.state, &self.opened().await, route, turns)
            .await
            .unwrap()
    }

    /// The backend stops hosting and starts again: the home's records are
    /// on disk, and nothing the route kept in memory is left.
    async fn restart(&self) -> Route {
        self.state.phone_hub.shutdown().await;
        self.state.phone_hub.host(Weak::new()).await.unwrap();
        Route::default()
    }

    async fn state_of(&self, delivery: &DeliveryId) -> Option<DeliveryState> {
        self.opened().await.delivery_state(delivery).await
    }

    async fn message_of(&self, delivery: &DeliveryId) -> Value {
        let organization = self.opened().await.organization;
        let ids = mention_ids(&organization, delivery);
        parent_message(&self.state, &self.context, &ids.interaction_id).await
    }
}

/// A mention of an agent whose turn runs waits at the home, on disk before
/// the host hears it is held. The backend stops and starts, the turn ends,
/// and the agent gets it once, with its origin, and is woken once.
#[tokio::test]
async fn a_mention_held_through_a_restart_reaches_its_agent_once_its_turn_ends() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let mut route = Route::default();
    let (seq, delivery) = mentioned.mention("@coordinator can you look?", "c-1").await;

    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Held)
    );
    assert!(mentioned.wakes.requests().is_empty());

    let mut route = mentioned.restart().await;
    // Still running: nothing goes.
    mentioned.pass(&mut route, &turns).await;
    assert!(mentioned.wakes.requests().is_empty());
    turns.set(counted(4, false));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    let message = mentioned.message_of(&delivery).await;
    assert_eq!(message["kind"], "message", "{message}");
    assert_eq!(
        message["common"]["title"],
        "The user wrote to you in #notes"
    );
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains(&format!("(message {seq})")), "{body}");
    assert!(
        body.contains(&format!(
            "`dure channel read {} {seq}`",
            mentioned.notes.as_str()
        )),
        "{body}"
    );
    assert!(
        body.contains(&format!(
            "`dure channel post {} --reply-to {seq} -- <text>`",
            mentioned.notes.as_str()
        )),
        "{body}"
    );
    assert!(body.ends_with("> @coordinator can you look?\n"), "{body}");
    let sender = &message["common"]["sender"];
    assert_eq!(sender["label"], "a channel mention", "{sender}");
    assert_eq!(sender["origin"]["kind"], "channel", "{sender}");
    assert_eq!(sender["origin"]["delivery"], delivery.as_str(), "{sender}");
    assert_eq!(sender["origin"]["seq"], seq, "{sender}");
    assert_eq!(sender["origin"]["byOwner"], true, "{sender}");
    let wakes = mentioned.wakes.requests();
    assert_eq!(wakes.len(), 1);
    // What the app reads for that wake: the mention, by its origin.
    let wake =
        dure_provider_profile::transcript::inbox_wake::InboxWake::read(&wakes[0].handoff).unwrap();
    let receipt = invoke_orchestration(
        &mentioned.state,
        "mention-wake-receipt",
        "interaction.wake.inspect",
        json!({ "schemaVersion": 1, "reference": wake.reference }),
    )
    .await["receipt"]
        .clone();
    let shown = &receipt["messages"][0];
    assert_eq!(shown["origin"], sender["origin"], "{receipt}");
    // The channel's text is the person's own, not framed by a link.
    assert_eq!(shown.get("framed"), None, "{receipt}");

    // Read again, here and after another restart: nothing more goes.
    mentioned.pass(&mut route, &turns).await;
    let mut route = mentioned.restart().await;
    mentioned.pass(&mut route, &turns).await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

/// A message deleted while its mention waits is not given to the agent:
/// the home lets go of its copy, and the delivery ends as dropped.
#[tokio::test]
async fn a_mention_whose_message_goes_while_it_waits_is_dropped() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let mut route = Route::default();
    let (seq, delivery) = mentioned.mention("@coordinator never mind", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Held)
    );

    let delete = Command::Delete {
        conversation: mentioned.notes.clone(),
        seq,
        signed: None,
    };
    let deleted = command(&mentioned.state, None, &delete).await.unwrap();
    assert!(deleted.get("reply").is_some(), "{deleted}");
    turns.set(counted(4, false));
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Dropped)
    );
    assert!(mentioned.wakes.requests().is_empty());
}

/// A mention of an agent between turns goes at once. Its turn runs and
/// ends; a second mention after that goes too, each once.
#[tokio::test]
async fn a_mention_of_an_agent_between_turns_goes_at_once() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    let mut route = Route::default();
    let (_, first) = mentioned.mention("@coordinator one", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&first).await, Some(DeliveryState::Taken));
    assert_eq!(mentioned.wakes.requests().len(), 1);

    // It reads it in a turn that runs and ends.
    turns.set(counted(3, true));
    mentioned.pass(&mut route, &turns).await;
    turns.set(counted(4, false));
    mentioned.pass(&mut route, &turns).await;
    let (_, second) = mentioned.mention("@coordinator two", "c-2").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&second).await,
        Some(DeliveryState::Taken)
    );
    // The first wake is not read: the second Message waits behind it in
    // the inbox, and no second wake is typed over it.
    assert_eq!(mentioned.wakes.requests().len(), 1);
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.wakes.requests().len(), 1);
    assert_eq!(
        mentioned.message_of(&second).await["common"]["sender"]["origin"]["delivery"],
        second.as_str()
    );
}

/// Something in the agent's inbox claims its next turn, and a mention of
/// another thread waits behind it. The agent finishes a turn nobody saw
/// run: it read what claimed it, and the mention that waited goes.
#[tokio::test]
async fn a_turn_nobody_saw_run_ends_the_claim_and_lets_the_next_mention_go() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    let mut route = Route::default();
    let (_, first) = mentioned.mention("@coordinator one", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&first).await, Some(DeliveryState::Taken));
    let (_, second) = mentioned.mention("@coordinator two", "c-2").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&second).await, Some(DeliveryState::Held));

    turns.set(counted(4, false));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&second).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(
        mentioned.message_of(&second).await["common"]["sender"]["origin"]["delivery"],
        second.as_str()
    );
}

/// The backend hands a mention on and stops before it keeps anything. The
/// next backend decides the same again and hands on the same Message,
/// which the inbox already holds: the agent has it once and is woken once.
#[tokio::test]
async fn a_mention_handed_on_before_a_stop_is_had_once() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    let (_, delivery) = mentioned.mention("@coordinator look", "c-1").await;
    let opened = mentioned.opened().await;
    let present = [AgentRef::new(AGENT).unwrap()].into_iter().collect();
    let planned = opened
        .plan_delivery(&mentioned.home(), delivery.clone(), present)
        .await
        .unwrap();
    assert_eq!(planned.inbox.len(), 1);
    hand_only(&mentioned.state, &opened, &planned).await;
    assert_eq!(mentioned.wakes.requests().len(), 1);
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );

    let mut route = mentioned.restart().await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.message_of(&delivery).await["kind"], "message");
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

/// A mention of an agent that was stopped is refused, as one held when it
/// stopped is dropped: it never waits for an agent that can't read it.
#[tokio::test]
async fn a_mention_of_a_stopped_agent_is_refused() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(AgentTurns::Ended);
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator anyone?", "c-1").await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Refused)
    );
    assert_eq!(passed, Passed::default());
    assert!(mentioned.wakes.requests().is_empty());
}

/// While an agent's turns can't be told, nothing is decided for it: its
/// mention waits, and goes once they can.
#[tokio::test]
async fn a_mention_waits_while_its_agents_turns_cant_be_told() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(AgentTurns::Unknown);
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator later", "c-1").await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.waiting && !passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );
    turns.set(counted(3, false));
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

/// What `agent`'s inbox had claims its next turn, and its process is gone.
fn gone_claim(agent: &str) -> HomeChange {
    HomeChange::SetTurn {
        agent: AgentRef::new(agent).unwrap(),
        turn: Turn::Claimed {
            origin: Origin::Direct,
            gone: true,
        },
    }
}

/// 65 stopped agents whose names come first still claim a turn. The
/// coordinator's turn, with a mention held behind it, ends while the backend
/// is down: a pass reads the stopped ones of the first page, the next goes
/// on past them, and the coordinator gets its mention, once.
#[tokio::test]
async fn a_mention_goes_at_its_turns_end_behind_65_stopped_agents() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator after this", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Held)
    );
    let stopped: Vec<String> = (0..65).map(|at| format!("agent-stopped-{at:03}")).collect();
    let claims = stopped.iter().map(|agent| gone_claim(agent)).collect();
    mentioned.keep(claims, Vec::new()).await;
    assert_eq!(mentioned.busy().await.len(), 66);

    let mut route = mentioned.restart().await;
    turns.set(counted(4, false));
    let passed = mentioned.pass(&mut route, &turns).await;
    // The first page is all stopped agents: there is more past it.
    assert_eq!(
        passed,
        Passed {
            moved: false,
            waiting: true
        }
    );
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Held)
    );
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    for _ in 0..3 {
        mentioned.pass(&mut route, &turns).await;
    }
    assert_eq!(mentioned.wakes.requests().len(), 1);
    // A stopped agent keeps its claim: what its inbox has is read when it
    // runs again. The coordinator's next turn is the mention's.
    let mut busy = stopped;
    busy.push(AGENT.to_owned());
    assert_eq!(mentioned.busy().await, busy);
}

/// An agent whose turn runs is read at every pass, wherever the pages of
/// busy agents are: its turn's end lets its mention go at the next pass,
/// also with 65 stopped agents whose names come first.
#[tokio::test]
async fn an_agent_whose_turn_runs_is_read_at_every_pass() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator after this", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    let stopped = (0..65).map(|at| gone_claim(&format!("agent-stopped-{at:03}")));
    mentioned.keep(stopped.collect(), Vec::new()).await;

    turns.set(counted(4, false));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

/// A removed agent reads nothing again: what claimed its next turn is let
/// go, which a stopped agent keeps.
#[tokio::test]
async fn a_removed_agent_lets_go_of_what_claimed_its_turn() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    let mut route = Route::default();
    mentioned
        .keep(vec![gone_claim("agent-old")], Vec::new())
        .await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(passed, Passed::default());
    assert_eq!(mentioned.busy().await, ["agent-old"]);

    turns.set_others(AgentTurns::Removed);
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        passed,
        Passed {
            moved: true,
            waiting: false
        }
    );
    assert_eq!(mentioned.busy().await, Vec::<String>::new());
}

/// The backend's own reader tells a removed agent, whose record stays until
/// its removal is finished, from a stopped one, which may run again. One it
/// keeps no record of is removed too.
#[tokio::test]
async fn the_backends_reader_tells_a_removed_agent_from_a_stopped_one() {
    let (_root, state, _launcher, _wakes) = fixture(Vec::new()).await;
    let (chat, _) = chat_coordinator(&state).await;
    let agent = chat.binding.agent_id.clone();
    let running = Runtimes.read(&state, &agent).await;
    assert!(
        !matches!(running, AgentTurns::Ended | AgentTurns::Removed),
        "{running:?}"
    );
    let close = chat.stop(&state).await;
    assert_eq!(Runtimes.read(&state, &agent).await, AgentTurns::Ended);

    let intent = state
        .store
        .agent_runtime_close(&close)
        .await
        .unwrap()
        .unwrap()
        .intent;
    let plan = dure_app::AgentRuntimeRemovalPlanV1 {
        checkout: None,
        managed_roots: Vec::new(),
    };
    state
        .store
        .admit_agent_runtime_removal(&intent, &plan)
        .await
        .unwrap();
    assert!(state.store.agent(&agent).await.unwrap().is_some());
    assert_eq!(Runtimes.read(&state, &agent).await, AgentTurns::Removed);
    let never = AgentIdV1::new("agent-never-here").unwrap();
    assert_eq!(Runtimes.read(&state, &never).await, AgentTurns::Removed);
}

/// Two agents whose turns can't be told have the oldest 64 waiting
/// deliveries, 32 each. A pass decides none of them, and the next goes on
/// past them to the coordinator's mention. A pass that went on past a
/// page has not seen what waits before it, so only one from the start lets
/// the route rest.
#[tokio::test]
async fn mentions_that_cant_move_hold_up_no_other_agent() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    turns.set_others(AgentTurns::Unknown);
    let mut route = Route::default();
    let slow = [
        mentioned.seat("agent-slow-a").await,
        mentioned.seat("agent-slow-b").await,
    ];
    for at in 0..32 {
        let body = format!("@slow-a @slow-b {at}");
        mentioned
            .post(&body, &format!("s-{at}"), slow.to_vec())
            .await;
    }
    mentioned
        .post("@coordinator here", "c-1", vec![mentioned.agent.clone()])
        .await;
    let waiting = mentioned.waiting().await;
    assert_eq!(waiting.len(), 65);
    let (delivery, agent) = waiting.last().unwrap().clone();
    assert_eq!(agent.as_str(), AGENT);

    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        passed,
        Passed {
            moved: false,
            waiting: true
        }
    );
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);
    // The others still wait for their agents' turns to be told.
    assert_eq!(mentioned.waiting().await.len(), 64);

    // The coordinator's turn ends. The pass from the start reads the 64
    // again, and the next goes on past them to nothing. It has not seen
    // what waits before it, so the route doesn't rest.
    turns.set(counted(4, false));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.waiting);
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        passed,
        Passed {
            moved: false,
            waiting: true
        }
    );

    // Once the two agents can be told, their mentions go with no new
    // delivery to wake the route. They stopped: the mentions are refused.
    turns.set_others(AgentTurns::Ended);
    let (slow_delivery, _) = waiting.first().unwrap().clone();
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        passed,
        Passed {
            moved: false,
            waiting: true
        }
    );
    assert_eq!(mentioned.waiting().await.len(), 0);
    assert_eq!(
        mentioned.state_of(&slow_delivery).await,
        Some(DeliveryState::Refused)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);

    // That pass read a full page: the next goes on past it, and still
    // doesn't rest. With nothing left, a pass from the start lets the
    // route rest.
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        passed,
        Passed {
            moved: false,
            waiting: true
        }
    );
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        passed,
        Passed {
            moved: false,
            waiting: false
        }
    );
}

/// What was let go at home is so even when the host refuses to hear of a
/// delivery: a turn that ended is recorded as ended, whatever the host
/// says.
#[tokio::test]
async fn keeping_writes_the_homes_part_when_the_host_refuses_a_settle() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator one", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.busy().await, [AGENT]);

    let ended = HomeChange::SetTurn {
        agent: AgentRef::new(AGENT).unwrap(),
        turn: Turn::Idle {
            last: Origin::Direct,
        },
    };
    // The host knows no such delivery, and refuses to settle it.
    let unknown = DeliveryId::new("dlv-00000000000000000000000000000000").unwrap();
    mentioned
        .keep(vec![ended], vec![(unknown, Settlement::Dropped)])
        .await;
    assert_eq!(mentioned.busy().await, Vec::<String>::new());
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
}

/// What the person writes in a direct conversation is answered there with
/// a plain message, `dure notify`, never in a thread: the app and the phone
/// read a direct conversation as one line of messages (#2651).
#[tokio::test]
async fn a_word_in_a_direct_conversation_is_answered_with_dure_notify() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(4, false));
    let mut route = Route::default();
    let open = Command::OpenDm {
        with: mentioned.agent.clone(),
        via: None,
    };
    let opened = command(&mentioned.state, None, &open).await.unwrap();
    let direct: ResourceId = serde_json::from_value(opened["reply"]["id"].clone()).unwrap();
    let post = Command::Post {
        conversation: direct,
        thread: None,
        body: "Which one?".to_owned(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: client("c-direct"),
        signed: None,
    };
    command(&mentioned.state, None, &post).await.unwrap();
    let pending = mentioned.waiting().await;
    let [(delivery, _)] = pending.as_slice() else {
        panic!("one delivery waits: {pending:?}");
    };
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    let message = mentioned.message_of(delivery).await;
    assert_eq!(
        message["common"]["title"],
        "The user wrote to you in a direct conversation"
    );
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains("`dure notify -- <text>`"), "{body}");
    assert!(!body.contains("--reply-to"), "{body}");
}

/// A file the person sends their agent reaches it as a path on this
/// computer, with its bytes there, under the name it was sent by. Given
/// again, it is put there once.
#[tokio::test]
async fn a_file_the_person_sends_reaches_its_agent_as_a_path() {
    use super::team_personal_files_tests::{PLAN, upload};

    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(4, false));
    let mut route = Route::default();
    let open = Command::OpenDm {
        with: mentioned.agent.clone(),
        via: None,
    };
    let opened = command(&mentioned.state, None, &open).await.unwrap();
    let direct: ResourceId = serde_json::from_value(opened["reply"]["id"].clone()).unwrap();
    let file = upload(&mentioned.state, None, Some(&direct), "plan.png", PLAN).await;
    let post = Command::Post {
        conversation: direct.clone(),
        thread: None,
        body: "The plan".to_owned(),
        mentions: Vec::new(),
        attachments: vec![file.clone()],
        client_id: client("c-direct"),
        signed: None,
    };
    let posted = command(&mentioned.state, None, &post).await.unwrap();
    let seq = posted["reply"]["seq"].as_u64().expect("posted");
    let pending = mentioned.waiting().await;
    let [(delivery, _)] = pending.as_slice() else {
        panic!("one delivery waits: {pending:?}");
    };
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");

    let message = mentioned.message_of(delivery).await;
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    let received = mentioned.opened().await.received;
    let path = received.join(file.as_str()).join("plan.png");
    assert!(
        body.ends_with(&format!(
            "> The plan\n\nFiles sent with it, on this computer:\n\n- {}\n",
            path.display()
        )),
        "{body}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), PLAN);
    // Given again, it is where it was put.
    let opened = mentioned.opened().await;
    let files = opened.files_of(direct.clone(), seq).await.unwrap();
    assert_eq!(opened.receive(&files[0]).await.unwrap(), path);
    opened.sweep_files().await.unwrap();
    assert!(path.exists(), "kept while its message is");

    // Its message deleted, the file goes, and so does the agent's copy.
    let delete = Command::Delete {
        conversation: direct,
        seq,
        signed: None,
    };
    command(&mentioned.state, None, &delete).await.unwrap();
    opened.sweep_files().await.unwrap();
    assert!(!path.exists(), "{}", path.display());
    assert!(received.exists(), "only the copy goes");
}

/// A file that can't be put where its agent opens it holds back neither
/// its words nor the mentions after them: the agent is told it is not here.
#[tokio::test]
async fn a_file_that_cant_be_put_here_holds_back_no_words() {
    use super::team_personal_files_tests::{PLAN, upload};

    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(4, false));
    let mut route = Route::default();
    let file = upload(
        &mentioned.state,
        None,
        Some(&mentioned.notes),
        "plan.png",
        PLAN,
    )
    .await;
    let post = Command::Post {
        conversation: mentioned.notes.clone(),
        thread: None,
        body: "@coordinator the plan".to_owned(),
        mentions: vec![mentioned.agent.clone()],
        attachments: vec![file.clone()],
        client_id: client("c-plan"),
        signed: None,
    };
    command(&mentioned.state, None, &post).await.unwrap();
    let pending = mentioned.waiting().await;
    let [(delivery, _)] = pending.as_slice() else {
        panic!("one delivery waits: {pending:?}");
    };
    // Its bytes are gone from the disk.
    let received = mentioned.opened().await.received;
    std::fs::remove_file(received.with_file_name("files").join(file.as_str())).unwrap();

    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    let message = mentioned.message_of(delivery).await;
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.ends_with("- plan.png: it could not be put on this computer\n"),
        "{body}"
    );
}
