//! The personal workspace's route (#2651): a mention reaches its agent's
//! inbox once, the person's own whatever the agent is doing (#2973) and
//! anyone else's never in the middle of a turn, not once its message is
//! gone, nor waits behind agents that can't move. The agent is the
//! fixture's coordinator, whose terminal Session's inbox a test reads; its
//! turns, and every other agent's, are what a stand-in reader says.

use std::sync::{Mutex, Weak};

use dure_team::ask::{Answers, AskAnswer, AskField, AskResponse, FieldValue, Question};
use dure_team::conversation::{DeliveryState, Sender};
use dure_team::home::{Held, HomeChange, Origin, TeamOrigin, Turn};
use dure_team::host::{Command, Deliver, Settlement};
use dure_team::id::{AgentRef, DeliveryId, HomeId, PrincipalId, PrincipalKind, ResourceId, TurnId};
use futures_util::future::BoxFuture;

use super::child_result_delivery_tests::{chat_coordinator, manage_coordinator, parent_message};
use super::team_personal_tests::{add, client, command, notes, switch};
use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use crate::phone_hub::personal_route::{
    AgentTurns, Passed, Route, Runtimes, TurnReader, hand_only, mention_ids, pass,
};
use crate::team::{Opened, Planned, Reading};

const AGENT: &str = "coordinator-1";

#[path = "team_personal_reply_tests.rs"]
mod replies;

/// The agents' turns as a test sets them: the coordinator's, and every
/// other agent's.
pub(super) struct Turns {
    agent: Mutex<AgentTurns>,
    others: Mutex<AgentTurns>,
}

impl Turns {
    pub(super) fn new(turns: AgentTurns) -> Self {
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

pub(super) fn counted(finished: u64, working: bool) -> AgentTurns {
    AgentTurns::Counted {
        epoch: "epoch-1".to_owned(),
        finished,
        working,
        background_work: false,
    }
}

/// The backend, hosting with the workspace on, and the coordinator seated
/// in `notes`: the Run context its inbox is read in, the wakes it got, the
/// channel and its principal there.
pub(super) struct Mentioned {
    pub(super) _root: TempDir,
    pub(super) state: ServiceState,
    pub(super) context: Value,
    wakes: FakePromptDeliverer,
    pub(super) notes: ResourceId,
    agent: PrincipalId,
}

impl Mentioned {
    pub(super) async fn start() -> Self {
        Self::with_wakes(vec![DeliveryOutcome::Succeed; 4]).await
    }

    async fn with_wakes(outcomes: Vec<DeliveryOutcome>) -> Self {
        let (root, state, _launcher, wakes) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], outcomes).await;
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
    pub(super) async fn mention(&self, body: &str, id: &str) -> (u64, DeliveryId) {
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
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        };
        let posted = command(&self.state, None, &post).await.unwrap();
        posted["reply"]["seq"].as_u64().expect("posted")
    }

