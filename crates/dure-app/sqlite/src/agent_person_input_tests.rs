//! The person's own new message lifts a goal pause they caused (#2239); no
//! other input does.

use super::*;
use dure_app::{AgentCompleteTurnEffectV1, AgentInputOriginV1, AgentQueuedTurnStore};

const PERSON: Option<AgentInputOriginV1> = Some(AgentInputOriginV1::Person);

fn input(turn: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("input-{turn}")).unwrap(),
        input: format!("Message {turn}"),
        ..start_turn()
    }
}

/// The provider's answer to the start of `turn`'s input.
async fn started(store: &SqliteDomainStore, turn: &str, state: AgentTurnEffectStateV1) {
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: start_turn().interaction_session_id,
            runtime: runtime(1),
            client_message_id: input(turn).client_message_id,
            state,
            provider_receipt: Some(json!({ "turn": turn })),
            updated_at_ms: 150,
        })
        .await
        .unwrap();
}

/// `turn`'s input from `origin` starts a turn, which the provider takes and
/// ends at its event `sequence`.
async fn new_turn(
    store: &SqliteDomainStore,
    turn: &str,
    origin: Option<AgentInputOriginV1>,
    sequence: i64,
) {
    store
        .record_agent_turn_intent(&input(turn), origin)
        .await
        .unwrap();
    started(store, turn, AgentTurnEffectStateV1::Accepted).await;
    finished(store, turn, sequence).await;
}

async fn finished(store: &SqliteDomainStore, turn: &str, sequence: i64) {
    store
        .apply_agent_provider_event(&finish(
            turn,
            sequence,
            AgentTimelineLifecycleStateV1::TurnCompleted,
        ))
        .await
        .unwrap();
}

/// The conversation's queue starts the turn of the input queued first.
async fn dispatched(store: &SqliteDomainStore, turn: &str) {
    let prepared = store
        .prepare_queued_agent_turn(&start_turn().interaction_session_id, &runtime(1), 140)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prepared.intent.turn_id.as_str(), turn);
    started(store, turn, AgentTurnEffectStateV1::Accepted).await;
}

/// An agent's change to active at `revision` that the person's pause holds;
/// returns the new revision.
async fn held(store: &SqliteDomainStore, revision: u64, after: &str) -> u64 {
    let kept = put_goal_as(
        store,
        AgentGoalWriter::Agent,
        revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(kept.status, AgentGoalStatusV1::Paused, "after {after}");
    kept.revision
}

/// The inputs that are not the person's own new message, each after the
/// pause: a teammate's message or an agent's `dure send` (an unmarked turn),
/// a linked computer's relay (unmarked queued input), Dure's warning steered
/// into a running turn, and the person's message the provider refused. Each
/// leaves the pause; returns the goal's revision after them.
async fn inputs_that_are_not_the_persons(
    store: &SqliteDomainStore,
    mut revision: u64,
    mut sequence: i64,
) -> (u64, i64) {
    new_turn(store, "teammate", None, sequence).await;
    revision = held(store, revision, "a teammate's message").await;
    sequence += 1;

    store
        .enqueue_agent_turn(&input("relay"), None)
        .await
        .unwrap();
    dispatched(store, "relay").await;
    finished(store, "relay", sequence).await;
    revision = held(store, revision, "a relay").await;
    sequence += 1;

    store
        .record_agent_turn_intent(&input("host"), None)
        .await
        .unwrap();
    started(store, "host", AgentTurnEffectStateV1::Accepted).await;
    let warning = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("host").unwrap(),
        ..input("warning")
    };
    store
        .record_agent_steer_intent(&warning, None)
        .await
        .unwrap();
    started(store, "warning", AgentTurnEffectStateV1::Accepted).await;
    finished(store, "host", sequence).await;
    revision = held(store, revision, "Dure's warning").await;
    sequence += 1;

    // The person's steer the provider hasn't taken yet.
    store
        .record_agent_turn_intent(&input("busy"), None)
        .await
        .unwrap();
    started(store, "busy", AgentTurnEffectStateV1::Accepted).await;
    let unconfirmed = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("busy").unwrap(),
        ..input("unconfirmed")
    };
    store
        .record_agent_steer_intent(&unconfirmed, PERSON)
        .await
        .unwrap();
    finished(store, "busy", sequence).await;
    revision = held(store, revision, "the person's unconfirmed steer").await;
    sequence += 1;

    store
        .record_agent_turn_intent(&input("refused"), PERSON)
        .await
        .unwrap();
    started(store, "refused", AgentTurnEffectStateV1::Failed).await;
    revision = held(store, revision, "the person's refused message").await;
    (revision, sequence)
}

