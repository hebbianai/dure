//! The personal workspace's route (#2651): a mention reaches its agent's
//! inbox once, never in the middle of a turn, and not once its message is
//! gone. The agent is the fixture's coordinator, whose terminal Session's
//! inbox a test reads; its turns are what a stand-in reader says.

use std::sync::{Mutex, Weak};

use dure_team::conversation::DeliveryState;
use dure_team::host::Command;
use dure_team::id::{AgentRef, DeliveryId, HomeId, PrincipalId, ResourceId};
use futures_util::future::BoxFuture;

use super::child_result_delivery_tests::{manage_coordinator, parent_message};
use super::team_personal_tests::{add, client, command, notes, switch};
use super::*;
use crate::phone_hub::personal_route::{
    AgentTurns, Passed, Route, TurnReader, hand_only, mention_ids, pass,
};
use crate::team::Opened;

const AGENT: &str = "coordinator-1";

/// The agent's turns as a test sets them.
struct Turns(Mutex<AgentTurns>);

impl Turns {
    fn new(turns: AgentTurns) -> Self {
        Self(Mutex::new(turns))
    }

    fn set(&self, turns: AgentTurns) {
        *self.0.lock().unwrap() = turns;
    }
}

impl TurnReader for Turns {
    fn read<'a>(&'a self, _: &'a ServiceState, _: &'a AgentIdV1) -> BoxFuture<'a, AgentTurns> {
        let turns = self.0.lock().unwrap().clone();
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
        let post = Command::Post {
            conversation: self.notes.clone(),
            thread: None,
            body: body.to_owned(),
            mentions: vec![self.agent.clone()],
            attachments: Vec::new(),
            client_id: client(id),
            signed: None,
        };
        let posted = command(&self.state, None, &post).await.unwrap();
        let seq = posted["reply"]["seq"].as_u64().expect("posted");
        let pending = self.opened().await.pending(&self.home(), 8).await.unwrap();
        let [(delivery, agent)] = pending.as_slice() else {
            panic!("one delivery waits: {pending:?}");
        };
        assert_eq!(agent.as_str(), AGENT);
        (seq, delivery.clone())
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