    /// The deliveries that wait, each with its agent.
    async fn waiting(&self) -> Vec<(DeliveryId, AgentRef)> {
        let opened = self.opened().await;
        opened
            .pending(&self.home(), None, 200, Default::default())
            .await
            .unwrap()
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

    /// Holds the person's mention `delivery` at the home, as a backend
    /// before #2973 held it, or as a `teammate`'s is held.
    async fn hold(&self, delivery: &DeliveryId, teammate: bool) {
        let opened = self.opened().await;
        let mut found = opened.delivery(delivery).await.expect("made");
        if teammate {
            let person = PrincipalKind::new("person").unwrap();
            found.sender = Sender::person(PrincipalId::new("prn-theo").unwrap(), person);
        }
        let held = Held::Team(Deliver {
            organization: opened.organization.clone(),
            delivery: found,
        });
        let agent = AgentRef::new(AGENT).unwrap();
        let changes = vec![
            HomeChange::Seen(held.id()),
            HomeChange::Hold { agent, held },
        ];
        let settled = vec![(delivery.clone(), Settlement::Held)];
        self.keep(changes, settled).await;
        assert_eq!(self.state_of(delivery).await, Some(DeliveryState::Held));
    }

    /// The agent's turn runs, by the home's records too, and a mention is
    /// held behind it ([`Self::hold`]): its place and its delivery.
    async fn behind_a_turn(&self, teammate: bool, body: &str) -> (u64, DeliveryId) {
        self.keep(vec![gone_claim(AGENT)], Vec::new()).await;
        let running = Turns::new(counted(3, true));
        self.pass(&mut Route::default(), &running).await;
        let (seq, delivery) = self.mention(body, "c-1").await;
        self.hold(&delivery, teammate).await;
        (seq, delivery)
    }

    pub(super) async fn pass(&self, route: &mut Route, turns: &Turns) -> Passed {
        pass(&self.state, &self.opened().await, route, turns)
            .await
            .unwrap()
    }

    /// The backend stops hosting and starts again: the home's records are
    /// on disk, and nothing the route kept in memory is left.
    pub(super) async fn restart(&self) -> Route {
        self.state.phone_hub.shutdown().await;
        self.state.phone_hub.host(Weak::new()).await.unwrap();
        Route::default()
    }

    async fn state_of(&self, delivery: &DeliveryId) -> Option<DeliveryState> {
        let found = self.opened().await.delivery(delivery).await;
        found.map(|found| found.state)
    }

    pub(super) async fn message_of(&self, delivery: &DeliveryId) -> Value {
        let organization = self.opened().await.organization;
        let ids = mention_ids(&organization, delivery);
        parent_message(&self.state, &self.context, &ids.interaction_id).await
    }
}

/// An agent whose background work never ends reads as one whose turn never
/// does. What the person writes is in its inbox within one pass, and it is
/// woken, whichever conversation or thread they write in and whoever's
/// request the turn is (#2973).
#[tokio::test]
async fn what_the_person_writes_reaches_an_agent_whose_turn_never_ends() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(0, true));
    let mut route = Route::default();
    let (_, first) = mentioned.mention("@coordinator one", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&first).await, Some(DeliveryState::Taken));
    assert_eq!(mentioned.message_of(&first).await["kind"], "message");
    assert_eq!(mentioned.wakes.requests().len(), 1);

    // The turn is recorded as running now, and another thread's word goes.
    assert_eq!(mentioned.busy().await, [AGENT]);
    let (_, second) = mentioned.mention("@coordinator two", "c-2").await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&second).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.message_of(&second).await["kind"], "message");

    // So it does in a turn a teammate's request started.
    let origin = Origin::Team(TeamOrigin {
        organization: mentioned.opened().await.organization,
        requester: PrincipalId::new("prn-theo").unwrap(),
        through: Vec::new(),
        by_owner: false,
        conversation: mentioned.notes.clone(),
        thread: 1,
        delivery: first.clone(),
    });
    let agent = AgentRef::new(AGENT).unwrap();
    let turn = Turn::Claimed {
        origin,
        gone: false,
    };
    mentioned
        .keep(vec![HomeChange::SetTurn { agent, turn }], Vec::new())
        .await;
    let (_, third) = mentioned.mention("@coordinator three", "c-3").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&third).await, Some(DeliveryState::Taken));
    assert_eq!(mentioned.message_of(&third).await["kind"], "message");
}

/// Two mentions of the person's that a backend before #2973 held behind a
/// turn. This one starts while the turn still runs: the agent gets both,
/// oldest first, once each with its origin, and is woken once.
#[tokio::test]
async fn what_an_older_backend_held_of_the_persons_goes_once_this_one_starts() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let (seq, delivery) = mentioned
        .behind_a_turn(false, "@coordinator can you look?")
        .await;
    let (_, later) = mentioned.mention("@coordinator and this", "c-2").await;
    mentioned.hold(&later, false).await;
    assert!(mentioned.wakes.requests().is_empty());

    let mut route = mentioned.restart().await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    for held in [&delivery, &later] {
        assert_eq!(mentioned.state_of(held).await, Some(DeliveryState::Taken));
        assert_eq!(mentioned.message_of(held).await["kind"], "message");
    }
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
    // What a view shows of it (#3559).
    assert_eq!(
        dure_app::work_message_preview(body).as_deref(),
        Some("@coordinator can you look?")
    );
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

/// A backend hands on what an older one held and stops before it keeps any
/// of it. The next hands on the same again, and the agent has each once.
#[tokio::test]
async fn what_was_held_is_had_once_when_handing_it_on_is_cut_short() {
    let mentioned = Mentioned::start().await;
    let (_, first) = mentioned.behind_a_turn(false, "@coordinator one").await;
    let (_, second) = mentioned.mention("@coordinator two", "c-2").await;
    mentioned.hold(&second, false).await;
    let opened = mentioned.opened().await;
    let agent = AgentRef::new(AGENT).unwrap();
    let present = [agent.clone()].into_iter().collect();
    let reading = Reading::Waiting { ran: None };
    let planned = opened
        .plan_turn(&mentioned.home(), agent, reading, present)
        .await
        .unwrap();
    let order: Vec<_> = planned.inbox.iter().map(|it| &it.item.delivery).collect();
    assert_eq!(order, [&first, &second]);
    hand_only(&mentioned.state, &opened, &planned).await;
    assert_eq!(mentioned.state_of(&first).await, Some(DeliveryState::Held));
    assert_eq!(mentioned.wakes.requests().len(), 1);

    let mut route = mentioned.restart().await;
    mentioned
        .pass(&mut route, &Turns::new(counted(3, true)))
        .await;
    for held in [&first, &second] {
        assert_eq!(mentioned.state_of(held).await, Some(DeliveryState::Taken));
        assert_eq!(mentioned.message_of(held).await["kind"], "message");
    }
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

/// A message deleted while its mention waits is not given to the agent:
/// the home lets go of its copy, and the delivery ends as dropped.
#[tokio::test]
async fn a_mention_whose_message_goes_while_it_waits_is_cancelled() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let mut route = Route::default();
    let (seq, delivery) = mentioned
        .behind_a_turn(false, "@coordinator never mind")
        .await;
    let delete = Command::Delete {
        conversation: mentioned.notes.clone(),
        seq,
        signed: None,
    };
    let deleted = command(&mentioned.state, None, &delete).await.unwrap();
    assert!(deleted.get("reply").is_some(), "{deleted}");
    mentioned.pass(&mut route, &turns).await;
    assert!(mentioned.wakes.requests().is_empty());
    turns.set(counted(4, false));
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Cancelled)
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