#[tokio::test]
async fn the_persons_own_message_after_their_decline_lifts_it_and_no_other_input_does() {
    let root = TempDir::new().unwrap();
    let file = root.path().join("store.sqlite");
    let store = goal_segment_running(&file).await;
    // The person queues a message while the segment runs, then declines.
    store
        .enqueue_agent_turn(&input("early"), PERSON)
        .await
        .unwrap();
    answer_in_segment(&store, 1, AgentPendingRequestKindV1::Permission, "deny").await;
    finished(&store, "segment", 2).await;
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, 1, "next").await)
            .await
            .unwrap()
            .is_none()
    );
    // It was written before the decline: taken after it, it isn't an answer.
    dispatched(&store, "early").await;
    finished(&store, "early", 3).await;
    let revision = held(&store, 2, "the person's message queued before").await;

    let (revision, sequence) = inputs_that_are_not_the_persons(&store, revision, 4).await;
    let paused = store
        .agent_goal(&goal_request().agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(paused.detail.as_deref(), Some("permission_declined"));

    // The person's own new message: the agent's next change goes through.
    new_turn(&store, "person", PERSON, sequence).await;
    let resumed = put_goal_as(
        &store,
        AgentGoalWriter::Agent,
        revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(resumed.detail.as_deref(), Some("Retrying touch qa-file"));
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, resumed.revision, "resumed").await)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn the_persons_own_message_after_their_pause_lifts_it_and_no_other_input_does() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    // The person's message from before the Pause doesn't lift it.
    new_turn(&store, "early", PERSON, 1).await;
    let paused = set_goal(
        &store,
        AgentGoalWriter::Person,
        1,
        AgentGoalStatusV1::Paused,
    )
    .await;
    let revision = held(&store, paused.revision, "the person's message before").await;

    let (revision, sequence) = inputs_that_are_not_the_persons(&store, revision, 2).await;
    assert_eq!(
        pauser(&store).await,
        Some((revision as i64, "person".into()))
    );

    new_turn(&store, "person", PERSON, sequence).await;
    let resumed = put_goal_as(
        &store,
        AgentGoalWriter::Agent,
        revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(pauser(&store).await, None);
    // A pause the agent makes after it is its own.
    let own = put_goal_as(
        &store,
        AgentGoalWriter::Agent,
        resumed.revision,
        AgentGoalStatusV1::Paused,
    )
    .await;
    assert_eq!(
        pauser(&store).await,
        Some((own.revision as i64, "agent".into()))
    );
}

#[tokio::test]
async fn a_pause_in_the_turn_the_persons_own_message_started_still_holds() {
    // The rows that end that turn carry its message ID too; they are no
    // message after the pause.
    for cause in ["decline", "pause"] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("store.sqlite")).await;
        store
            .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
            .await
            .unwrap();
        store
            .record_agent_turn_intent(&input("person"), PERSON)
            .await
            .unwrap();
        started(&store, "person", AgentTurnEffectStateV1::Accepted).await;
        let revision = match cause {
            "decline" => {
                answer_in_turn(
                    &store,
                    "person",
                    1,
                    AgentPendingRequestKindV1::Permission,
                    "deny",
                )
                .await;
                1
            }
            _ => {
                set_goal(
                    &store,
                    AgentGoalWriter::Person,
                    1,
                    AgentGoalStatusV1::Paused,
                )
                .await
                .revision
            }
        };
        let sequence = if cause == "decline" { 2 } else { 1 };
        finished(&store, "person", sequence).await;
        let revision = held(&store, revision, cause).await;
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, revision, "next").await)
                .await
                .unwrap()
                .is_none(),
            "{cause}"
        );
    }
}