/// Something in the agent's inbox claims its next turn, and a teammate's
/// mention waits behind it. The agent finishes a turn nobody saw run: it
/// read what claimed it, and the mention that waited goes. One of the
/// person's an older backend held goes with it, and each goes once though
/// that turn is taken to start and end in one reading.
#[tokio::test]
async fn a_turn_nobody_saw_run_ends_the_claim_and_lets_the_next_mention_go() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, false));
    let mut route = Route::default();
    let (_, first) = mentioned.mention("@coordinator one", "c-1").await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&first).await, Some(DeliveryState::Taken));
    let (_, second) = mentioned.mention("@coordinator two", "c-2").await;
    mentioned.hold(&second, true).await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&second).await, Some(DeliveryState::Held));
    let (_, third) = mentioned.mention("@coordinator three", "c-3").await;
    mentioned.hold(&third, false).await;

    let agent = AgentRef::new(AGENT).unwrap();
    let present = [agent.clone()].into_iter().collect();
    let ran = Some(TurnId::new("turn-unseen").unwrap());
    let planned = mentioned
        .opened()
        .await
        .plan_turn(&mentioned.home(), agent, Reading::Waiting { ran }, present)
        .await
        .unwrap();
    let given: Vec<_> = planned.inbox.iter().map(|one| &one.item.delivery).collect();
    assert_eq!(given, [&third, &second]);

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
    use super::team_personal_tests::{latest, query};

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
    let read = query(&mentioned.state, None, &latest(&mentioned.notes))
        .await
        .unwrap();
    let message = &read["answer"]["with"]["messages"][0];
    assert_eq!(message["body"], "@coordinator look");
    assert!(message.get("notDelivered").is_none(), "{message}");
}

/// A mention of an agent that stopped waits for it, unread, and the route
/// rests: the stopped agent is not read again until its runtime changes, as
/// its Resume or Start does. The mention goes then, once (#3407).
#[tokio::test]
async fn a_mention_of_a_stopped_agent_goes_once_it_runs_again() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(AgentTurns::Ended);
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator anyone?", "c-1").await;
    let passed = mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );
    assert_eq!(passed, Passed::default());
    assert!(mentioned.wakes.requests().is_empty());

    // It runs again, and nothing has said so yet.
    turns.set(counted(0, false));
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );
    let other = AgentIdV1::new("agent-other").unwrap();
    assert!(!route.runtime_changed(&AgentChangeEvent::Changed(vec![other])));

    let agent = AgentIdV1::new(AGENT).unwrap();
    assert!(route.runtime_changed(&AgentChangeEvent::Changed(vec![agent])));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    for _ in 0..2 {
        mentioned.pass(&mut route, &turns).await;
    }
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn phone_resume_delivers_a_waiting_mention_once() {
    use super::phone_resume_tests::{advanced, ended, target};
    use dure_hub_protocol::session_resume::ResumeOutcome;
    let (root, _dest, mut state, _) = ended("codex", advanced()).await;
    let wakes = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed; 4]);
    state.workflow_prompt_deliverer = Arc::new(wakes.clone());
    state.phone_hub.host(Weak::new()).await.unwrap();
    switch(&state, true).await;
    let notes = notes(&state).await;
    let agent = add(&state, AGENT, &notes).await;
    let mentioned = Mentioned {
        _root: root,
        state,
        context: Value::Null,
        wakes,
        notes,
        agent,
    };
    let (_, delivery) = mentioned.mention("@coordinator ready?", "c-1").await;
    let mut route = Route::default();
    let opened = mentioned.opened().await;
    pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );
    assert!(mentioned.wakes.requests().is_empty());
    let mut changes = mentioned
        .state
        .agent_runtime_changes
        .feed_with_coalesce(Duration::ZERO);
    let result = crate::phone_hub::resumes::resume(
        &mentioned.state,
        &target(),
        "phone",
        &dure_phone_hub::permission::PhonePermission::always(),
    )
    .await
    .unwrap();
    assert!(
        matches!(result, ResumeOutcome::Resumed { .. }),
        "{result:?}"
    );
    let change = tokio::time::timeout(Duration::from_secs(2), changes.next())
        .await
        .unwrap()
        .unwrap();
    assert!(route.runtime_changed(&change));
    for _ in 0..3 {
        pass(&mentioned.state, &opened, &mut route, &Runtimes)
            .await
            .unwrap();
    }
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);
}

/// A stopped agent is read again when the route wakes for the workspace, as
/// when the person writes again: one that runs again with no change of its
/// runtime seen gets what waited for it then (#3407).
#[tokio::test]
async fn a_stopped_agent_is_read_again_when_the_person_writes_again() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(AgentTurns::Ended);
    let mut route = Route::default();
    let (_, first) = mentioned.mention("@coordinator anyone?", "c-1").await;
    mentioned.pass(&mut route, &turns).await;

    // One whose runtime can't be told after a wake stays passed over.
    turns.set(AgentTurns::Unknown);
    route.woken();
    assert_eq!(mentioned.pass(&mut route, &turns).await, Passed::default());

    turns.set(counted(0, false));
    mentioned
        .post(
            "@coordinator still there?",
            "c-2",
            vec![mentioned.agent.clone()],
        )
        .await;
    route.woken();
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(mentioned.state_of(&first).await, Some(DeliveryState::Taken));
    assert!(mentioned.waiting().await.is_empty());
}

/// The stop of an agent being removed can still be refused, and the agent
/// then runs on: its mention waits until the removal is done.
#[tokio::test]
async fn a_mention_of_an_agent_being_removed_waits_until_it_is_gone() {
    let mentioned = Mentioned::start().await;
    let agent = AgentIdV1::new(AGENT).unwrap();
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator still there?", "c-1").await;

    super::agent_stake_tests::remove(&mentioned.state, &agent).await;
    let passed = pass(
        &mentioned.state,
        &mentioned.opened().await,
        &mut route,
        &Runtimes,
    )
    .await
    .unwrap();
    assert!(passed.waiting && !passed.moved, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );

    super::agent_stake_tests::finish_stop(&mentioned.state, &agent).await;
    pass(
        &mentioned.state,
        &mentioned.opened().await,
        &mut route,
        &Runtimes,
    )
    .await
    .unwrap();
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Refused)
    );
    assert!(mentioned.wakes.requests().is_empty());
}

/// A removal whose stop is refused leaves its agent running: the mention
/// that waited for it reaches it.
#[tokio::test]
async fn a_mention_of_an_agent_whose_removal_is_refused_reaches_it() {
    let mentioned = Mentioned::start().await;
    let agent = AgentIdV1::new(AGENT).unwrap();
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator still there?", "c-1").await;

    super::agent_stake_tests::remove(&mentioned.state, &agent).await;
    pass(
        &mentioned.state,
        &mentioned.opened().await,
        &mut route,
        &Runtimes,
    )
    .await
    .unwrap();
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );

    super::agent_stake_tests::refuse_stop(&mentioned.state, &agent).await;
    // It runs on, between turns, as its Host would say.
    let turns = Turns::new(counted(3, false));
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);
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
/// coordinator's turn, with a teammate's mention behind it, ends while the
/// backend is down: a pass reads the stopped ones of the first page, the
/// next goes on past them, and the coordinator gets its mention, once.
#[tokio::test]
async fn a_mention_goes_at_its_turns_end_behind_65_stopped_agents() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(4, false));
    let (_, delivery) = mentioned
        .behind_a_turn(true, "@coordinator after this")
        .await;
    let stopped: Vec<String> = (0..65).map(|at| format!("agent-stopped-{at:03}")).collect();
    let claims = stopped.iter().map(|agent| gone_claim(agent)).collect();
    mentioned.keep(claims, Vec::new()).await;
    assert_eq!(mentioned.busy().await.len(), 66);

    let mut route = mentioned.restart().await;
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
/// busy agents are: its turn's end lets a teammate's mention go at the next
/// pass, also with 65 stopped agents whose names come first.
#[tokio::test]
async fn an_agent_whose_turn_runs_is_read_at_every_pass() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(3, true));
    let mut route = Route::default();
    let (_, delivery) = mentioned
        .behind_a_turn(true, "@coordinator after this")
        .await;
    mentioned.pass(&mut route, &turns).await;
    assert!(mentioned.wakes.requests().is_empty());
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

/// A stopped agent read for its claim runs again without a word of it:
/// what waited for it was passed over in that pass, and goes in the next.
#[tokio::test]
async fn a_stopped_agent_read_for_its_claim_gets_what_waits_at_the_next_pass() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(AgentTurns::Ended);
    let mut route = Route::default();
    let (_, delivery) = mentioned.mention("@coordinator anyone?", "c-1").await;
    mentioned.keep(vec![gone_claim(AGENT)], Vec::new()).await;
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );

    turns.set(counted(0, false));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.waiting, "{passed:?}");
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Pending)
    );
    mentioned.pass(&mut route, &turns).await;
    assert_eq!(
        mentioned.state_of(&delivery).await,
        Some(DeliveryState::Taken)
    );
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