#[tokio::test]
async fn a_decline_the_person_wrote_after_does_not_stop_the_goal() {
    for (origin, continues) in [(PERSON, true), (None, false)] {
        let root = TempDir::new().unwrap();
        let store = goal_segment_running(&root.path().join("store.sqlite")).await;
        answer_in_segment(&store, 1, AgentPendingRequestKindV1::Permission, "deny").await;
        // A message steered into the segment after the decline: the
        // person's own, or Dure's.
        let steer = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new("segment").unwrap(),
            ..input("steer")
        };
        store
            .record_agent_steer_intent(&steer, origin)
            .await
            .unwrap();
        started(&store, "steer", AgentTurnEffectStateV1::Accepted).await;
        finished(&store, "segment", 2).await;
        let next = store
            .prepare_agent_goal_turn(&continuation(&store, 1, "next").await)
            .await
            .unwrap();
        assert_eq!(next.is_some(), continues, "{origin:?}");
        let goal = store
            .agent_goal(&goal_request().agent_id)
            .await
            .unwrap()
            .unwrap();
        if continues {
            assert_eq!(goal.status, AgentGoalStatusV1::Active);
        } else {
            assert_eq!(goal.status, AgentGoalStatusV1::Paused);
            assert_eq!(goal.detail.as_deref(), Some("permission_declined"));
        }
    }
}

/// The conversation's marks, oldest message first.
async fn marks(store: &SqliteDomainStore) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT client_message_id FROM agent_person_inputs ORDER BY client_message_id",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn only_a_newly_admitted_input_takes_its_routes_mark() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    // A replay keeps what the first write recorded, mark or none.
    store
        .record_agent_turn_intent(&input("unmarked"), None)
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&input("unmarked"), PERSON)
        .await
        .unwrap();
    started(&store, "unmarked", AgentTurnEffectStateV1::Accepted).await;
    store
        .enqueue_agent_turn(&input("queued"), PERSON)
        .await
        .unwrap();
    store
        .enqueue_agent_turn(&input("queued"), None)
        .await
        .unwrap();
    assert_eq!(marks(&store).await, vec!["input-queued".to_string()]);
    let session = input("queued").interaction_session_id;
    for (name, is_theirs) in [("queued", true), ("unmarked", false), ("other", false)] {
        let message = input(name).client_message_id;
        let read = store.agent_input_is_the_persons(&session, &message).await;
        assert_eq!(read.unwrap(), is_theirs, "{name}");
    }
}

#[tokio::test]
async fn schema_seventy_seven_gains_person_inputs_and_drops_them_with_the_conversation() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = provision(&path).await;
    for statement in [
        "DROP TABLE agent_person_inputs",
        "UPDATE store_metadata SET schema_version = 77",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(store.schema_info().min_reader_version, 53);
    store
        .record_agent_turn_intent(&input("person"), PERSON)
        .await
        .unwrap();
    assert_eq!(marks(&store).await, vec!["input-person".to_string()]);
    sqlx::query("DELETE FROM agent_interaction_sessions")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(marks(&store).await.is_empty());
}

#[tokio::test]
async fn delivery_tail_counts_acceptance_once_even_if_opened_while_prepared() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    let binding = interaction_binding();
    store
        .record_agent_turn_intent(&input("test"), PERSON)
        .await
        .unwrap();
    let (cursor, pending) = store.delivered_inputs(&binding, 0, 0).await.unwrap();
    assert!(pending.is_empty());
    started(&store, "test", AgentTurnEffectStateV1::Accepted).await;
    let (after, accepted) = store.delivered_inputs(&binding, cursor, 0).await.unwrap();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].at_ms, 150);
    assert!(accepted[0].person);
    assert!(
        store
            .delivered_inputs(&binding, after, 0)
            .await
            .unwrap()
            .1
            .is_empty()
    );
    assert!(
        store
            .delivered_inputs(&binding, 0, 151)
            .await
            .unwrap()
            .1
            .is_empty()
    );
}

#[tokio::test]
async fn compaction_finds_the_latest_effect_by_session_and_literal_prefix() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    let session = interaction_binding().interaction_session_id;
    new_turn(&store, "notice-1", None, 1).await;
    new_turn(&store, "unrelated", None, 2).await;
    let keys = || store.latest_inputs_with_prefix(&session, "input-notice-");
    assert_eq!(keys().await.unwrap(), ["input-notice-1"]);
    assert!(
        store
            .latest_inputs_with_prefix(&session, "input-missing-")
            .await
            .unwrap()
            .is_empty()
    );
    store
        .record_agent_turn_intent(&input("notice-2"), None)
        .await
        .unwrap();
    started(&store, "notice-2", AgentTurnEffectStateV1::Failed).await;
    let mut both = keys().await.unwrap();
    both.sort();
    assert_eq!(both, ["input-notice-1", "input-notice-2"]);
}