/// A Chat agent whose prompt waits on a login its runtime could not be
/// reattached on still reads as its turn running, at the same count
/// (#2662): that prompt is the turn the home holds for whoever asked, and it
/// runs once someone signs in. Read as ended, the turn would hand the next
/// teammate's mention on behind it, and count the prompt's turn as theirs.
#[tokio::test]
async fn the_backends_reader_keeps_a_chat_waiting_on_its_login_as_its_turn_running() {
    let (_root, state, _launcher, _wakes) = fixture(Vec::new()).await;
    let (chat, _) = chat_coordinator(&state).await;
    let binding = chat.binding.clone();
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    state
        .agent_conversations
        .deliver_input(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-queued").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-queued").unwrap(),
                input: "continue the work".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
    let AgentTurns::Counted {
        epoch,
        finished,
        working: true,
        background_work: false,
    } = Runtimes.read(&state, &binding.agent_id).await
    else {
        panic!("a queued prompt did not read as a turn that runs");
    };

    assert!(state.agent_conversation_runtimes.keep_login_failure(
        &binding,
        "codex_app_server_credential_unavailable",
        None
    ));
    assert_eq!(
        Runtimes.read(&state, &binding.agent_id).await,
        AgentTurns::Counted {
            epoch,
            finished,
            working: true,
            background_work: false,
        }
    );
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

    // Once the two agents can be told, they stopped: their mentions wait
    // for them to run again (#3407).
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
    assert_eq!(mentioned.waiting().await.len(), 64);
    assert_eq!(
        mentioned.state_of(&slow_delivery).await,
        Some(DeliveryState::Pending)
    );
    assert_eq!(mentioned.wakes.requests().len(), 1);

    // That pass read a full page: the next goes on past it, and still
    // doesn't rest. What waits for the stopped agents fills no page, so a
    // pass from the start lets the route rest.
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

    // A mention behind all that waits for the stopped agents goes at the
    // pass its post wakes, which reads the stopped agents first.
    mentioned
        .post(
            "@coordinator one more",
            "c-2",
            vec![mentioned.agent.clone()],
        )
        .await;
    let (late, _) = mentioned.waiting().await.last().unwrap().clone();
    route.woken();
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(mentioned.state_of(&late).await, Some(DeliveryState::Taken));

    // So does one after the runtime announcements lagged.
    mentioned
        .post(
            "@coordinator and another",
            "c-3",
            vec![mentioned.agent.clone()],
        )
        .await;
    let (later, _) = mentioned.waiting().await.last().unwrap().clone();
    assert!(route.runtime_changed(&AgentChangeEvent::Resync));
    let passed = mentioned.pass(&mut route, &turns).await;
    assert!(passed.moved, "{passed:?}");
    assert_eq!(mentioned.state_of(&later).await, Some(DeliveryState::Taken));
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
        ask: None,
        answers: None,
        replaces: None,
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
    // It names the form for each kind of answer (#4479).
    for form in [
        "end your response with a fenced code block marked `dure`",
        "`file: <path>`",
        "`many: yes`",
        "`dure notify --permission --option A --option B -- <question>`",
        "`dure notify --file PATH -- <text>`",
        "`dure notify --progress -- <one line>`",
    ] {
        assert_eq!(body.matches(form).count(), 1, "{form}: {body}");
    }
    // Kept and notified are two things (#3470).
    assert!(
        body.contains("can be read even when nobody was notified: never send it again"),
        "{body}"
    );
    assert!(!body.contains("--reply-to"), "{body}");
    // A view shows the person's words alone (#3559).
    assert_eq!(
        dure_app::work_message_preview(body).as_deref(),
        Some("Which one?")
    );
    let wakes = mentioned.wakes.requests();
    assert_eq!(wakes.len(), 1);
    let handoff = &wakes[0].handoff;
    assert!(
        handoff.contains("The person is waiting for an answer:"),
        "{handoff}"
    );
    assert!(handoff.contains("> Which one?\n"), "{handoff}");
    assert!(dure_provider_profile::transcript::inbox_wake::InboxWake::read(handoff).is_some());
}

/// The person's direct conversation with the coordinator, and what each
/// of the two says there.
struct Direct<'a> {
    mentioned: &'a Mentioned,
    conversation: ResourceId,
    turns: Turns,
    route: Route,
    sent: u32,
}

impl<'a> Direct<'a> {
    async fn open(mentioned: &'a Mentioned) -> Self {
        let open = Command::OpenDm {
            with: mentioned.agent.clone(),
            via: None,
        };
        let opened = command(&mentioned.state, None, &open).await.unwrap();
        Self {
            mentioned,
            conversation: serde_json::from_value(opened["reply"]["id"].clone()).unwrap(),
            turns: Turns::new(counted(4, false)),
            route: Route::default(),
            sent: 0,
        }
    }

    /// A post there, the person's or the coordinator's own: its place.
    async fn says(
        &mut self,
        agent: Option<&str>,
        body: &str,
        ask: Option<Question>,
        answers: Option<Answers>,
    ) -> u64 {
        self.sent += 1;
        let post = Command::Post {
            conversation: self.conversation.clone(),
            thread: None,
            body: body.to_owned(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: client(&format!("c-direct-{}", self.sent)),
            ask: ask.map(Box::new),
            answers: answers.map(Box::new),
            replaces: None,
            signed: None,
        };
        let posted = command(&self.mentioned.state, agent, &post).await.unwrap();
        posted["reply"]["seq"].as_u64().expect("posted")
    }

    /// The person writes, in reply to the message at `to` when one is
    /// named: what the coordinator reads of it.
    async fn person_says(&mut self, body: &str, to: Option<u64>) -> String {
        let answers = to.map(|seq| Answers { seq, value: None });
        self.says(None, body, None, answers).await;
        self.read().await
    }

    /// What the coordinator reads of the one message that waits for it.
    async fn read(&mut self) -> String {
        let pending = self.mentioned.waiting().await;
        let [(delivery, _)] = pending.as_slice() else {
            panic!("one delivery waits: {pending:?}");
        };
        let passed = self.mentioned.pass(&mut self.route, &self.turns).await;
        assert!(passed.moved, "{passed:?}");
        let message = self.mentioned.message_of(delivery).await;
        let body = message["common"]["descriptionMarkdown"].as_str();
        body.expect("its words").to_owned()
    }
}

/// A reply says which message it answers: the agent reads that message's
/// beginning in one line before the person's words, so that with several
/// messages out it knows which one "yes" belongs to (#2651). A message
/// that names none reads as before.
#[tokio::test]
async fn a_reply_tells_its_agent_which_message_it_answers() {
    let mentioned = Mentioned::start().await;
    let mut direct = Direct::open(&mentioned).await;
    let agent = Some(AGENT);
    direct
        .says(agent, "The login work is split in three.", None, None)
        .await;
    let release = "The release can go out **tomorrow at 9:00 AM**\nor wait until Monday.";
    let release = direct.says(agent, release, None, None).await;
    assert_eq!(
        mentioned.waiting().await,
        Vec::new(),
        "its own reach nobody"
    );

    let read = direct.person_says("Yes.", Some(release)).await;
    let line = "In reply to your \"The release can go out **tomorrow at 9:00 AM** or wait until \
                Monday.\":\n> Yes.\n";
    assert!(read.contains(line), "{read}");
    assert_eq!(
        dure_app::work_message_preview(&read).as_deref(),
        Some("Yes.")
    );
    assert!(read.contains(" It approves nothing."), "{read}");
    assert!(!read.contains("answers no question"), "{read}");

    // One that names no message says nothing of one.
    let own = direct
        .says(None, "Who checks the help page?", None, None)
        .await;
    let plain = direct.read().await;
    assert!(!plain.contains("In reply to"), "{plain}");
    let claim = "It answers no question you asked and approves nothing.";
    assert!(plain.contains(claim), "{plain}");

    // The person's own message is theirs, not the agent's.
    let read = direct.person_says("The docs one.", Some(own)).await;
    let line = "In reply to their own \"Who checks the help page?\":\n> The docs one.\n";
    assert!(read.contains(line), "{read}");

    // One deleted before the reply reaches the agent is quoted no more.
    direct
        .says(
            None,
            "Go on.",
            None,
            Some(Answers {
                seq: own,
                value: None,
            }),
        )
        .await;
    let delete = Command::Delete {
        conversation: direct.conversation.clone(),
        seq: own,
        signed: None,
    };
    command(&mentioned.state, None, &delete).await.unwrap();
    // The agent also gets a separate retraction for the quoted message.
    let waits = mentioned.waiting().await;
    let [(reply, _), (retraction, _)] = waits.as_slice() else {
        panic!("{waits:?}")
    };
    assert!(mentioned.pass(&mut direct.route, &direct.turns).await.moved);
    let withdrawal = mentioned.message_of(retraction).await;
    assert!(
        withdrawal
            .to_string()
            .contains(&format!("took message {own} back"))
    );
    let message = mentioned.message_of(reply).await;
    let read = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(!read.contains("In reply to"), "{read}");
    assert!(read.contains("> Go on.\n"), "{read}");
    // It still answers one: nothing says that it answers none.
    assert!(read.contains(" It approves nothing."), "{read}");
    assert!(!read.contains("answers no question"), "{read}");

    // Words that name nothing settle the agent's one open question, and
    // say so to it.
    let when = Some(Question::default());
    direct
        .says(agent, "When does the release go out?", when, None)
        .await;
    let read = direct.person_says("Tomorrow.", None).await;
    let line = "In reply to your \"When does the release go out?\":\n> Tomorrow.\n";
    assert!(read.contains(line), "{read}");
    assert!(read.contains(" It approves nothing."), "{read}");
    assert!(!read.contains("answers no question"), "{read}");
}

/// The line is Dure's, so what looks like a secret is taken out of it
/// whoever wrote the message, the person too. What the person gave on a
/// question's card is never repeated at all: a value given there is said
/// once, to the agent that asked.
#[tokio::test]
async fn a_reply_never_repeats_a_secret_to_its_agent() {
    const KEY: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
    let mentioned = Mentioned::start().await;
    let mut direct = Direct::open(&mentioned).await;

    // In the person's own words: theirs to send, not Dure's to repeat.
    let key = format!("The key is {KEY}");
    let key = direct.says(None, &key, None, None).await;
    let sent = direct.read().await;
    assert!(sent.contains(KEY), "their words go as written: {sent}");
    let read = direct.person_says("Use that one.", Some(key)).await;
    let line = "In reply to their own \"The key is [redacted]\":\n> Use that one.\n";
    assert!(read.contains(line), "{read}");
    assert!(!read.contains("ghp_"), "{read}");

    // In a field of a question's card, whatever the value looks like.
    let form = Question {
        response: Some(AskResponse::Fields {
            fields: vec![AskField {
                id: "host".to_owned(),
                label: "Which host?".to_owned(),
                value: None,
            }],
        }),
        ..Question::default()
    };
    let asked = direct
        .says(Some(AGENT), "Where does it run?", Some(form), None)
        .await;
    let given = Answers {
        seq: asked,
        value: Some(AskAnswer::Fields {
            values: vec![FieldValue {
                id: "host".to_owned(),
                value: "hunter2-staging".to_owned(),
            }],
        }),
    };
    let answer = direct.says(None, "", None, Some(given)).await;
    let read = direct.read().await;
    // The answer names its question, and reaches the agent that asked.
    assert!(
        read.contains("In reply to your \"Where does it run?\":\n> Which host?: hunter2-staging\n"),
        "{read}"
    );
    assert!(!read.contains("answers no question"), "{read}");
    let read = direct
        .person_says("Not that one after all.", Some(answer))
        .await;
    assert!(!read.contains("hunter2"), "{read}");
    assert!(!read.contains("In reply to"), "{read}");
    assert!(read.contains("> Not that one after all.\n"), "{read}");
    assert!(read.contains(" It approves nothing."), "{read}");
    assert!(!read.contains("answers no question"), "{read}");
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
        ask: None,
        answers: None,
        replaces: None,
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
    assert_eq!(
        dure_app::work_message_preview(body).as_deref(),
        Some("The plan")
    );
    assert_eq!(std::fs::read(&path).unwrap(), PLAN);
    let wakes = mentioned.wakes.requests();
    assert!(wakes[0].handoff.contains("> The plan\n"));
    assert!(
        wakes[0]
            .handoff
            .contains(&format!("> File: {}\n", path.display()))
    );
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
        ask: None,
        answers: None,
        replaces: None,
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

/// The digest carries the person's words too, without reading their receipts.
#[tokio::test]
async fn a_persons_words_arrive_in_a_digest_and_stay_unread() {
    let mut outcomes = vec![DeliveryOutcome::Fail("hmux_input_draft_pending", false); 4];
    outcomes.push(DeliveryOutcome::Succeed);
    let mentioned = Mentioned::with_wakes(outcomes).await;
    let turns = Turns::new(counted(4, false));
    let mut route = Route::default();
    let mut deliveries = Vec::new();
    for n in 0..5 {
        let (_, delivery) = mentioned
            .mention(&format!("Question {n}?"), &format!("digest-{n}"))
            .await;
        deliveries.push(delivery);
        mentioned.pass(&mut route, &turns).await;
    }
    let wakes = mentioned.wakes.requests();
    assert_eq!(wakes.len(), 5);
    let handoff = &wakes[4].handoff;
    for n in 0..5 {
        assert!(handoff.contains(&format!("> Question {n}?\n")), "{handoff}");
    }
    let wake = dure_provider_profile::transcript::inbox_wake::InboxWake::read(handoff).unwrap();
    assert_eq!(wake.messages, 5);
    let opened = mentioned.opened().await;
    for delivery in deliveries {
        let ids = mention_ids(&opened.organization, &delivery);
        assert!(
            !mentioned
                .state
                .store
                .orchestration_message_read(&ids.interaction_id)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn a_persons_wake_bounds_unicode_words_and_preserves_the_full_inbox_message() {
    let mentioned = Mentioned::start().await;
    let turns = Turns::new(counted(4, false));
    let mut route = Route::default();
    let text = "é".repeat(7000);
    let (_, delivery) = mentioned.mention(&text, "long-person-message").await;
    mentioned.pass(&mut route, &turns).await;
    let wakes = mentioned.wakes.requests();
    let handoff = &wakes[0].handoff;
    assert!(handoff.contains("[Message continues in the inbox.]"));
    assert!(handoff.len() < 4096);
    assert!(!handoff.contains(&text));
    let full = mentioned.message_of(&delivery).await;
    assert!(
        full["common"]["descriptionMarkdown"]
            .as_str()
            .unwrap()
            .contains(&text)
    );
}

#[tokio::test]
async fn an_edit_or_delete_between_route_planning_and_handover_supersedes_the_plan() {
    for remove in [false, true] {
        let m = Mentioned::start().await;
        let (seq, id) = m.mention("stale words", "race").await;
        let opened = m.opened().await;
        let plan = opened
            .plan_delivery(
                &m.home(),
                id.clone(),
                [AgentRef::new(AGENT).unwrap()].into(),
            )
            .await
            .unwrap();
        let change = if remove {
            Command::Delete {
                conversation: m.notes.clone(),
                seq,
                signed: None,
            }
        } else {
            Command::Edit {
                conversation: m.notes.clone(),
                seq,
                body: "current words".into(),
                signed: None,
            }
        };
        command(&m.state, None, &change).await.unwrap();
        hand_only(&m.state, &opened, &plan).await;
        let mut route = m.restart().await;
        m.pass(&mut route, &Turns::new(counted(0, false))).await;
        assert_eq!(m.wakes.requests().len(), usize::from(!remove));
        if !remove {
            let current = m
                .opened()
                .await
                .message_deliveries(m.notes.clone(), vec![seq])
                .await
                .unwrap();
            assert_ne!(current[0].id, id);
            let message = m.message_of(&current[0].id).await.to_string();
            assert!(
                message.contains("current words") && !message.contains("stale words"),
                "{message}"
            );
        }
    }
}

#[tokio::test]
async fn editing_after_an_interrupted_handoff_delivers_a_correction() {
    let m = Mentioned::start().await;
    let (seq, id) = m.mention("old input", "interrupted").await;
    let opened = m.opened().await;
    let plan = opened
        .plan_delivery(&m.home(), id, [AgentRef::new(AGENT).unwrap()].into())
        .await
        .unwrap();
    hand_only(&m.state, &opened, &plan).await;
    let mut route = m.restart().await;
    command(
        &m.state,
        None,
        &Command::Edit {
            conversation: m.notes.clone(),
            seq,
            body: "new input".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    m.pass(&mut route, &Turns::new(counted(0, false))).await;
    let read = super::inbox_digest_tests::worker_read(
        &m.state,
        &m.context,
        "after-edit",
        &json!(0),
        128,
        None,
    )
    .await
    .to_string();
    let deliveries = m
        .opened()
        .await
        .message_deliveries(m.notes.clone(), vec![seq])
        .await
        .unwrap();
    let latest = &deliveries[0].id;
    let ids = mention_ids(&opened.organization, latest);
    assert!(read.contains(&ids.interaction_id), "{read}");
    let text = m.message_of(latest).await.to_string();
    assert!(
        text.contains("changed message")
            && text.contains("new input")
            && !text.contains("old input"),
        "{text}"
    );
}

#[tokio::test]
async fn deleting_after_a_terminal_wake_delivers_a_retraction_without_erasing_inbox_state() {
    let m = Mentioned::start().await;
    let (seq, id) = m.mention("withdraw before read", "withdraw").await;
    let turns = Turns::new(counted(0, false));
    m.pass(&mut Route::default(), &turns).await;
    let ids = mention_ids(&m.opened().await.organization, &id);
    assert_eq!(m.state_of(&id).await, Some(DeliveryState::Taken));
    command(
        &m.state,
        None,
        &Command::Delete {
            conversation: m.notes.clone(),
            seq,
            signed: None,
        },
    )
    .await
    .unwrap();
    let mut route = m.restart().await;
    m.pass(&mut route, &turns).await;
    assert!(m.waiting().await.is_empty());
    let read = super::inbox_digest_tests::worker_read(
        &m.state,
        &m.context,
        "after-delete",
        &json!(0),
        128,
        None,
    )
    .await;
    assert!(read.to_string().contains(&ids.interaction_id), "{read}");
    let current = m
        .opened()
        .await
        .message_deliveries(m.notes.clone(), vec![seq])
        .await
        .unwrap();
    assert_ne!(current[0].id, id);
    assert!(
        m.message_of(&current[0].id)
            .await
            .to_string()
            .contains("took message")
    );
}

#[tokio::test]
async fn an_interrupted_terminal_attempt_cannot_hide_a_correction_or_retraction() {
    for delete in [false, true] {
        let m = Mentioned::start().await;
        let (seq, id) = m.mention("old typing", "interrupted").await;
        let opened = m.opened().await;
        let plan = opened
            .plan_delivery(
                &m.home(),
                id.clone(),
                [AgentRef::new(AGENT).unwrap()].into(),
            )
            .await
            .unwrap();
        opened
            .keep_at_home(vec![plan.inbox[0].typing(true)])
            .await
            .unwrap();
        let mut route = m.restart().await;
        let conversation = m.notes.clone();
        let change = if delete {
            Command::Delete {
                conversation,
                seq,
                signed: None,
            }
        } else {
            Command::Edit {
                conversation,
                seq,
                body: "replacement".into(),
                signed: None,
            }
        };
        command(&m.state, None, &change).await.unwrap();
        m.pass(&mut route, &Turns::new(counted(0, false))).await;
        let current = m
            .opened()
            .await
            .message_deliveries(m.notes.clone(), vec![seq])
            .await
            .unwrap();
        assert_eq!(current[0].state, DeliveryState::Taken);
        assert_eq!(
            current[0].update.as_ref().unwrap().previous.as_ref(),
            Some(&id)
        );
        let text = m.message_of(&current[0].id).await.to_string();
        assert!(
            text.contains(if delete {
                "took message"
            } else {
                "replacement"
            }),
            "{text}"
        );
    }
}
